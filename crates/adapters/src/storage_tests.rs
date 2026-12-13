use super::*;
use crate::common::{Directory as TestDirectory, sample};
use std::{os::windows::fs::OpenOptionsExt, process::Command};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

impl Repository {
    pub(super) fn assert_acknowledged(&self, expected: &VaultSnapshot) {
        let current = self.current.expect("an existing primary is acknowledged");
        assert_eq!(current, AcknowledgedPrimary::new(expected, current.stamp));
        let bytes = native::encode(expected).unwrap();
        assert_eq!(current.stamp.hash[..], Sha256::digest(&*bytes)[..]);
        assert_eq!(current.stamp.size, bytes.len());
    }

    pub(super) fn commit_checked(&mut self, candidate: &VaultSnapshot) -> VaultSnapshot {
        let before = native::json_decode_calls();
        let saved = self.commit(candidate).unwrap();
        // Only the installed primary is parsed.
        assert_eq!(native::json_decode_calls() - before, 1);
        assert!(saved.warning.is_none());
        assert_eq!(saved.snapshot, expected_save(candidate));
        self.assert_acknowledged(&saved.snapshot);
        saved.snapshot
    }

    fn fail_with_residue(&mut self, candidate: &VaultSnapshot) -> PathBuf {
        self.fault = Some(Fault::PartialWriteAndCleanup);
        assert_eq!(
            self.commit(candidate).unwrap_err(),
            ErrorCode::WriteFailed.notice().to_string()
        );
        assert!(self.cleanup_required());
        assert!(!self.is_blocked());
        self.cleanup_pending[0].path.clone()
    }
}

fn empty() -> VaultSnapshot {
    VaultSnapshot::new_empty()
}

pub(super) fn add_test_group(snapshot: &mut VaultSnapshot, name: &str) {
    let sort_order = snapshot.groups.len() as u32;
    snapshot.groups.push(bnauth_core::Group {
        id: Uuid::new_v4(),
        name: name.into(),
        sort_order,
        is_ungrouped: false,
    });
}

fn group_edit(original: &VaultSnapshot) -> VaultSnapshot {
    let mut candidate = original.clone();
    add_test_group(&mut candidate, "保存變更");
    candidate
}

fn expected_save(candidate: &VaultSnapshot) -> VaultSnapshot {
    let mut expected = candidate.clone();
    expected.revision += 1;
    expected
}

fn prepare_save(repo: &mut Repository, existing: bool) -> VaultSnapshot {
    if existing {
        let original = repo.commit(&empty()).unwrap().snapshot;
        group_edit(&original)
    } else {
        empty()
    }
}

#[test]
fn opening_and_recovering_use_the_actual_size_including_bom_and_whitespace() {
    let dir = TestDirectory::new();
    let original = empty();
    let mut bytes = b"\xef\xbb\xbf".to_vec();
    bytes.extend_from_slice(&native::encode(&original).unwrap());
    for size in [GROWTH_LIMIT - 1, GROWTH_LIMIT, native::MAX_FILE - 1] {
        bytes.resize(size - 2, b' ');
        bytes.extend_from_slice(b"\r\n");
        if size == GROWTH_LIMIT {
            fs::remove_file(dir.vault()).unwrap();
            let rollback = dir
                .0
                .join(format!(".BNAuth.bnauth.{}.rollback", Uuid::new_v4()));
            fs::write(&rollback, &bytes).unwrap();
            // Same revision but a different size. The rollback must win.
            fs::write(
                rollback.with_extension("recovery"),
                native::encode(&empty()).unwrap(),
            )
            .unwrap();
        } else {
            fs::write(dir.vault(), &bytes).unwrap();
        }
        let (repo, loaded) = Repository::open(dir.vault()).unwrap();
        assert_eq!(loaded.as_ref(), Some(&original));
        assert_eq!(repo.is_growth_limited(), size >= GROWTH_LIMIT);
        assert!(!repo.is_read_only());
        assert_eq!(repo.current.unwrap().stamp.size, size);
    }
}

#[test]
fn failed_deletion_preserves_the_growth_limit_until_retry_succeeds() {
    let dir = TestDirectory::new();
    let original = snapshot_with_record_and_clock();
    let mut bytes = native::encode(&original).unwrap();
    bytes.resize(GROWTH_LIMIT + 1, b' ');
    fs::write(dir.vault(), &bytes).unwrap();
    let (mut repo, loaded) = Repository::open(dir.vault()).unwrap();
    let mut candidate = loaded.unwrap();
    candidate.authenticators.clear();
    candidate.group_memberships.clear();
    repo.fault = Some(Fault::At(FaultPoint::BeforeReplace));
    assert!(repo.commit(&candidate).is_err());
    assert!(repo.is_growth_limited() && !repo.is_read_only());
    assert_eq!(fs::read(dir.vault()).unwrap(), bytes.as_slice());

    repo.fault = None;
    repo.commit_checked(&candidate);
    assert!(!repo.is_growth_limited() && !repo.is_read_only());
}

#[test]
fn binding_counts_escaped_text_revision_and_clock_exactly_as_saved() {
    let dir = TestDirectory::new();
    let mut current = snapshot_with_record_and_clock();
    current.revision = 9;
    fs::write(dir.vault(), serde_json::to_vec(&current).unwrap()).unwrap();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let mut candidate = current.clone();
    let mut row = current.authenticators[0].clone();
    row.id = Uuid::new_v4();
    row.secret = bnauth_core::Secret::from_bytes([42; 20]);
    row.name = "含有\"引號\"".into();
    row.description = "備註\\原文".into();
    row.alias = "小羽車-A1".into();
    let projected =
        native::check_binding_size(&current, &row.name, &row.description, &row.alias, 1).unwrap();
    candidate
        .group_memberships
        .push(bnauth_core::GroupMembership {
            group_id: current.groups[0].id,
            authenticator_id: row.id,
            sort_order: 1,
        });
    candidate.authenticators.push(row);
    repo.commit_checked(&candidate);
    assert_eq!(fs::metadata(dir.vault()).unwrap().len(), projected as u64);
}

#[test]
fn restoring_or_saving_only_the_clock_tracks_the_verified_primary() {
    let dir = TestDirectory::new();
    let mut expected = snapshot_with_record_and_clock();
    expected.revision = 10;
    let backup = dir.0.join("完整備份.bnauth");
    fs::write(&backup, native::encode(&expected).unwrap()).unwrap();

    let mut original = expected.with_battlenet_clock(None);
    original.revision -= 1;
    fs::write(dir.vault(), native::encode(&original).unwrap()).unwrap();
    let (mut repo, loaded) = Repository::open(dir.vault()).unwrap();
    repo.assert_acknowledged(&original);
    let candidate = loaded
        .unwrap()
        .with_battlenet_clock(expected.service_time_sync.battlenet.clone());
    assert_eq!(repo.commit_checked(&candidate), expected);
    drop(repo);

    let mut small = empty();
    small.vault_id = expected.vault_id;
    small.revision = original.revision;
    fs::write(dir.vault(), native::encode(&small).unwrap()).unwrap();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let preview = bnauth_core::prepare_full_restore_from_validated(
        Some((&small).into()),
        native::read_full_for_restore(&backup).unwrap(),
    )
    .unwrap();
    repo.assert_acknowledged(&small);
    repo.fault = Some(Fault::At(FaultPoint::BeforeWrite));
    assert!(repo.commit(&preview.candidate).is_err());
    repo.assert_acknowledged(&small);
    repo.fault = None;
    assert_eq!(repo.commit_checked(&preview.candidate), expected);
}

fn assert_primary_is_read_only(path: &Path) {
    assert!(fs::read(path).is_ok(), "external reads remain available");
    assert!(
        OpenOptions::new().write(true).open(path).is_err(),
        "external write handle must be refused"
    );
    assert!(
        fs::remove_file(path).is_err(),
        "external deletion must be refused"
    );
    assert!(
        fs::rename(path, path.with_extension("moved")).is_err(),
        "external rename must be refused"
    );
}

#[test]
fn check_write_access_observes_live_attributes_without_changing_the_guard_or_state() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    assert!(repo.check_write_access().unwrap());
    assert!(!dir.vault().exists());
    let saved = repo.commit(&empty()).unwrap().snapshot;
    assert!(repo.check_write_access().unwrap());

    let original = fs::metadata(dir.vault()).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(dir.vault(), read_only.clone()).unwrap();
    let access = repo.check_write_access();
    fs::set_permissions(dir.vault(), original.clone()).unwrap();
    assert!(!access.unwrap());
    assert!(!repo.is_read_only());
    assert!(repo.check_write_access().unwrap());
    repo.assert_acknowledged(&saved);
    assert_primary_is_read_only(&dir.vault());
    assert!(find_remnants(&dir.0).unwrap().is_empty());
    drop(repo);

    // Restoring access to a vault opened read-only still requires a reload.
    fs::set_permissions(dir.vault(), read_only).unwrap();
    let (repo, _) = Repository::open(dir.vault()).unwrap();
    fs::set_permissions(dir.vault(), original).unwrap();
    assert!(!repo.check_write_access().unwrap());
    assert!(repo.is_read_only());
}

fn change_test_acl(path: &Path, args: [&str; 2]) {
    let result = Command::new("icacls.exe")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn check_write_access_detects_lost_directory_create_rights_with_or_without_a_primary() {
    for existing in [false, true] {
        let dir = TestDirectory::new();
        let (mut repo, _) = Repository::open(dir.vault()).unwrap();
        if existing {
            repo.commit(&empty()).unwrap();
        }
        // WD on this test directory alone denies FILE_ADD_FILE.
        change_test_acl(&dir.0, ["/deny", "*S-1-1-0:(WD)"]);
        let access = repo.check_write_access();
        change_test_acl(&dir.0, ["/remove:d", "*S-1-1-0"]);
        assert!(!access.unwrap());
        assert!(!repo.is_read_only());
        assert!(repo.check_write_access().unwrap());
        assert_eq!(dir.vault().exists(), existing);
        assert!(find_remnants(&dir.0).unwrap().is_empty());
    }
}

#[test]
fn check_write_access_detects_lost_replacement_rights_while_holding_the_primary() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let saved = repo.commit(&empty()).unwrap().snapshot;
    change_test_acl(&dir.0, ["/deny", "*S-1-1-0:(DC)"]);
    change_test_acl(&dir.vault(), ["/deny", "*S-1-1-0:(DE)"]);
    let access = repo.check_write_access();
    change_test_acl(&dir.vault(), ["/remove:d", "*S-1-1-0"]);
    change_test_acl(&dir.0, ["/remove:d", "*S-1-1-0"]);
    assert!(!access.unwrap());
    assert!(repo.check_write_access().unwrap());
    repo.assert_acknowledged(&saved);
    assert_primary_is_read_only(&dir.vault());
}

#[test]
fn primary_guard_allows_reads_blocks_changes_and_releases_on_repository_drop() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let first = repo.commit(&empty()).unwrap().snapshot;
    assert_primary_is_read_only(&dir.vault());
    let changed = group_edit(&first);
    let second = repo.commit_checked(&changed);
    assert_primary_is_read_only(&dir.vault());
    let bytes = fs::read(dir.vault()).unwrap();
    drop(repo);
    fs::write(dir.vault(), &bytes).unwrap();
    let moved = dir.0.join("closed.moved");
    fs::rename(dir.vault(), &moved).unwrap();
    fs::rename(&moved, dir.vault()).unwrap();
    let writer = OpenOptions::new().write(true).open(dir.vault()).unwrap();
    assert!(
        Repository::open(dir.vault()).is_err(),
        "an existing writer prevents acquiring a protected primary"
    );
    drop(writer);
    let (repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&second));
    assert_primary_is_read_only(&dir.vault());
    drop(repo);
    fs::remove_file(dir.vault()).unwrap();
}

fn snapshot_with_record_and_clock() -> VaultSnapshot {
    use bnauth_core::TimeSyncRecord;

    const TIME: i64 = 1_800_000_000_000;
    let mut candidate = VaultSnapshot::new_empty();
    candidate = sample(
        &candidate,
        0,
        "  人工驗證器  ",
        "原始備註\n保留原文",
        ("US-1234-5678-9012", "AB12CD34EF"),
    )
    .candidate(&candidate)
    .unwrap();
    let sync = TimeSyncRecord {
        source: bnauth_core::TIME_SOURCE.into(),
        server_time_ms: TIME + 42,
        local_wall_ms_at_sample: TIME,
        offset_ms: 42,
        rtt_ms: 100,
    };
    candidate.service_time_sync.battlenet = Some(sync);
    candidate.validate().unwrap();
    candidate
}

#[test]
fn metadata_commit_preserves_complete_records_and_primary_guard_after_rollback_cleanup() {
    let candidate = snapshot_with_record_and_clock();
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let first = repo.commit(&candidate).unwrap().snapshot;
    assert_primary_is_read_only(&dir.vault());
    let mut changed = first.clone();
    changed.authenticators[0].description = "只有備註變更".into();
    let expected = repo.commit_checked(&changed);
    assert!(!repo.is_blocked());
    assert!(!repo.cleanup_required());
    assert!(find_remnants(&dir.0).unwrap().is_empty());
    assert_primary_is_read_only(&dir.vault());
    drop(repo);

    let (repo, reopened) = Repository::open(dir.vault()).unwrap();
    assert_eq!(reopened.as_ref(), Some(&expected));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    assert_primary_is_read_only(&dir.vault());
    drop(repo);
}

#[test]
fn external_text_reformat_requires_closed_repository_and_can_then_be_loaded() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let mut expected = repo.commit(&empty()).unwrap().snapshot;
    add_test_group(&mut expected, "自訂分組");
    let compact = serde_json::to_vec(&expected).unwrap();
    assert!(fs::write(dir.vault(), &compact).is_err());
    drop(repo);
    fs::write(dir.vault(), &compact).unwrap();
    let (mut repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&expected));
    assert_eq!(fs::read(dir.vault()).unwrap(), compact);

    add_test_group(&mut expected, "重新開啟後新增分組");
    let saved = repo.commit_checked(&expected);
    assert_eq!(native::read_full(&dir.vault()).unwrap(), saved);
}

#[test]
fn stale_revision_invalid_candidate_and_external_changes_do_not_overwrite() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let first = repo.commit(&empty()).unwrap().snapshot;
    let bytes = fs::read(dir.vault()).unwrap();
    let mut bad = first.clone();
    bad.groups.clear();
    assert!(repo.commit(&bad).is_err());
    assert_eq!(fs::read(dir.vault()).unwrap(), bytes);
    repo.assert_acknowledged(&first);
    assert!(!repo.cleanup_required());
    assert!(!repo.is_blocked());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    assert_primary_is_read_only(&dir.vault());
    let stale = group_edit(&first);
    let mut external = first.clone();
    add_test_group(&mut external, "外部修改");
    external.revision += 1;
    let external_bytes = native::encode(&external).unwrap();
    assert!(fs::write(dir.vault(), &*external_bytes).is_err());
    assert_eq!(fs::read(dir.vault()).unwrap(), bytes);
    drop(repo);
    fs::write(dir.vault(), &*external_bytes).unwrap();
    let (mut repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&external));
    assert!(
        repo.commit(&stale)
            .unwrap_err()
            .contains("與上次讀取的資料檔不符")
    );
    repo.assert_acknowledged(&external);
    assert_eq!(fs::read(dir.vault()).unwrap(), *external_bytes);
}

#[test]
fn first_create_never_overwrites_a_file_created_after_open() {
    for external in [
        native::encode(&empty()).unwrap().to_vec(),
        b"external file is not valid JSON".to_vec(),
    ] {
        let dir = TestDirectory::new();
        let (mut repo, _) = Repository::open(dir.vault()).unwrap();
        fs::write(dir.vault(), &external).unwrap();
        assert!(
            repo.check_write_access()
                .unwrap_err()
                .contains("已由其他程式建立")
        );
        assert!(
            repo.commit(&empty())
                .unwrap_err()
                .contains("已由其他程式建立")
        );
        assert_eq!(fs::read(dir.vault()).unwrap(), external);
        assert!(repo.current.is_none());
        assert!(!repo.cleanup_required());
        assert!(find_remnants(&dir.0).unwrap().is_empty());
    }
}

fn hold_open(path: &Path, share_mode: u32) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(share_mode)
        .open(path)
        .unwrap()
}

#[test]
fn sharing_violation_keeps_main_file_and_can_retry_after_handle_closes() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&empty()).unwrap().snapshot;
    let changed = group_edit(&original);
    let old = fs::read(dir.vault()).unwrap();
    let blocker = hold_open(&dir.vault(), FILE_SHARE_READ);
    let before_failure = native::json_decode_calls();
    let error = repo.commit(&changed).unwrap_err();
    // Readback verified the original's identity and all its bytes, retaining its guard.
    assert_eq!(native::json_decode_calls() - before_failure, 0);
    assert_eq!(error, ErrorCode::FileInUse.notice().to_string());
    assert_eq!(fs::read(dir.vault()).unwrap(), old);
    repo.assert_acknowledged(&original);
    assert!(!repo.is_blocked());
    assert!(!repo.cleanup_required());
    assert!(find_remnants(&dir.0).unwrap().is_empty());
    drop(blocker);
    assert_primary_is_read_only(&dir.vault());
    repo.commit_checked(&changed);
    assert_primary_is_read_only(&dir.vault());
    assert!(find_remnants(&dir.0).unwrap().is_empty());
}

fn assert_retryable_failure(fault: Fault, existing: bool, expected: ErrorCode) {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let candidate = prepare_save(&mut repo, existing);
    let original = existing.then(|| fs::read(dir.vault()).unwrap());
    let acknowledged = repo.current;

    repo.fault = Some(fault);
    let error = repo.commit(&candidate).unwrap_err();
    assert_eq!(error, expected.notice().to_string(), "{fault:?}");
    assert!(!repo.is_blocked());
    assert!(!repo.cleanup_required());
    assert_eq!(repo.current, acknowledged);
    assert_eq!(
        fs::read_dir(&dir.0).unwrap().count(),
        usize::from(existing),
        "{fault:?}"
    );
    if let Some(bytes) = original {
        assert_eq!(fs::read(dir.vault()).unwrap(), bytes, "{fault:?}");
        repo.assert_acknowledged(&native::decode(&bytes).unwrap());
        assert_primary_is_read_only(&dir.vault());
    } else {
        assert!(!dir.vault().exists());
        assert!(repo.current.is_none());
    }

    repo.fault = None;
    let saved = repo.commit_checked(&candidate);
    assert_eq!(native::read(&dir.vault()).unwrap().0, saved);
    assert!(find_remnants(&dir.0).unwrap().is_empty());
}

#[test]
fn injected_write_flush_stage_replace_and_readback_failures_preserve_old_commit() {
    for fault in [
        Fault::At(FaultPoint::BeforeWrite),
        Fault::PartialWrite,
        Fault::At(FaultPoint::BeforeFlush),
        Fault::At(FaultPoint::AfterStage),
        Fault::At(FaultPoint::BeforeReplace),
        Fault::Replace1176,
        Fault::Replace1177,
        Fault::At(FaultPoint::ReadBack),
    ] {
        assert_retryable_failure(fault, true, ErrorCode::WriteFailed);
    }
}

#[test]
fn failed_first_save_can_retry_without_leaving_a_false_commit() {
    for fault in [
        Fault::PartialWrite,
        Fault::At(FaultPoint::BeforeFlush),
        Fault::At(FaultPoint::BeforeReplace),
        Fault::At(FaultPoint::ReadBack),
    ] {
        assert_retryable_failure(fault, false, ErrorCode::WriteFailed);
    }
}

#[test]
fn failed_save_reports_retained_cleanup_until_retry_without_committing() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&empty()).unwrap().snapshot;
    let original_bytes = fs::read(dir.vault()).unwrap();
    let candidate = group_edit(&original);
    let residue = repo.fail_with_residue(&candidate);
    repo.assert_acknowledged(&original);
    assert_eq!(fs::read(dir.vault()).unwrap(), original_bytes);
    assert_primary_is_read_only(&dir.vault());
    assert_eq!(find_remnants(&dir.0).unwrap().len(), 1);
    let residue = dir.0.join(residue.file_name().unwrap());
    let cleanup_notice = ErrorCode::FileInUse
        .manual_delete(residue.display())
        .to_string();
    assert_eq!(repo.retry_cleanup().unwrap_err(), cleanup_notice);
    repo.fault = None;
    let blocker = hold_open(&residue, FILE_SHARE_READ);
    assert_eq!(repo.retry_cleanup().unwrap_err(), cleanup_notice);
    assert!(repo.cleanup_required());
    assert!(!repo.is_blocked());
    drop(blocker);
    repo.retry_cleanup().unwrap();
    assert!(!repo.cleanup_required());
    assert!(!repo.is_blocked());
    repo.assert_acknowledged(&original);
    assert_eq!(fs::read(dir.vault()).unwrap(), original_bytes);
    assert!(find_remnants(&dir.0).unwrap().is_empty());

    let residue = repo.fail_with_residue(&candidate);
    repo.defer_cleanup();
    assert!(!repo.cleanup_required());
    assert!(residue.exists());
    assert_eq!(fs::read(dir.vault()).unwrap(), original_bytes);
    repo.fault = None;
    let mut fresh = original;
    add_test_group(&mut fresh, "放棄後新增分組");
    let saved = repo.commit_checked(&fresh);
    assert!(residue.exists());
    drop(repo);

    let (_repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded, Some(saved));
    assert!(!residue.exists());
}

#[test]
fn startup_restores_a_retained_rollback_when_the_primary_is_missing() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&empty()).unwrap().snapshot;
    let next = group_edit(&original);
    repo.fault = Some(Fault::At(FaultPoint::Cleanup));
    let mut another = repo.commit_checked(&next);
    assert_eq!(native::read(&dir.vault()).unwrap().0, another);
    assert!(!repo.cleanup_required());
    assert_eq!(find_remnants(&dir.0).unwrap().len(), 1);
    assert_primary_is_read_only(&dir.vault());
    repo.fault = None;
    add_test_group(&mut another, "再次保存");
    let saved = repo.commit_checked(&another);
    drop(repo);

    let held_primary = dir.0.join("held-primary.bnauth");
    fs::rename(dir.vault(), &held_primary).unwrap();
    let (mut repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&original));
    assert_eq!(native::read(&dir.vault()).unwrap().0, original);
    assert_eq!(native::read(&held_primary).unwrap().0, saved);
    assert!(find_remnants(&dir.0).unwrap().is_empty());
    assert_primary_is_read_only(&dir.vault());
    let mut edited = original;
    add_test_group(&mut edited, "復原後可保存");
    let updated = repo.commit_checked(&edited);
    assert_eq!(native::read(&dir.vault()).unwrap().0, updated);
}

#[test]
fn external_write_in_replace_window_preserves_its_rollback_and_blocks_further_writes() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&empty()).unwrap().snapshot;
    let candidate = group_edit(&original);
    repo.fault = Some(Fault::ExternalChangeBeforeReplace);
    let error = repo.commit(&candidate).unwrap_err();
    assert!(error.contains("外部修改"));
    assert!(repo.blocked);
    repo.assert_acknowledged(&original);
    let leftovers = find_remnants(&dir.0).unwrap();
    assert_eq!(leftovers.len(), 1);
    assert_eq!(leftovers[0].extension().unwrap(), "rollback");
    let protected_external = native::read(&leftovers[0]).unwrap().0;
    assert_eq!(protected_external.groups.len(), 2);
    assert_eq!(protected_external.groups[1].name, "外部修改");
    assert_eq!(protected_external.revision, original.revision + 1);
    assert_eq!(
        native::read(&dir.vault()).unwrap().0.groups,
        candidate.groups
    );
    repo.fault = None;
    assert!(repo.commit(&candidate).is_err());
    assert_eq!(native::read(&leftovers[0]).unwrap().0, protected_external);
}

#[test]
fn same_path_case_and_parent_alias_are_single_writer_even_on_same_thread() {
    let dir = TestDirectory::new();
    let (repo, _) = Repository::open(dir.vault()).unwrap();
    assert!(Repository::open(dir.vault()).is_err());
    let alias = dir
        .0
        .join("..")
        .join(dir.0.file_name().unwrap())
        .join("BNAuth.bnauth");
    assert!(Repository::open(alias).is_err());
    let alias = PathBuf::from(dir.0.to_string_lossy().to_uppercase()).join("BNAuth.bnauth");
    assert!(Repository::open(alias).is_err());
    let other = dir.vault();
    assert!(
        std::thread::spawn(move || Repository::open(other).is_err())
            .join()
            .unwrap()
    );
    drop(repo);
    assert!(Repository::open(dir.vault()).is_ok());
}

#[test]
fn hardlinked_main_and_unsupported_versions_are_not_replaced() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    repo.commit(&empty()).unwrap();
    drop(repo);
    fs::hard_link(dir.vault(), dir.0.join("copy.bnauth")).unwrap();
    assert!(Repository::open(dir.vault()).is_err());
    fs::remove_file(dir.0.join("copy.bnauth")).unwrap();
    let rollback = dir
        .0
        .join(format!(".BNAuth.bnauth.{}.rollback", Uuid::new_v4()));
    let valid = fs::read(dir.vault()).unwrap();
    fs::write(&rollback, &valid).unwrap();
    for version in [1, 3] {
        let mut unsupported = serde_json::to_value(empty()).unwrap();
        unsupported["schema_version"] = version.into();
        if version == 1 {
            unsupported
                .as_object_mut()
                .unwrap()
                .remove("group_memberships");
        }
        let bytes = serde_json::to_vec_pretty(&unsupported).unwrap();
        fs::write(dir.vault(), &bytes).unwrap();
        assert_eq!(
            Repository::open(dir.vault()).err().unwrap(),
            ErrorCode::CorruptFile.notice().to_string()
        );
        assert_eq!(fs::read(dir.vault()).unwrap(), bytes);
        assert_eq!(fs::read(&rollback).unwrap(), valid);
    }
}

#[test]
fn v1_or_missing_secrets_are_rejected_without_overwriting_the_original_files() {
    let dir = TestDirectory::new();
    let primary = dir.vault();
    let group_file = dir.0.join("原生分組.bnauth");
    let vault = empty();
    let group = vault.groups[0].id;
    let vault = sample(&vault, 0, "人工驗證器", "", ("", ""))
        .candidate(&vault)
        .unwrap();
    let exported = vault.export_group(group).unwrap();
    let group_bytes = native::encode_group(&exported).unwrap();
    fs::write(&primary, &group_bytes).unwrap();
    assert_eq!(
        Repository::open(primary.clone()).err().unwrap(),
        "E06：類型錯誤\n這是分組備份。\n請先用完整設定檔開啟 BNAuth，再使用「匯入單組備份」。"
    );
    assert_eq!(fs::read(&primary).unwrap(), *group_bytes);
    enum InvalidFile {
        LegacyV1,
        NullSecret,
        MissingSecret,
    }
    use InvalidFile::*;
    for invalid in [LegacyV1, NullSecret, MissingSecret] {
        for (path, snapshot, read) in [
            (&primary, &vault, native::read_full as fn(&Path) -> _),
            (&group_file, &exported, native::read_group),
        ] {
            let mut json = serde_json::to_value(snapshot).unwrap();
            let record = json["authenticators"][0].as_object_mut().unwrap();
            match invalid {
                LegacyV1 => {
                    record.remove("alias").unwrap();
                    record.insert("group_id".into(), serde_json::json!(group));
                    record.insert("sort_order".into(), 0.into());
                    json.as_object_mut().unwrap().remove("group_memberships");
                    json["schema_version"] = 1.into();
                }
                NullSecret => *record.get_mut("secret").unwrap() = serde_json::Value::Null,
                MissingSecret => {
                    record.remove("secret").unwrap();
                }
            }
            let bytes = serde_json::to_vec_pretty(&json).unwrap();
            fs::write(path, &bytes).unwrap();
            assert_eq!(
                read(path).unwrap_err(),
                ErrorCode::CorruptFile.notice().to_string()
            );
            if path == &primary {
                let error = Repository::open(primary.clone()).err().unwrap();
                assert_eq!(error, ErrorCode::CorruptFile.notice().to_string());
            }
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[test]
fn startup_cleans_recovery_files_with_a_readable_primary_or_restores_the_latest_valid_file() {
    let dir = TestDirectory::new();
    let residue = dir.0.join(format!(".BNAuth.bnauth.{}.tmp", Uuid::new_v4()));
    let bytes = native::encode(&empty()).unwrap();
    fs::write(&residue, &*bytes).unwrap();
    let (repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert!(loaded.is_none());
    assert!(!residue.exists());
    assert!(!dir.vault().exists());
    drop(repo);

    let backup = residue.with_extension("BAK");
    let other = dir.0.join(".BNAuth.bnauth.notes.tmp");
    let rollback = residue.with_extension("rollback");
    let recovery = residue.with_extension("recovery");
    let legacy_marker = residue.with_extension("cleanup");
    fs::write(&backup, &*bytes).unwrap();
    fs::write(&other, b"notes").unwrap();
    fs::write(&residue, b"partial save").unwrap();
    fs::write(&rollback, &*bytes).unwrap();
    fs::write(&recovery, b"partial recovery").unwrap();
    fs::write(&legacy_marker, b"legacy cleanup marker").unwrap();
    let primary = empty();
    fs::write(dir.vault(), &*native::encode(&primary).unwrap()).unwrap();
    let (repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&primary));
    assert!(!residue.exists());
    assert!(!rollback.exists());
    assert!(!recovery.exists());
    assert!(!legacy_marker.exists());
    assert_eq!(fs::read(backup).unwrap(), *bytes);
    assert_eq!(fs::read(other).unwrap(), b"notes");
    drop(repo);

    fs::write(dir.vault(), b"damaged primary").unwrap();
    fs::write(&rollback, &*bytes).unwrap();
    fs::write(&recovery, &*bytes).unwrap();
    let error = Repository::open(dir.vault()).err().unwrap();
    assert_eq!(error, ErrorCode::CorruptFile.notice().to_string());
    assert_eq!(fs::read(dir.vault()).unwrap(), b"damaged primary");
    assert_eq!(fs::read(&rollback).unwrap(), *bytes);
    assert_eq!(fs::read(&recovery).unwrap(), *bytes);

    fs::rename(dir.vault(), dir.0.join("damaged-primary.bnauth")).unwrap();
    fs::rename(&recovery, dir.0.join("held-recovery.bnauth")).unwrap();
    let occupied_rollback = hold_open(&rollback, 0);
    let error = Repository::open(dir.vault()).err().unwrap();
    assert_eq!(error, ErrorCode::FileInUse.notice().to_string());
    assert!(!dir.vault().exists());
    drop(occupied_rollback);
    assert_eq!(fs::read(&rollback).unwrap(), *bytes);

    fs::write(&rollback, b"damaged rollback").unwrap();
    fs::write(&recovery, b"damaged recovery").unwrap();
    let error = Repository::open(dir.vault()).err().unwrap();
    assert_eq!(error, ErrorCode::CorruptFile.notice().to_string());
    assert!(!dir.vault().exists());
    assert_eq!(fs::read(&rollback).unwrap(), b"damaged rollback");
    assert_eq!(fs::read(&recovery).unwrap(), b"damaged recovery");

    let mut previous = primary;
    previous.revision = 4;
    let mut latest = previous.clone();
    latest.revision = 5;
    add_test_group(&mut latest, "較新的復原資料");
    fs::write(&rollback, &*native::encode(&previous).unwrap()).unwrap();
    fs::write(&recovery, &*native::encode(&latest).unwrap()).unwrap();
    let (_repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&latest));
    assert_eq!(native::read(&dir.vault()).unwrap().0, latest);
    assert!(!rollback.exists());
    assert!(!recovery.exists());
}

#[test]
fn cross_process_global_mutex_rejects_second_writer() {
    const CHILD: &str = "BNAUTH_STORAGE_LOCK_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        assert_eq!(
            Repository::open(PathBuf::from(path)).err(),
            Some(ErrorCode::FileInUse.notice().to_string())
        );
        return;
    }
    let dir = TestDirectory::new();
    let (repo, _) = Repository::open(dir.vault()).unwrap();
    let thread = std::thread::current();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", thread.name().unwrap(), "--nocapture"])
        .env(CHILD, dir.vault())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "storage lock child failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    drop(repo);
}

#[test]
fn cleanup_retry_requires_manual_removal_of_changed_or_unverifiable_residue() {
    enum Change {
        ChangedBytes,
        HardLink,
        ReplacedWithIdenticalBytes,
    }
    use Change::*;
    for change in [ChangedBytes, HardLink, ReplacedWithIdenticalBytes] {
        let dir = TestDirectory::new();
        let (mut repo, _) = Repository::open(dir.vault()).unwrap();
        let original = repo.commit(&empty()).unwrap().snapshot;
        let candidate = group_edit(&original);
        let residue = repo.fail_with_residue(&candidate);
        let external = dir.0.join("external-cleanup-copy.bin");
        match change {
            ChangedBytes => {
                let mut bytes = fs::read(&residue).unwrap();
                bytes[0] ^= 1;
                fs::write(&residue, bytes).unwrap();
            }
            HardLink => fs::hard_link(&residue, &external).unwrap(),
            ReplacedWithIdenticalBytes => {
                // Keep the original file alive so its ID cannot be reused.
                fs::rename(&residue, &external).unwrap();
                fs::copy(&external, &residue).unwrap();
            }
        }
        let retained_bytes = fs::read(&residue).unwrap();
        let displayed_residue = dir.0.join(residue.file_name().unwrap());
        let manual_delete = ErrorCode::DeleteFailed
            .manual_delete(displayed_residue.display())
            .to_string();
        repo.fault = None;
        for _ in 0..2 {
            assert_eq!(repo.retry_cleanup().unwrap_err(), manual_delete);
            assert!(!repo.is_blocked());
            assert!(repo.cleanup_required());
            assert_eq!(fs::read(&residue).unwrap(), retained_bytes);
        }
        repo.assert_acknowledged(&original);
        assert_eq!(native::read(&dir.vault()).unwrap().0, original);
        assert!(repo.commit(&candidate).is_err());

        fs::remove_file(&residue).unwrap();
        repo.retry_cleanup().unwrap();
        assert!(!repo.cleanup_required());
        assert!(!repo.is_blocked());
        assert_eq!(native::read(&dir.vault()).unwrap().0, original);
        repo.commit_checked(&candidate);
        if !matches!(change, ChangedBytes) {
            assert_eq!(fs::read(external).unwrap(), retained_bytes);
        }
    }
}

#[test]
fn temp_creation_error_keeps_primary_and_allows_retry_without_cleanup() {
    use std::io::ErrorKind;
    for (kind, expected) in [
        (ErrorKind::PermissionDenied, ErrorCode::PermissionDenied),
        (ErrorKind::StorageFull, ErrorCode::DiskFull),
        (ErrorKind::Other, ErrorCode::WriteFailed),
    ] {
        for existing in [false, true] {
            assert_retryable_failure(Fault::TempCreate(kind), existing, expected);
        }
    }
}

#[test]
fn create_new_failure_does_not_delete_the_file_it_did_not_create() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    repo.fault = Some(Fault::TempAlreadyExists);
    let error = repo.commit(&empty()).unwrap_err();
    assert!(error.contains("已保留在原位置"));
    let remnants = find_remnants(&dir.0).unwrap();
    assert_eq!(remnants.len(), 1);
    assert_eq!(
        fs::read(&remnants[0]).unwrap(),
        b"external pre-existing temp"
    );
    assert!(repo.current.is_none());
    assert!(repo.blocked);
    assert!(!dir.vault().exists());
    assert!(repo.cleanup_pending.is_empty());
    assert!(repo.retry_cleanup().is_err());
    assert_eq!(
        fs::read(&remnants[0]).unwrap(),
        b"external pre-existing temp"
    );
}

fn remnant(dir: &TestDirectory, extension: &str) -> PathBuf {
    find_remnants(&dir.0)
        .unwrap()
        .into_iter()
        .find(|path| path.extension().is_some_and(|ext| ext == extension))
        .unwrap_or_else(|| panic!("missing {extension} file"))
}

#[test]
fn rollback_race_keeps_external_main_bytes_and_old_backup() {
    for existing in [false, true] {
        let dir = TestDirectory::new();
        let (mut repo, _) = Repository::open(dir.vault()).unwrap();
        let candidate = prepare_save(&mut repo, existing);
        let old = existing.then(|| fs::read(dir.vault()).unwrap());
        repo.fault = Some(Fault::ExternalChangeBeforeRecovery);
        assert!(repo.commit(&candidate).is_err());
        assert!(repo.blocked);
        let external_path = if existing {
            remnant(&dir, "recovery")
        } else {
            dir.vault()
        };
        assert_eq!(
            fs::read(&external_path).unwrap(),
            b"external recovery content"
        );
        if let Some(old) = old {
            let rollback = remnant(&dir, "rollback");
            assert_eq!(fs::read(rollback).unwrap(), old);
            repo.assert_acknowledged(&native::decode(&old).unwrap());
        } else {
            assert!(repo.current.is_none());
        }
        repo.fault = None;
        assert!(repo.retry_cleanup().is_err());
        assert!(repo.commit(&candidate).is_err());
        assert_eq!(
            fs::read(external_path).unwrap(),
            b"external recovery content"
        );
    }
}

#[test]
fn first_create_install_race_never_overwrites_the_external_main() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    repo.fault = Some(Fault::ExternalFirstCreate);
    assert!(repo.commit(&empty()).is_err());
    assert_eq!(
        fs::read(dir.vault()).unwrap(),
        b"external first-create content"
    );
    assert!(repo.current.is_none());
    assert!(repo.blocked);
    assert!(!find_remnants(&dir.0).unwrap().is_empty());
}

#[test]
fn verified_rollback_prevents_external_writes_through_post_commit_cleanup() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&empty()).unwrap().snapshot;
    let candidate = group_edit(&original);
    repo.fault = Some(Fault::ExternalChangeBeforeCleanup);
    let saved = repo.commit_checked(&candidate);
    assert_eq!(native::read(&dir.vault()).unwrap().0, saved);
    assert!(!repo.blocked);
    assert!(!repo.cleanup_required());
    assert!(find_remnants(&dir.0).unwrap().is_empty());
}

#[test]
fn verified_delete_handle_prevents_write_and_rename_until_disposition() {
    let dir = TestDirectory::new();
    let path = dir.0.join("guarded.tmp");
    fs::write(&path, &*native::encode(&empty()).unwrap()).unwrap();
    let mut file = platform::open_guarded(&path, true).unwrap().unwrap();
    inspect_open(&mut file).unwrap();
    assert!(fs::write(&path, b"must not replace verified content").is_err());
    assert!(fs::rename(&path, dir.0.join("renamed.tmp")).is_err());
    platform::delete_open(&file).unwrap();
    drop(file);
    assert!(!path.exists());
    assert!(!dir.0.join("renamed.tmp").exists());
}

#[test]
fn primary_guard_swap_window_still_detects_byte_only_external_changes() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&empty()).unwrap().snapshot;
    let compact = serde_json::to_vec(&original).unwrap();
    let candidate = group_edit(&original);
    repo.fault = Some(Fault::ExternalReformatBeforeReplace);
    assert!(repo.commit(&candidate).unwrap_err().contains("外部修改"));
    assert!(repo.is_blocked());
    repo.assert_acknowledged(&original);
    let rollback = remnant(&dir, "rollback");
    assert_eq!(fs::read(rollback).unwrap(), compact);
    assert_primary_is_read_only(&dir.vault());
}

#[test]
fn primary_guard_reacquire_failure_preserves_unacknowledged_files_and_blocks() {
    for existing in [false, true] {
        let dir = TestDirectory::new();
        let (mut repo, _) = Repository::open(dir.vault()).unwrap();
        let candidate = prepare_save(&mut repo, existing);
        let previous = repo.current;
        repo.fault = Some(Fault::At(FaultPoint::ReacquirePrimary));
        assert!(
            repo.commit(&candidate)
                .unwrap_err()
                .contains("恢復檔案保護")
        );
        assert!(repo.is_blocked());
        assert!(repo.primary_guard.is_none());
        assert_eq!(repo.current, previous);
        let unacknowledged = fs::read(dir.vault()).unwrap();
        assert_eq!(
            native::decode(&unacknowledged).unwrap(),
            expected_save(&candidate)
        );
        if existing {
            remnant(&dir, "rollback");
        }
        repo.fault = None;
        assert!(repo.commit(&candidate).is_err());
        assert!(repo.retry_cleanup().is_err());
        assert_eq!(fs::read(dir.vault()).unwrap(), unacknowledged);
    }
}

#[test]
fn primary_guard_reacquire_after_rollback_failure_retains_recovery_and_blocks() {
    let dir = TestDirectory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&empty()).unwrap().snapshot;
    let candidate = group_edit(&original);
    let old = fs::read(dir.vault()).unwrap();
    repo.fault = Some(Fault::ReadBackAndReacquire);
    assert!(
        repo.commit(&candidate)
            .unwrap_err()
            .contains("恢復檔案保護")
    );
    assert!(repo.is_blocked());
    assert!(repo.primary_guard.is_none());
    repo.assert_acknowledged(&original);
    assert_eq!(fs::read(dir.vault()).unwrap(), old);
    let recovery = remnant(&dir, "recovery");
    assert_eq!(
        native::read(&recovery).unwrap().0,
        expected_save(&candidate)
    );
    repo.fault = None;
    assert!(repo.commit(&candidate).is_err());
    assert!(repo.retry_cleanup().is_err());
}
