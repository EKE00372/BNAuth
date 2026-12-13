use super::lifecycle_ui_tests::SaveGate;
use super::*;
use crate::app::full_restore::RestoreFile;
use crate::test_support::{add_group, sample};
use bnauth_core::{GroupMembership, Uuid, VaultSnapshot};

pub(super) fn two_entry_vault(
    group_name: &str,
    [first, second]: [&str; 2],
    description: &str,
) -> VaultSnapshot {
    let mut vault = VaultSnapshot::new_empty();
    let group = add_group(&mut vault, group_name);
    let mut record = crate::test_support::credential_record(
        first,
        description,
        "3132333435363738393031323334353637383930",
        "US-1234-5678-9012",
        "AbCd123456",
    );
    vault.append_authenticator(record.clone(), group, 0);
    record.id = Uuid::new_v4();
    record.name = second.into();
    record.secret = bnauth_core::Secret::from_bytes([2; 20]);
    record.serial = Some("US123456789013".into());
    vault.append_authenticator(record, group, 1);
    vault
}

pub(super) fn source() -> VaultSnapshot {
    let mut vault = two_entry_vault(
        " 原備份分組 ",
        ["原始第一筆", "原始第二筆"],
        " 完整備註\r\n原文 ",
    );
    add_group(&mut vault, "來源空分組");
    vault.authenticators[0].alias = "別名A".into();
    vault.authenticators.swap(0, 1);
    vault.validate().unwrap();
    vault
}

pub(super) fn load_preview(ui: &mut GroupUi, source: &VaultSnapshot) {
    ui.app.open_full_restore(&ui.ctx);
    select_restore_file(ui, "完整來源.bnauth", source);
}

fn select_restore_file(ui: &mut GroupUi, path: &str, source: &VaultSnapshot) {
    assert!(matches!(ui.app.dialog, Some(Dialog::FullRestore(_))));
    let preview =
        bnauth_core::prepare_full_restore(ui.app.runtime.app.current.as_deref(), source).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    ui.app.runtime.full_restore_rx = Some(rx);
    tx.send(Ok(Some(RestoreFile {
        path: path.into(),
        preview,
    })))
    .unwrap();
    ui.app.poll_runtime(&ui.ctx);
    ui.advance(3);
}

#[test]
fn full_backup_counts_all_saved_data_and_cancelling_never_changes_query_or_selection() {
    let mut ui = GroupUi::new();
    let original = ui.app.runtime.app.current.clone().unwrap();
    let group = ui.app.model.groups[2].id;
    ui.app.switch_group(group);
    ui.app.query = "星港#2037".into();
    let selected = ui.app.visible_ids()[0];
    ui.app.selected.insert(selected);
    ui.app.open_export(&ui.ctx, ExportTarget::Full);
    ui.advance(3);
    assert_eq!(
        ui.points(&format!(
            "匯出所有資料，共 {} 個分組、{} 個驗證器。",
            original.groups.len(),
            original.authenticators.len()
        ))
        .len(),
        1
    );
    assert_eq!(ui.points("另存新檔").len(), 1);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());
    assert!(ui.app.runtime.export_job.is_none());
    assert_eq!(ui.app.runtime.app.current.as_ref(), Some(&original));
    assert_eq!(ui.app.selected, BTreeSet::from([selected]));
    assert_eq!(ui.app.group, group);
    assert_eq!(ui.app.query, "星港#2037");
}

impl GroupUi {
    pub(super) fn assert_pending_restore(
        &self,
        original: &VaultSnapshot,
        mut backup: VaultSnapshot,
    ) -> VaultSnapshot {
        assert_eq!(self.current(), original);
        backup.vault_id = original.vault_id;
        backup.revision = original.revision;
        assert_eq!(self.app.runtime.app.pending_snapshot(), Some(&backup));
        backup
    }
}

#[test]
fn replacement_requires_explicit_confirmation_and_only_resets_ui_and_clock_after_save_ack() {
    let mut ui = GroupUi::new();
    let original = ui.current().clone();
    use_restore_repository(&mut ui, Some(original.clone()), false);
    let source = source();
    let group = ui.app.model.groups[2].id;
    ui.app.switch_group(group);
    ui.app.query = "星港#2037".into();
    let selected = ui.app.visible_ids()[0];
    ui.app.selected.insert(selected);
    ui.app.runtime.clock.note_failure("舊校時錯誤".into());
    let (_tx, rx) = std::sync::mpsc::channel();
    ui.app.runtime.sync_rx = Some(rx);
    load_preview(&mut ui, &source);
    assert!(text_is_red(&ui, "完整還原會取代目前資料庫。"));
    assert_eq!(ui.points("備份包含 3 個分組、2 個驗證器。").len(), 1);
    assert_eq!(ui.points("2.  原備份分組  · 2 個").len(), 1);
    assert_eq!(ui.points("3. 來源空分組 · 0 個").len(), 1);
    ui.click(ui.point("還原"));
    assert!(
        ui.app.dialog.is_some(),
        "replacement must still await its checkbox"
    );
    assert!(!ui.app.runtime.app.saving);
    assert_eq!(ui.current(), &original);
    ui.click(ui.point("我已知曉目前資料將被全部取代。"));
    ui.click(ui.point("還原"));
    assert!(ui.app.dialog.is_none());
    assert!(ui.app.runtime.app.saving);
    let expected = ui.assert_pending_restore(&original, source);
    assert_eq!(ui.app.group, group);
    assert_eq!(ui.app.query, "星港#2037");
    assert_eq!(ui.app.selected, BTreeSet::from([selected]));
    assert_eq!(ui.app.runtime.clock.last_error(), Some("舊校時錯誤"));
    wait_runtime(&mut ui);
    assert_eq!(ui.app.group, expected.groups[0].id);
    ui.assert_committed(expected);
    assert!(ui.app.query.is_empty());
    assert!(ui.app.selected.is_empty());
    assert!(ui.app.runtime.clock.last_error().is_none());
    assert!(!ui.app.runtime.clock.is_synced());
    assert!(ui.app.runtime.sync_rx.is_none());
    assert_eq!(ui.app.runtime.sync_requests, 0);
    assert!(ui.app.runtime.pending_save.is_none());
}

#[test]
fn confirmed_restore_always_saves_the_backup_even_when_unchanged() {
    let mut original = source();
    original.revision = 7;
    for changed in [false, true] {
        let mut ui = GroupUi::new();
        use_restore_repository(&mut ui, Some(original.clone()), false);
        let mut backup = original.clone();
        if changed {
            backup.vault_id = Uuid::new_v4();
            backup.revision = 88;
            backup.authenticators[0].alias = "另一別名".into();
            backup.group_memberships[0].sort_order = 1;
            backup.group_memberships[1].sort_order = 0;
            backup.group_memberships.push(GroupMembership {
                group_id: backup.groups[0].id,
                authenticator_id: backup.authenticators[0].id,
                sort_order: 0,
            });
            backup.group_memberships.swap(0, 1);
            backup.authenticators.swap(0, 1);
        }
        ui.app.switch_group(ui.app.model.groups[1].id);
        ui.app.query = "原始".into();
        let selected = ui.app.visible_ids()[0];
        ui.app.selected.insert(selected);
        let clears = ui.app.otp_cache.clears;
        load_preview(&mut ui, &backup);
        ui.click(ui.point("我已知曉目前資料將被全部取代。"));
        ui.click(ui.point("還原"));
        assert!(ui.app.dialog.is_none());
        assert!(ui.app.runtime.app.saving);
        let expected = ui.assert_pending_restore(&original, backup);
        wait_runtime(&mut ui);
        assert_eq!(ui.app.group, expected.groups[0].id);
        ui.assert_committed(expected);
        assert!(ui.app.query.is_empty());
        assert!(ui.app.selected.is_empty());
        assert_eq!(ui.app.otp_cache.clears, clears + 1);
        assert_eq!(
            ui.app.notifications.visible(Instant::now()),
            ["已還原完整資料庫"]
        );
    }
}

#[test]
fn first_restore_needs_no_replace_checkbox_and_creates_a_complete_database_after_ack() {
    let mut ui = GroupUi::new();
    use_restore_repository(&mut ui, None, false);
    assert_eq!(ui.app.runtime.app.phase, bnauth_app::Phase::Missing);
    let source = source();
    load_preview(&mut ui, &source);
    assert!(ui.points("我已知曉目前資料將被全部取代。").is_empty());
    assert_eq!(ui.points("將在 EXE 同目錄建立 BNAuth.bnauth。").len(), 1);
    ui.click(ui.point("還原"));
    assert!(ui.app.runtime.app.current.is_none());
    assert!(ui.app.runtime.app.saving);
    wait_runtime(&mut ui);
    let restored = ui.current();
    assert_eq!(restored.groups, source.groups);
    assert_eq!(restored.authenticators, source.authenticators);
    assert_eq!(restored.group_memberships, source.group_memberships);
    assert_ne!(restored.vault_id, source.vault_id);
    assert_eq!(restored.revision, 1);
    assert_eq!(ui.app.runtime.app.phase, bnauth_app::Phase::Ready);
    assert!(ui.app.runtime.pending_save.is_none());
}

#[test]
fn cancelled_or_failed_read_preserves_the_vault_and_releases_the_close_guard() {
    let mut ui = GroupUi::new();
    let original = ui.app.runtime.app.current.clone();
    load_preview(&mut ui, &source());
    assert_eq!(ui.points("檔案：完整來源.bnauth").len(), 1);
    ui.click(ui.point("我已知曉目前資料將被全部取代。"));
    let (tx, rx) = std::sync::mpsc::channel();
    ui.app.runtime.full_restore_rx = Some(rx);
    assert!(ui.app.runtime.close_blocked());
    ui.frame(Vec::new());
    ui.click(ui.point("×"));
    assert!(matches!(ui.app.dialog, Some(Dialog::FullRestore(_))));
    tx.send(Ok(None)).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert!(matches!(&ui.app.dialog, Some(Dialog::FullRestore(form))
        if form.loaded.is_some() && form.confirmed && form.error.is_empty()));
    assert!(!ui.app.runtime.close_blocked());
    ui.frame(Vec::new());
    assert_eq!(ui.points("檔案：完整來源.bnauth").len(), 1);

    let mut another = source();
    another.groups[1].name = "另一份備份的分組".into();
    select_restore_file(&mut ui, "另一份.bnauth", &another);
    assert_eq!(ui.points("檔案：另一份.bnauth").len(), 1);
    assert_eq!(ui.points("2. 另一份備份的分組 · 2 個").len(), 1);
    assert!(matches!(&ui.app.dialog, Some(Dialog::FullRestore(form)) if !form.confirmed));
    ui.click(ui.point("還原"));
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.runtime.app.current, original);
    ui.click(ui.point("我已知曉目前資料將被全部取代。"));
    assert!(matches!(&ui.app.dialog, Some(Dialog::FullRestore(form)) if form.confirmed));

    let (tx, rx) = std::sync::mpsc::channel();
    ui.app.runtime.full_restore_rx = Some(rx);
    // The checked preview is still visible while another file is being read.
    ui.frame(Vec::new());
    ui.click(ui.point("還原"));
    assert!(!ui.app.runtime.app.has_pending());
    let error = bnauth_core::ErrorCode::ReadFailed.notice().to_string();
    tx.send(Err(error.clone())).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert!(ui.app.runtime.full_restore_rx.is_none());
    assert!(!ui.app.runtime.close_blocked());
    assert!(
        matches!(&ui.app.dialog, Some(Dialog::FullRestore(form)) if form.loaded.is_none() && !form.confirmed)
    );
    let (tx, rx) = std::sync::mpsc::channel();
    ui.app.runtime.full_restore_rx = Some(rx);
    tx.send(Ok(None)).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert!(!ui.app.runtime.close_blocked());
    ui.frame(Vec::new());
    assert_eq!(ui.points(&error).len(), 1);
    assert!(ui.points("還原").is_empty());
    assert_eq!(ui.app.runtime.app.current, original);
}

fn use_restore_repository(
    ui: &mut GroupUi,
    original: Option<VaultSnapshot>,
    fail_first: bool,
) -> SaveGate {
    ui.app.dialog = None;
    if original.is_none() {
        ui.app.model = VaultModel::from_snapshot(&VaultSnapshot::new_empty());
        ui.app.group = ui.app.model.default_group();
    }
    let gate = SaveGate::default();
    gate.load(ui, original);
    gate.fail_next(usize::from(fail_first));
    gate.release();
    gate
}

#[test]
fn failed_restore_keeps_its_candidate_for_retry_and_discard_clears_pending_ui_intent() {
    for (retry, late_manual) in [(false, false), (true, false), (true, true)] {
        let mut ui = GroupUi::new();
        let mut original = ui.current().clone();
        let mut backup = source();
        let local_clock = sample(500).record;
        let backup_clock = sample(250).record;
        original.service_time_sync.battlenet = Some(local_clock.clone());
        backup.service_time_sync.battlenet = Some(backup_clock.clone());
        let attempts = use_restore_repository(&mut ui, Some(original.clone()), true);
        ui.app.query = "失敗時保留搜尋".into();
        let manual_reply = late_manual.then(|| ui.start_manual_sync());
        load_preview(&mut ui, &backup);
        ui.click(ui.point("我已知曉目前資料將被全部取代。"));
        ui.click(ui.point("還原"));
        wait_runtime(&mut ui);
        let mut expected = ui.assert_pending_restore(&original, backup);
        assert_eq!(ui.app.runtime.clock.last_success(), Some(&local_clock));
        assert_eq!(ui.app.query, "失敗時保留搜尋");
        assert_eq!(attempts.commits(), 1);
        ui.view = TestView::Saving;
        ui.frame(Vec::new());
        assert!(!ui.points(bnauth_core::WRITE_FAILED_NOTICE).is_empty());
        if retry {
            let expected_clock = if let Some(tx) = manual_reply {
                let fresh = sample(900);
                let record = fresh.record.clone();
                tx.send(Ok(fresh)).unwrap();
                ui.app.poll_runtime(&ui.ctx);
                assert_eq!(ui.app.runtime.pending_clock_record.as_ref(), Some(&record));
                assert!(!ui.app.runtime.app.saving);
                record
            } else {
                let reading = bnauth_core::clock::ClockObservation::at(
                    bnauth_core::now_ms() + 3_600_000,
                    Instant::now(),
                );
                ui.app.poll_runtime_with_clock(&ui.ctx, || reading);
                assert_eq!(ui.app.runtime.clock.last_success(), Some(&local_clock));
                backup_clock.clone()
            };
            assert_eq!(ui.app.runtime.app.pending_snapshot(), Some(&expected));
            ui.click(ui.point("重試"));
            expected.service_time_sync.battlenet = Some(expected_clock.clone());
            assert_eq!(ui.app.runtime.app.pending_snapshot(), Some(&expected));
            wait_runtime(&mut ui);
            assert_eq!(attempts.commits(), 2);
            ui.assert_committed(expected);
            assert_eq!(ui.app.runtime.clock.last_success(), Some(&expected_clock));
            assert!(ui.app.runtime.pending_clock_record.is_none());
            assert!(!ui.app.runtime.app.has_pending());
            assert!(ui.app.query.is_empty());
        } else {
            ui.discard_unchanged(&original);
            assert_eq!(ui.app.runtime.clock.last_success(), Some(&local_clock));
            assert_eq!(ui.app.query, "失敗時保留搜尋");
            assert_eq!(attempts.commits(), 1);
        }
        assert_eq!(ui.app.runtime.sync_requests, usize::from(late_manual));
        assert!(ui.app.runtime.pending_save.is_none());
    }
}
