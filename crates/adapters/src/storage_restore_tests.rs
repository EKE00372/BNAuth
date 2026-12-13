use super::tests::add_test_group;
use super::*;
use crate::common::{Directory, sample};

fn replacement(original: &VaultSnapshot) -> VaultSnapshot {
    let mut source = VaultSnapshot::new_empty();
    add_test_group(&mut source, " 完整還原的分組保留空格 ");
    add_test_group(&mut source, "空組");
    source = sample(
        &source,
        1,
        " 原標題 ",
        " 完整備註\r\n第二行 ",
        ("US123456789012", "AbCd123456"),
    )
    .candidate(&source)
    .unwrap();
    source.authenticators[0].alias = "跨組-A".into();
    source.group_memberships.push(bnauth_core::GroupMembership {
        group_id: source.groups[0].id,
        authenticator_id: source.authenticators[0].id,
        sort_order: 0,
    });
    source.vault_id = original.vault_id;
    source.revision = original.revision;
    source
}

#[test]
fn replacement_keeps_complete_restored_data_after_reopen_without_making_a_copy() {
    let dir = Directory::new();
    let mut original = replacement(&VaultSnapshot::new_empty());
    original.revision = 1;
    let old_bytes = serde_json::to_vec(&original).unwrap();
    fs::write(dir.vault(), &old_bytes).unwrap();
    let (mut repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&original));
    assert_eq!(fs::read(dir.vault()).unwrap(), old_bytes);
    let mut backup = replacement(&VaultSnapshot::new_empty());
    backup.revision = 7;
    let source = dir.0.join("完整備份.bnauth");
    let mut external = backup.clone();
    external.groups[1].name.push_str("超出部分");
    let source_bytes = serde_json::to_vec(&external).unwrap();
    fs::write(&source, &source_bytes).unwrap();
    let preview = bnauth_core::prepare_full_restore_from_validated(
        loaded.as_ref().map(Into::into),
        native::read_full_for_restore(&source).unwrap(),
    )
    .unwrap();
    let restored = repo.commit_checked(&preview.candidate);
    backup.revision = original.revision + 1;
    backup.vault_id = original.vault_id;
    assert_eq!(restored, backup);
    assert_eq!(fs::read(source).unwrap(), source_bytes.as_slice());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    drop(repo);
    let (repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded, Some(restored));
    drop(repo);
}

#[test]
fn first_restore_creates_primary_without_a_previous_copy() {
    let dir = Directory::new();
    let (mut repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert!(loaded.is_none());
    let restored = repo.commit_checked(&replacement(&VaultSnapshot::new_empty()));
    assert_eq!(restored.revision, 1);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    drop(repo);
    let (repo, loaded) = Repository::open(dir.vault()).unwrap();
    assert_eq!(loaded, Some(restored));
    drop(repo);
}

#[test]
fn failed_restore_keeps_the_original_primary_until_retry_succeeds() {
    let dir = Directory::new();
    let (mut repo, _) = Repository::open(dir.vault()).unwrap();
    let original = repo.commit(&VaultSnapshot::new_empty()).unwrap().snapshot;
    let bytes = fs::read(dir.vault()).unwrap();
    let candidate = replacement(&original);
    candidate.validate().unwrap();
    repo.fault = Some(Fault::At(FaultPoint::BeforeReplace));
    let before_failure = native::json_decode_calls();
    assert!(repo.commit(&candidate).is_err());
    assert_eq!(native::json_decode_calls() - before_failure, 0);
    assert_eq!(fs::read(dir.vault()).unwrap(), bytes);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    repo.assert_acknowledged(&original);
    repo.fault = None;
    repo.commit_checked(&candidate);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}
