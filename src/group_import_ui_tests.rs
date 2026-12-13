use super::lifecycle_ui_tests::gated_repository;
use super::*;
use bnauth_core::{Uuid, VaultSnapshot};

fn source() -> VaultSnapshot {
    let vault =
        full_restore_ui_tests::two_entry_vault("匯入來源分組", ["第一筆", "第二筆"], "完整備註");
    vault.export_group(vault.groups[1].id).unwrap()
}

fn select_group_file(ui: &mut GroupUi, source: &VaultSnapshot) {
    assert!(matches!(ui.app.dialog, Some(Dialog::GroupImport(_))));
    let source = source.clone();
    ui.app
        .start_group_import_job(move || {
            let source = bnauth_core::ValidatedBackup::for_import(source, true)?;
            Ok(Some(("來源分組.bnauth".into(), source)))
        })
        .unwrap();
}

fn show_loaded(ui: &mut GroupUi, source: &VaultSnapshot) {
    ui.app.open_group_import(&ui.ctx);
    select_group_file(ui, source);
    wait_group_import_preview(ui);
}

fn assert_summary(ui: &GroupUi, name: &str, count: usize) {
    let summary = format!("匯入「{name}」分組，內有 {count} 個驗證器。");
    assert_eq!(ui.points(&summary).len(), 1);
}

fn wait_group_import_preview(ui: &mut GroupUi) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.app.runtime.group_import_rx.is_some() {
        ui.app.poll_runtime(&ui.ctx);
        assert!(
            Instant::now() < deadline,
            "group import preview did not finish"
        );
        std::thread::yield_now();
    }
    ui.advance(3);
}

fn preview_ui() -> (GroupUi, VaultSnapshot) {
    let mut ui = GroupUi::new();
    let source = source();
    let mut target = VaultSnapshot::new_empty();
    for (index, mut record) in source.authenticators.iter().cloned().enumerate() {
        record.id = Uuid::new_v4();
        target.append_authenticator(record, target.groups[0].id, index as u32);
    }
    ui.use_memory_vault(target);
    show_loaded(&mut ui, &source);
    (ui, source)
}

#[test]
fn preview_cancel_is_read_only_and_confirmation_commits_then_reveals_the_imported_group() {
    let (mut ui, source) = preview_ui();
    let original = ui.app.runtime.app.current.clone();
    let existing = ui.app.model.entries[0].record.clone();
    let cached = ui.first_code();
    assert_summary(&ui, "匯入來源分組", 2);
    assert_eq!(ui.points("有 2 個密鑰已存在，將沿用本機資料。").len(), 1);
    assert_eq!(ui.points("第一筆驗證器：第一筆").len(), 1);
    for (time, code) in [(59_000, "9428 7082"), (60_000, "3735 9152")] {
        ui.app.runtime.frame_time = time;
        ui.frame(Vec::new());
        assert_eq!(ui.points("目前驗證碼").len(), 1);
        assert_eq!(ui.points(code).len(), 1);
    }
    assert_eq!(ui.app.runtime.app.current, original);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.runtime.app.current, original);
    assert_eq!(ui.app.runtime.sync_requests, 0);
    ui.app.query = "第一筆".into();
    ui.app.select_all_visible();
    assert_eq!(ui.app.selected, BTreeSet::from([existing.id]));
    let sender = ui.start_manual_sync();
    show_loaded(&mut ui, &source);
    let sample = crate::test_support::sample(150);
    let expected_clock = sample.record.clone();
    sender.send(Ok(sample)).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert_eq!(ui.app.runtime.app.current, original);
    assert!(!ui.app.runtime.app.has_pending());
    ui.click(ui.point("匯入"));
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.query, "第一筆");
    assert!(ui.app.selected.contains(&existing.id));
    assert_eq!(
        ui.app.runtime.app.current, original,
        "only an acknowledged save may update the vault"
    );
    wait_runtime(&mut ui);
    assert_eq!(ui.current().revision, 1);
    assert_eq!(ui.app.model.group_name(ui.app.group), Some("匯入來源分組"));
    assert_eq!(ui.app.model.entry(existing.id).unwrap().record, existing);
    assert_eq!(ui.first_code(), cached);
    assert!(ui.app.query.is_empty());
    assert!(ui.app.selected.is_empty());
    let saved = ui.current();
    assert_eq!(
        saved.service_time_sync.battlenet.as_ref(),
        Some(&expected_clock)
    );
    assert_eq!(
        saved.authenticators,
        original.as_ref().unwrap().authenticators
    );
    assert_eq!(saved.group_memberships.len(), 4);
    assert_eq!(ui.app.model.rows_in_group(ui.app.group), &[0, 1]);
    assert_ne!(saved.groups.last().unwrap().id, source.groups[0].id);
    assert!(ui.app.runtime.pending_save.is_none());
    assert_eq!(
        ui.app.runtime.sync_requests, 1,
        "the calibration saved with the group import skips automatic synchronization"
    );
}

#[test]
fn same_name_import_creates_the_next_available_group_and_preserves_existing_records() {
    let mut source = source();
    source.groups[0].name = "PTR".into();
    let mut original = VaultSnapshot::new_empty();
    let mut existing_group = source.groups[0].clone();
    existing_group.sort_order = 1;
    original.groups.push(existing_group);
    original.authenticators.clone_from(&source.authenticators);
    original
        .group_memberships
        .clone_from(&source.group_memberships);

    let mut ui = GroupUi::new();
    ui.use_memory_vault(original);
    for destination in ["PTR(2)", "PTR(3)"] {
        let original = ui.current().clone();
        show_loaded(&mut ui, &source);
        assert_summary(&ui, destination, 2);
        assert_eq!(ui.points("匯入").len(), 1);
        assert!(!ui.app.runtime.app.has_pending());
        ui.click(ui.point("匯入"));
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
        wait_runtime(&mut ui);

        let saved = ui.current();
        let imported_group = saved
            .groups
            .iter()
            .find(|group| group.name == destination)
            .unwrap();
        assert_eq!(saved.groups.len(), original.groups.len() + 1);
        assert_eq!(
            &saved.groups[..original.groups.len()],
            original.groups.as_slice()
        );
        assert_eq!(saved.revision, original.revision + 1);
        assert_eq!(ui.app.model.group_name(ui.app.group), Some(destination));
        assert_eq!(saved.authenticators, original.authenticators);
        assert_eq!(ui.app.model.rows_in_group(ui.app.group), &[0, 1]);
        assert_ne!(imported_group.id, source.groups[0].id);
        let start = original.group_memberships.len();
        assert_eq!(
            saved.group_memberships.len(),
            start + source.authenticators.len()
        );
        for (index, membership) in saved.group_memberships.iter().skip(start).enumerate() {
            assert_eq!(membership.group_id, imported_group.id);
            assert_eq!(membership.sort_order, index as u32);
            assert_eq!(membership.authenticator_id, source.authenticators[index].id);
        }
    }
}

#[test]
fn mixed_import_displays_both_notices_and_keeps_the_local_first_member() {
    let mut ui = GroupUi::new();
    ui.size = MINIMUM_SIZE;
    let mut source = source();
    source.authenticators[1].alias = "Taken".into();
    let mut target = VaultSnapshot::new_empty();
    let mut local = source.authenticators[0].clone();
    local.name = "本機".into();
    local.alias = "Taken".into();
    local.description.clear();
    local.serial = None;
    local.restore_code = None;
    target.append_authenticator(local.clone(), target.groups[0].id, 0);
    ui.use_memory_vault(target);
    show_loaded(&mut ui, &source);
    assert_eq!(ui.points("第一筆驗證器：本機").len(), 1);
    assert_eq!(ui.points("有 1 個密鑰已存在，將沿用本機資料。").len(), 1);
    assert_eq!(ui.points("有 1 個別名重複，匯入時將留空。").len(), 1);
    ui.click(ui.point("匯入"));
    wait_runtime(&mut ui);
    let saved = ui.current();
    assert_eq!(saved.authenticators[0], local);
    assert!(saved.authenticators[1].alias.is_empty());
    assert_eq!(source.authenticators[1].alias, "Taken");
    assert_eq!(ui.app.model.rows_in_group(ui.app.group), &[0, 1]);
}

#[test]
fn import_uses_current_slots_aliases_and_group_names_after_edits_and_deletion() {
    let mut source = source();
    source.groups[0].name = "PTR".into();
    source.authenticators[1].alias = "Taken".into();
    let mut target = VaultSnapshot::new_empty();
    let mut existing = source.groups[0].clone();
    existing.name = "PTR(2)".into();
    existing.sort_order = 1;
    target.groups.push(existing);

    // Deleting the first local row will move the reused record into its slot.
    let mut deleted = source.authenticators[1].clone();
    deleted.secret = bnauth_core::Secret::from_bytes([3; 20]);
    deleted.id = Uuid::new_v4();
    deleted.alias = "Released".into();
    let mut reused = source.authenticators[0].clone();
    reused.alias = "Old".into();
    target.append_authenticator(deleted.clone(), target.groups[0].id, 0);
    target.append_authenticator(reused, target.groups[0].id, 1);
    source.append_authenticator(deleted, source.groups[0].id, 2);
    let mut ui = GroupUi::new();
    ui.use_memory_vault(target);
    ui.open(Dialog::groups(&ui.app.model));
    let Some(Dialog::Groups { draft, .. }) = &mut ui.app.dialog else {
        unreachable!()
    };
    draft.rename_group_at(1, "ptr").unwrap();
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    ui.app
        .save_entry_edit(
            ui.app.model.entries[1].record.id,
            &mut EntryFields {
                name: "本機".into(),
                alias: "Taken".into(),
                ..Default::default()
            },
        )
        .unwrap();
    wait_runtime(&mut ui);
    ui.open(Dialog::Delete(vec![ui.app.model.entries[0].record.id]));
    ui.click(ui.point("確認"));
    wait_runtime(&mut ui);

    show_loaded(&mut ui, &source);
    assert_summary(&ui, "PTR(2)", 3);
    assert_eq!(ui.points("第一筆驗證器：本機").len(), 1);
    ui.click(ui.point("匯入"));
    wait_runtime(&mut ui);
    let saved = ui.current();
    assert_eq!(saved.authenticators.len(), 3);
    assert_eq!(saved.authenticators[0].alias, "Taken");
    assert!(saved.authenticators[1].alias.is_empty());
    assert_eq!(saved.authenticators[2].alias, "Released");
    assert_eq!(ui.app.model.rows_in_group(ui.app.group), &[0, 1, 2]);
    assert!(!ui.app.model.alias_in_use("Old", None));
    assert!(ui.app.model.alias_in_use("Released", None));
    saved.validate().unwrap();
}

#[test]
fn large_group_import_summarizes_reuse_and_replaces_the_counts_when_picking_another_file() {
    let mut ui = GroupUi::new();
    ui.size = MINIMUM_SIZE;
    let target = list_vault(998);
    let mut backup = target.export_group(target.groups[1].id).unwrap();
    for (index, record) in backup.authenticators.iter_mut().enumerate() {
        record.name = format!("備份 {index:04}");
    }
    ui.use_memory_vault(target);
    show_loaded(&mut ui, &backup);
    assert_summary(&ui, "Group 1(2)", 100);
    let reused = "有 100 個密鑰已存在，將沿用本機資料。";
    assert_eq!(ui.points(reused).len(), 1);
    assert_eq!(ui.points("第一筆驗證器：Row 0100").len(), 1);
    assert_eq!(ui.points("匯入").len(), 1);

    select_group_file(&mut ui, &source());
    wait_group_import_preview(&mut ui);
    assert!(ui.points(reused).is_empty());
    assert_summary(&ui, "匯入來源分組", 2);
    assert_eq!(ui.points("第一筆驗證器：第一筆").len(), 1);
}

#[test]
fn cancelled_picker_keeps_preview_but_a_failed_load_clears_it_and_releases_the_close_guard() {
    let (mut ui, _) = preview_ui();
    let original = ui.app.runtime.app.current.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    ui.app.runtime.group_import_rx = Some(rx);
    assert!(ui.app.runtime.close_blocked());
    ui.frame(Vec::new());
    ui.click(ui.point("×"));
    assert!(matches!(ui.app.dialog, Some(Dialog::GroupImport(_))));
    tx.send(Ok(None)).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert!(matches!(&ui.app.dialog, Some(Dialog::GroupImport(form)) if form.loaded.is_some()));
    let (tx, rx) = std::sync::mpsc::channel();
    ui.app.runtime.group_import_rx = Some(rx);
    ui.frame(Vec::new());
    ui.click(ui.point("匯入"));
    assert!(!ui.app.runtime.app.has_pending());
    let error = bnauth_core::ErrorCode::CorruptFile.notice().to_string();
    tx.send(Err(error.clone())).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert!(!ui.app.runtime.close_blocked());
    ui.app.start_group_import_job(|| Ok(None)).unwrap();
    wait_group_import_preview(&mut ui);
    assert!(ui.points("匯入").is_empty());
    assert_eq!(ui.points(&error).len(), 1);
    assert!(!ui.app.runtime.close_blocked());
    assert_eq!(ui.app.runtime.app.current, original);
}

#[test]
fn empty_group_file_is_rejected_and_another_file_can_be_imported() {
    let mut source = source();
    let mut ui = GroupUi::new();
    let target = list_vault(999);
    source.groups[0].name = target.groups[1].name.clone();
    source.authenticators.truncate(1);
    source.group_memberships.truncate(1);
    let mut empty = source.clone();
    empty.authenticators.clear();
    empty.group_memberships.clear();
    ui.use_memory_vault(target.clone());
    show_loaded(&mut ui, &empty);
    assert_eq!(ui.points("分組為空，無可匯入的驗證器").len(), 1);
    assert!(matches!(&ui.app.dialog, Some(Dialog::GroupImport(form)) if form.loaded.is_none()));
    assert!(ui.points("匯入").is_empty());
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&target));

    select_group_file(&mut ui, &source);
    wait_group_import_preview(&mut ui);
    assert!(ui.points("分組為空，無可匯入的驗證器").is_empty());
    assert_summary(&ui, "Group 1(2)", 1);
    ui.click(ui.point("匯入"));
    wait_runtime(&mut ui);
    let saved = ui.current();
    assert_eq!(saved.groups.len(), target.groups.len() + 1);
    assert_eq!(saved.authenticators.len(), target.authenticators.len() + 1);
    assert_eq!(saved.revision, target.revision + 1);
    assert_eq!(ui.app.model.group_name(ui.app.group), Some("Group 1(2)"));
}

#[test]
fn truncated_import_name_is_numbered_before_preview_and_saved_as_shown() {
    let mut ui = GroupUi::new();
    ui.size = MINIMUM_SIZE;
    let mut backup = source();
    let mut target = VaultSnapshot::new_empty();
    let original = "魔獸世界台服正式服公會團";
    for name in [original, "魔獸世界台服正式服公(2)"] {
        crate::test_support::add_group(&mut target, name);
    }
    ui.use_memory_vault(target.clone());
    backup.groups[0].name = format!("{original}備份");
    show_loaded(&mut ui, &backup);
    let name = "魔獸世界台服正式服公(3)";
    assert_summary(&ui, name, 2);
    assert_eq!(ui.points("第一筆驗證器：第一筆").len(), 1);
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&target));
    assert!(!ui.app.runtime.app.has_pending());
    ui.assert_preview_code(&backup.authenticators[0].secret);
    assert_eq!(ui.app.runtime.sync_requests, 0);
    ui.click(ui.point("匯入"));
    wait_runtime(&mut ui);
    assert_eq!(ui.app.runtime.sync_requests, 1);
    let saved = ui.app.runtime.app.current.as_ref().unwrap();
    assert_eq!(saved.groups.last().unwrap().name, name);
    assert_eq!(
        &saved.groups[..target.groups.len()],
        target.groups.as_slice()
    );
    assert_eq!(saved.revision, 1);
    assert_eq!(ui.app.model.rows_in_group(ui.app.group), &[0, 1]);
    assert_eq!(backup.groups[0].name, format!("{original}備份"));
    saved.validate().unwrap();
}

#[test]
fn picking_another_file_replaces_the_shortened_group_preview() {
    let mut ui = GroupUi::new();
    ui.use_memory_vault(VaultSnapshot::new_empty());
    let mut backup = source();
    backup.groups[0].name = "舊組名".repeat(10);
    show_loaded(&mut ui, &backup);
    let proposed = format!("匯入「{}」分組，內有 2 個驗證器。", "舊組名".repeat(4));
    assert_eq!(ui.points(&proposed).len(), 1);
    ui.app.start_group_import_job(|| Ok(None)).unwrap();
    wait_group_import_preview(&mut ui);
    assert_eq!(ui.points(&proposed).len(), 1);
    select_group_file(&mut ui, &source());
    wait_group_import_preview(&mut ui);
    assert!(ui.points(&proposed).is_empty());
    assert_summary(&ui, "匯入來源分組", 2);
    ui.click(ui.point("×"));
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.model.groups.len(), 1);
}

#[test]
fn failed_import_preserves_the_candidate_and_retry_or_discard_does_not_duplicate_data() {
    for retry in [false, true] {
        let (mut ui, mut backup) = preview_ui();
        let gate = gated_repository(&mut ui, 1);
        gate.release();
        let original = ui.current().clone();
        backup.groups[0].name = "跨組備份".repeat(4);
        select_group_file(&mut ui, &backup);
        wait_group_import_preview(&mut ui);
        let name = "跨組備份".repeat(3);
        assert_summary(&ui, &name, 2);
        ui.click(ui.point("匯入"));
        wait_runtime(&mut ui);
        assert_eq!(ui.current(), &original);
        let pending = ui.app.runtime.app.pending_snapshot().unwrap().clone();
        pending.validate().unwrap();
        assert_eq!(pending.revision, original.revision);
        assert_eq!(pending.groups.last().unwrap().name, name);
        assert_eq!(pending.authenticators, original.authenticators);
        assert_eq!(pending.groups.len(), original.groups.len() + 1);
        assert_eq!(
            pending.group_memberships.len(),
            original.group_memberships.len() + 2
        );
        assert_eq!(ui.app.runtime.sync_requests, 0);
        assert_eq!(gate.commits(), 1);
        ui.view = TestView::Saving;
        ui.frame(Vec::new());
        assert!(!ui.points(bnauth_core::WRITE_FAILED_NOTICE).is_empty());
        if retry {
            ui.click(ui.point("重試"));
            wait_runtime(&mut ui);
            ui.assert_committed(pending);
            assert_eq!(ui.app.model.group_name(ui.app.group), Some(name.as_str()));
            assert_eq!(gate.commits(), 2);
        } else {
            ui.discard_unchanged(&original);
            assert_eq!(ui.app.group, original.groups[0].id);
            assert_eq!(gate.commits(), 1);
        }
        assert!(ui.app.runtime.pending_save.is_none());
        assert_eq!(ui.app.runtime.sync_requests, usize::from(retry));
    }
}
