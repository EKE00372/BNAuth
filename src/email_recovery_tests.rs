use super::add_ui_test_support::{replace as replace_editor, *};
use super::*;
use crate::app::email_recovery::Reply;
use bnauth_core::{ErrorCode, Secret, VaultSnapshot};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc::{self, Sender},
};

const EMAIL: &str = "fixture@example.com.tw";
const NAME: &str = "人工恢復驗證器";

fn mock_reply(ui: &mut GroupUi) -> (Sender<Reply>, Rc<Cell<usize>>) {
    let (sender, receiver) = mpsc::channel();
    let receiver = RefCell::new(Some(receiver));
    let requests = Rc::new(Cell::new(0));
    let count = requests.clone();
    ui.app.runtime.recovery_dispatch = Some(Box::new(move |email, material, deadline| {
        assert_eq!(email, EMAIL);
        assert_eq!(material.serial(), "US123456789012");
        assert_eq!(material.restore_code(), RESTORE);
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero() && remaining <= Duration::from_secs(30));
        count.set(count.get() + 1);
        receiver.borrow_mut().take().ok_or("人工回覆已取用")
    }));
    (sender, requests)
}

fn open_form(ui: &mut GroupUi) {
    open_add_menu(ui);
    click(ui, "從 Email 恢復");
    assert!(matches!(ui.app.dialog, Some(Dialog::EmailRecovery(_))));
    draw(ui);
}

fn fill_recovery_material(ui: &mut GroupUi) {
    for (editor, value) in [
        (DialogEditor::RecoveryEmail, EMAIL),
        (DialogEditor::Serial, "us123456789012"),
        (DialogEditor::RestoreCode, "aBcD123456"),
    ] {
        ui.ctx
            .memory_mut(|memory| memory.request_focus(editor.id()));
        frame(ui, false, vec![egui::Event::Text(value.to_owned())]);
    }
}

fn fill_recovery_name(ui: &mut GroupUi) {
    ui.ctx
        .memory_mut(|memory| memory.request_focus(DialogEditor::Name.id()));
    frame(ui, false, vec![egui::Event::Text(NAME.into())]);
}

fn preview_manual(ui: &mut GroupUi) {
    open_add_menu(ui);
    click(ui, "從密鑰恢復");
    assert!(matches!(ui.app.dialog, Some(Dialog::Import(_))));
    assert_eq!(ui.points("匯入驗證器").len(), 1);
    for (editor, value) in [
        (DialogEditor::Name, "從密鑰新增".to_owned()),
        (DialogEditor::Secret, Secret::from_bytes(SEED).hex()),
    ] {
        ui.ctx
            .memory_mut(|memory| memory.request_focus(editor.id()));
        frame(ui, false, vec![egui::Event::Text(value)]);
    }
    click(ui, "預覽匯入");
}

fn submit(ui: &mut GroupUi) {
    open_form(ui);
    fill_recovery_material(ui);
    fill_recovery_name(ui);
    click(ui, "開始恢復");
    assert!(ui.recovery_in_progress());
}

fn send_seed(sender: &Sender<Reply>) {
    sender.send(Ok(Secret::from_bytes(SEED))).unwrap();
}

#[test]
fn manual_recovery_close_button_cancels_the_preview() {
    let original = VaultSnapshot::new_empty();
    let mut ui = ready(original.clone());
    preview_manual(&mut ui);
    assert!(!ui.points("確認").is_empty());
    click(&mut ui, "×");
    assert!(ui.app.dialog.is_none());
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.runtime.sync_requests, 0);
    assert_eq!(ui.current(), &original);
}

#[test]
fn email_recovery_saves_a_valid_secret_before_showing_success() {
    let replace = |ui: &mut GroupUi, editor: DialogEditor, value: &str| {
        if value.is_empty() || matches!(editor, DialogEditor::RecoveryEmail) {
            replace_editor(ui, editor, value);
        } else {
            replace_editor(ui, editor, &format!("\u{000b}{value}\u{001f}"));
        }
    };
    let confirmed_name = "預覽後修正的名稱";
    let confirmed_note = "預覽後修改的備註";
    let (original, target_group) = target_vault(1, "恢復目標", "常用A");
    let mut ui = ready(original.clone());
    ui.size = MINIMUM_SIZE;
    draw(&mut ui);
    let (sender, requests) = mock_reply(&mut ui);
    open_form(&mut ui);
    assert_eq!(
        ui.points("憑帳號 Email、序列號和還原碼，取回綁定於該帳號的驗證器。")
            .len(),
        1
    );
    for hint in ["example@mail.com", "US-1234-5678-9012", "A2C4E6G8J0"] {
        assert_eq!(ui.points(hint).len(), 1);
    }
    let required = [
        DialogEditor::RecoveryEmail,
        DialogEditor::Serial,
        DialogEditor::RestoreCode,
        DialogEditor::Name,
    ];
    assert!(required.iter().all(|&id| !ui.has_invalid_border(id)));
    click(&mut ui, "開始恢復");
    assert!(required.iter().all(|&id| ui.has_invalid_border(id)));
    assert_eq!(requests.get(), 0);
    fill_recovery_material(&mut ui);
    draw(&mut ui);
    assert_eq!(ui.points("us123456789012").len(), 1);
    assert_eq!(ui.points("aBcD123456").len(), 1);
    assert_eq!(ui.points("名稱 *").len(), 1);
    click(&mut ui, "開始恢復");
    assert_eq!(ui.points(SERIAL).len(), 1);
    assert_eq!(ui.points(RESTORE).len(), 1);
    assert!(ui.has_invalid_border(DialogEditor::Name));
    assert!(!ui.recovery_in_progress());
    assert_eq!(requests.get(), 0);

    fill_recovery_name(&mut ui);
    assert!(!ui.has_invalid_border(DialogEditor::Name));
    let reject = |ui: &mut GroupUi, editor, value: &str| {
        replace(ui, editor, value);
        assert!(!ui.has_invalid_border(editor));
        click(ui, "開始恢復");
        assert!(ui.has_invalid_border(editor));
        assert!(!ui.recovery_in_progress());
        assert_eq!(requests.get(), 0);
    };
    for email in [
        "fixture@example,com.tw",
        "fixture@example;com.tw",
        "fixture@example..com.tw",
    ] {
        reject(&mut ui, DialogEditor::RecoveryEmail, email);
        assert_eq!(ui.points(email).len(), 2);
    }
    let long_email = format!("{}@{}.example.com", "a".repeat(64), "b".repeat(63));
    replace(&mut ui, DialogEditor::RecoveryEmail, &long_email);
    draw(&mut ui);
    // Both fields scroll horizontally, so their text centers can be outside the clip.
    ui.text_bottom_relative_to_clip(&long_email);
    ui.text_bottom_relative_to_clip(&long_email[..128]);
    replace(&mut ui, DialogEditor::RecoveryEmail, EMAIL);
    assert!(!ui.has_invalid_border(DialogEditor::RecoveryEmail));
    let long_serial = format!("{SERIAL}3");
    reject(&mut ui, DialogEditor::Serial, &long_serial);
    assert_eq!(ui.points(&long_serial).len(), 1);
    replace(&mut ui, DialogEditor::Serial, SERIAL);
    assert!(!ui.has_invalid_border(DialogEditor::Serial));
    for code in ["", "ABCD12345", "abcd1234567", "aB-cD12.34"] {
        reject(&mut ui, DialogEditor::RestoreCode, code);
        if !code.is_empty() {
            assert_eq!(ui.points(code).len(), 1);
        }
    }
    replace(&mut ui, DialogEditor::RestoreCode, "abcd123456");
    assert!(!ui.has_invalid_border(DialogEditor::RestoreCode));
    for invalid in ["常用A", "含 空格"] {
        reject(&mut ui, DialogEditor::Alias, invalid);
    }
    replace(&mut ui, DialogEditor::Alias, "常用a");
    click(&mut ui, "開始恢復");
    assert_eq!(requests.get(), 1);
    assert!(ui.recovery_in_progress());
    let message = "已保存恢復的驗證器";
    assert!(ui.points(message).is_empty());
    assert!(ui.points("確認").is_empty());
    assert_eq!(ui.current(), &original);

    send_seed(&sender);
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    assert_eq!(ui.points("從 Email 恢復").len(), 1);
    assert_eq!(ui.points("Email *").len(), 1);
    let serial = ui.point("序號 *");
    let restore = ui.point("還原碼 *");
    assert!(serial.x < restore.x && (serial.y - restore.y).abs() < 2.0);
    assert_eq!(ui.points(SERIAL).len(), 1);
    assert_eq!(ui.points(RESTORE).len(), 1);
    assert!(ui.points("開始恢復").is_empty());
    let destination = ui.point("恢復至");
    let cancel = ui.point("取消");
    let confirm = ui.point("確認");
    assert!(destination.x < cancel.x && cancel.x < confirm.x && confirm.x - cancel.x < 64.0);
    assert!((destination.y - confirm.y).abs() < 2.0 && (cancel.y - confirm.y).abs() < 2.0);
    let secret = Secret::from_bytes(SEED);
    ui.assert_preview_code(&secret);
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.current(), &original);
    assert!(ui.points(message).is_empty());
    for editor in [
        DialogEditor::Name,
        DialogEditor::Description,
        DialogEditor::Alias,
    ] {
        assert!(ui.ctx.read_response(editor.id()).unwrap().enabled());
    }

    replace(&mut ui, DialogEditor::Alias, "常用A");
    click(&mut ui, "確認");
    assert!(ui.has_invalid_border(DialogEditor::Alias));
    assert!(!ui.app.runtime.app.has_pending());
    replace(&mut ui, DialogEditor::Alias, "修改後A");
    replace(&mut ui, DialogEditor::Name, "");
    click(&mut ui, "確認");
    assert!(ui.has_invalid_border(DialogEditor::Name));
    ui.assert_preview_code(&secret);
    assert!(!ui.app.runtime.app.has_pending());
    replace(&mut ui, DialogEditor::Name, confirmed_name);
    assert!(!ui.has_invalid_border(DialogEditor::Name));
    assert_eq!(ui.points(EMAIL).len(), 2);
    replace(&mut ui, DialogEditor::Description, confirmed_note);
    assert_eq!(ui.points(confirmed_note).len(), 1);
    click(&mut ui, "將 Email 存為備註");
    assert_eq!(ui.points(EMAIL).len(), 2);
    click(&mut ui, "將 Email 存為備註");
    assert_eq!(ui.points(EMAIL).len(), 1);
    replace(&mut ui, DialogEditor::Description, confirmed_note);
    ui.assert_preview_code(&secret);
    assert_eq!(requests.get(), 1);

    choose_destination(&mut ui, "恢復目標");
    ui.assert_preview_code(&secret);
    assert_eq!(ui.current(), &original);
    assert_eq!(requests.get(), 1);
    assert_eq!(ui.app.runtime.sync_requests, 0);
    click(&mut ui, "確認");
    until(&mut ui, |ui| {
        ui.app.dialog.is_none() && !ui.points(message).is_empty()
    });
    assert_eq!(ui.app.runtime.sync_requests, 1);
    let record = assert_added(&ui, &original, target_group, 101);
    assert_eq!(record.alias, "修改後A");
    assert_eq!(record.name, confirmed_name);
    assert_eq!(record.description, confirmed_note);
    assert_eq!(requests.get(), 1);
    assert_eq!(ui.points(message).len(), 1);
    assert_eq!(ui.app.notifications.visible(Instant::now()), [message]);
}

#[test]
fn a_pending_manual_clock_sample_is_saved_with_email_recovery_after_blocked_close() {
    let original = VaultSnapshot::new_empty();
    let mut ui = ready(original.clone());
    let (sender, requests) = mock_reply(&mut ui);
    let sync_sender = ui.start_manual_sync();
    submit(&mut ui);
    let sample = crate::test_support::sample(150);
    let expected = sample.record.clone();
    sync_sender.send(Ok(sample)).unwrap();
    draw(&mut ui);
    assert!(ui.app.runtime.sync_rx.is_none());
    assert_eq!(
        ui.app.runtime.pending_clock_record.as_ref(),
        Some(&expected)
    );
    assert_eq!(ui.current(), &original);

    send_seed(&sender);
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    let commands = frame(&mut ui, true, Vec::new()).viewport;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!ui.app.runtime.close_requested);
    assert!(!ui.app.runtime.app.has_pending());
    assert!(matches!(ui.app.dialog, Some(Dialog::EmailRecovery(_))));
    assert_eq!(ui.current(), &original);

    let mut output = click(&mut ui, "確認");
    output.extend(until(&mut ui, |ui| {
        ui.app.dialog.is_none() && !ui.app.runtime.app.saving
    }));
    let saved = ui.current();
    assert_eq!(saved.revision, original.revision + 1);
    assert_eq!(saved.authenticators.len(), 1);
    assert_eq!(saved.service_time_sync.battlenet.as_ref(), Some(&expected));
    assert_eq!(ui.app.model.entries.len(), 1);
    assert_eq!(ui.app.runtime.sync_requests, 1);
    assert!(ui.app.runtime.pending_clock_record.is_none());
    assert_eq!(requests.get(), 1);
    assert!(!output.viewport.contains(&egui::ViewportCommand::Close));
}

#[cfg(windows)]
#[test]
fn email_recovery_saves_reopens_and_rejects_duplicate_keys_without_another_write() {
    let disk = DiskVault::new();
    let mut ui = disk.open(draw);
    let original = ui.current().clone();

    let (sender, requests) = mock_reply(&mut ui);
    submit(&mut ui);
    assert_eq!(requests.get(), 1);
    assert_eq!(ui.current(), &original);
    let bytes = std::fs::read(&disk.path).unwrap();
    send_seed(&sender);
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    assert_eq!(std::fs::read(&disk.path).unwrap(), bytes);
    assert_eq!(ui.app.runtime.sync_requests, 0);
    assert_eq!(
        std::fs::read_dir(disk.path.parent().unwrap())
            .unwrap()
            .count(),
        1
    );
    click(&mut ui, "確認");
    until(&mut ui, |ui| ui.current().revision == original.revision + 1);
    let saved = ui.current().clone();
    assert_eq!(saved.revision, original.revision + 1);
    assert_eq!(saved.authenticators.len(), 1);
    let record = &saved.authenticators[0];
    assert_eq!(record.name, NAME);
    assert_eq!(record.description, EMAIL);
    assert_eq!(record.serial.as_deref(), Some("US123456789012"));
    assert_eq!(record.restore_code.as_deref(), Some(RESTORE));
    assert_eq!(ui.app.runtime.sync_requests, 1);

    let (sender, requests) = mock_reply(&mut ui);
    submit(&mut ui);
    send_seed(&sender);
    let hint = "此密鑰已存在於「預設」分組，無法重複新增。請改用「複製到分組」或「移動至分組」。";
    until(&mut ui, |ui| !ui.points(hint).is_empty());
    assert!(ui.points("確認").is_empty());
    assert_eq!(ui.current(), &saved);
    assert_eq!(requests.get(), 1);
    click(&mut ui, "取消");
    assert_eq!(ui.app.runtime.sync_requests, 1);
    drop(ui);

    let (_repo, reopened) = bnauth_adapters::storage::Repository::open(disk.path.clone()).unwrap();
    let reopened = reopened.unwrap();
    assert_eq!(reopened, saved);
    let secret = &reopened.authenticators[0].secret;
    assert_eq!(bnauth_core::totp(secret, 59_000).unwrap(), "94287082");
}

#[test]
fn email_recovery_lists_all_existing_groups_and_cancel_does_not_save() {
    let seed = Secret::from_bytes(SEED).hex();
    let mut original = crate::test_support::with_credentials(
        "其他分組的驗證器",
        "保留其他分組的紀錄",
        &seed,
        SERIAL,
        "OtherGroup",
    );
    let group = crate::test_support::add_group(&mut original, "既有分組");
    original
        .group_memberships
        .push(bnauth_core::GroupMembership {
            group_id: group,
            authenticator_id: original.authenticators[0].id,
            sort_order: 0,
        });
    original.validate().unwrap();
    let mut ui = ready(original.clone());
    ui.app.group = ui.app.model.groups[1].id;
    let (sender, requests) = mock_reply(&mut ui);
    submit(&mut ui);
    send_seed(&sender);
    let hint = "此密鑰已存在於「預設」／「既有分組」分組，無法重複新增。請改用「複製到分組」或「移動至分組」。";
    until(&mut ui, |ui| !ui.points(hint).is_empty());
    assert!(ui.points("確認").is_empty());
    assert!(!ui.app.runtime.app.saving);
    assert_eq!(ui.current(), &original);
    click(&mut ui, "取消");
    assert!(ui.app.dialog.is_none());
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.current(), &original);
    assert_eq!(requests.get(), 1);
}

#[test]
fn canceling_email_recovery_before_or_after_reply_allows_manual_recovery() {
    let original = list_vault(999);
    let target = original.groups[0].id;
    for received in [false, true] {
        let mut ui = ready(original.clone());
        let (sender, requests) = mock_reply(&mut ui);
        submit(&mut ui);
        if received {
            send_seed(&sender);
            until(&mut ui, |ui| !ui.points("確認").is_empty());
            click(&mut ui, "取消");
        } else {
            click(&mut ui, "×");
            assert!(sender.send(Ok(Secret::from_bytes(SEED))).is_err());
            draw(&mut ui);
        }
        assert!(ui.app.dialog.is_none());
        assert!(!ui.app.runtime.app.has_pending());
        assert_eq!(ui.current(), &original);
        assert_eq!(ui.app.runtime.sync_requests, 0);

        preview_manual(&mut ui);
        click(&mut ui, "確認");
        until(&mut ui, |ui| ui.current().revision == original.revision + 1);
        assert_added(&ui, &original, target, 100);
        assert_eq!(requests.get(), 1);
    }
}

#[test]
fn add_menu_blocks_all_three_methods_for_size_limited_and_read_only_vaults() {
    for read_only in [false, true] {
        let original = VaultSnapshot::new_empty();
        let mut ui = ready(original.clone());
        let (_sender, recoveries) = mock_reply(&mut ui);
        let (_senders, bindings) = super::create_bind_ui_tests::mock_replies(&mut ui, 1);
        ui.app.runtime.app.repository_state.read_only = read_only;
        ui.app.runtime.app.repository_state.growth_limited = !read_only;
        draw(&mut ui);
        click(&mut ui, "＋ 新增");
        assert!(ui.app.dialog.is_none());
        assert!(ui.points("從密鑰恢復").is_empty());
        assert!(ui.points("從 Email 恢復").is_empty());
        assert!(ui.points("建立並綁定").is_empty());
        assert_eq!((recoveries.get(), bindings.get()), (0, 0));
        assert!(!ui.app.runtime.app.has_pending());
        assert_eq!(ui.current(), &original);
    }
}

#[cfg(windows)]
#[test]
fn add_menu_and_email_submission_recheck_the_open_primary_and_reload_access() {
    let disk = DiskVault::new();
    let mut ui = disk.open(draw);
    let (sender, requests) = mock_reply(&mut ui);
    for action in ["＋ 新增", "開始恢復"] {
        if action == "開始恢復" {
            open_form(&mut ui);
            fill_recovery_material(&mut ui);
            fill_recovery_name(&mut ui);
        }
        disk.set_read_only(true);
        click(&mut ui, action);
        disk.assert_add_blocked(&ui);
        assert_eq!(requests.get(), 0);

        if action == "＋ 新增" {
            click(&mut ui, "重新讀取");
            until(&mut ui, |ui| {
                ui.app.runtime.app.phase == bnauth_app::Phase::Ready
            });
            disk.assert_add_blocked(&ui);
        }
        disk.set_read_only(false);
        click(&mut ui, "重新讀取");
        until(&mut ui, |ui| {
            ui.app.runtime.app.phase == bnauth_app::Phase::Ready
        });
        assert!(ui.app.runtime.app.repository_state.allows_growth());
        assert!(ui.points(READ_ONLY_UPDATE_NOTICE).is_empty());
        assert_eq!(requests.get(), 0);
    }
    submit(&mut ui);
    assert_eq!(requests.get(), 1);
    send_seed(&sender);
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    click(&mut ui, "確認");
    until(&mut ui, |ui| {
        ui.current().revision == disk.original.revision + 1
    });
    assert_eq!(ui.current().authenticators[0].name, NAME);
    assert_eq!(requests.get(), 1);
}

#[test]
fn email_recovery_requires_explicit_confirmation_for_a_different_seed() {
    let original = crate::test_support::with_credentials(
        "既有同序號驗證器",
        "保留原資料",
        &"11".repeat(20),
        SERIAL,
        RESTORE,
    );
    let mut ui = ready(original.clone());
    let (sender, requests) = mock_reply(&mut ui);
    submit(&mut ui);
    send_seed(&sender);
    draw(&mut ui);
    assert!(ui.recovery_in_progress());
    assert!(!ui.app.runtime.app.saving);
    assert_eq!(ui.current(), &original);
    assert!(!ui.points("確認").is_empty());
    click(&mut ui, "確認");
    until(&mut ui, |ui| ui.current().revision == original.revision + 1);
    let saved = ui.current();
    assert_eq!(requests.get(), 1);
    assert_eq!(saved.authenticators.len(), 2);
    assert_eq!(saved.authenticators[0], original.authenticators[0]);
    assert_ne!(saved.authenticators[0].id, saved.authenticators[1].id);
    assert_eq!(saved.authenticators[1].secret, Secret::from_bytes(SEED));
}

#[test]
fn email_recovery_blocks_close_while_waiting_and_closes_after_save_retry() {
    let original = VaultSnapshot::new_empty();
    let mut ui = ready(original.clone());
    let save = failing_save(&mut ui, AddFailure::Write);
    let (sender, requests) = mock_reply(&mut ui);
    submit(&mut ui);
    for _ in 0..2 {
        let commands = frame(&mut ui, true, Vec::new()).viewport;
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        assert!(!ui.app.runtime.close_requested);
        assert!(matches!(ui.app.dialog, Some(Dialog::EmailRecovery(_))));
    }
    save.assert_counts(0, 0);
    send_seed(&sender);
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    save.assert_counts(0, 0);
    assert_eq!(ui.current(), &original);
    click(&mut ui, "確認");
    save.fail_write(&mut ui);
    assert!(!ui.app.runtime.close_requested && ui.app.runtime.close_blocked());
    assert_eq!(requests.get(), 1);

    let retry = ui.point("重試");
    let discard = ui.point("放棄");
    assert!((retry.y - discard.y).abs() < 2.0);
    assert!(retry.x > ui.size.x / 2.0 && retry.x < discard.x && discard.x - retry.x < 64.0);
    click(&mut ui, "重試");
    assert!(ui.app.runtime.app.saving);
    assert_eq!(ui.current(), &original);
    let commands = frame(&mut ui, true, Vec::new()).viewport;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    assert!(ui.app.runtime.close_requested && ui.app.runtime.close_blocked());
    assert_eq!(ui.app.runtime.sync_requests, 0);
    let commands = save.complete(&mut ui).viewport;
    assert!(commands.contains(&egui::ViewportCommand::Close));
    assert_eq!(ui.app.runtime.sync_requests, 0);
    save.assert_counts(2, 0);
    assert_eq!(requests.get(), 1);
    assert_eq!(ui.current().authenticators.len(), 1);
}

#[test]
fn email_recovery_reply_failure_keeps_form_open_until_explicit_dialog_close() {
    let message = "E12：HTTP 錯誤，服務回傳 HTTP 404。";
    let original = VaultSnapshot::new_empty();
    let mut ui = ready(original.clone());
    let (first, first_requests) = mock_reply(&mut ui);
    submit(&mut ui);
    drop(first);
    draw(&mut ui);
    let disconnected = bnauth_core::ErrorCode::retry_connection().to_string();
    assert_eq!(ui.points(&disconnected).len(), 1);
    assert_eq!(first_requests.get(), 1);
    let (sender, requests) = mock_reply(&mut ui);
    click(&mut ui, "開始恢復");
    assert!(ui.recovery_in_progress());
    assert!(ui.points(&disconnected).is_empty());
    let commands = frame(&mut ui, true, Vec::new()).viewport;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!ui.app.runtime.close_requested);

    sender.send(Err(message.into())).unwrap();
    draw(&mut ui);
    assert_eq!(ui.points(message).len(), 1);
    assert_eq!(ui.points(EMAIL).len(), 2);
    assert_eq!(ui.points(NAME).len(), 1);
    assert_eq!(ui.points("開始恢復").len(), 1);
    assert!(!ui.app.runtime.app.has_pending());

    let commands = frame(&mut ui, true, Vec::new()).viewport;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!ui.app.runtime.close_requested);
    let commands = click(&mut ui, "×").viewport;
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    assert!(ui.app.dialog.is_none());
    assert!(!ui.app.runtime.close_requested);
    let commands = frame(&mut ui, true, Vec::new()).viewport;
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(ui.app.runtime.close_requested);
    assert!(!ui.app.runtime.close_blocked());
    assert_eq!(requests.get(), 1);
    assert_eq!(ui.current(), &original);
}

#[test]
fn recovery_save_retry_cleans_residue_before_writing_and_discard_drops_the_result() {
    use ErrorCode::{DeleteFailed, FileInUse};
    for (email, discard, cleanup_error) in [
        (true, false, FileInUse),
        (false, false, FileInUse),
        (true, true, FileInUse),
        (true, false, DeleteFailed),
        (false, false, DeleteFailed),
        (true, true, DeleteFailed),
        (false, true, DeleteFailed),
    ] {
        let original = VaultSnapshot::new_empty();
        let mut ui = ready(original.clone());
        let save = failing_save(&mut ui, AddFailure::Residue(cleanup_error));
        let sync_sender = (!discard).then(|| ui.start_manual_sync());
        let (sender, requests) = mock_reply(&mut ui);
        if email {
            submit(&mut ui);
            send_seed(&sender);
        } else {
            preview_manual(&mut ui);
        }
        until(&mut ui, |ui| !ui.points("確認").is_empty());
        save.assert_counts(0, 0);
        assert!(!ui.app.runtime.app.has_pending());
        click(&mut ui, "確認");
        save.fail_write(&mut ui);
        let pending_record = |ui: &GroupUi| {
            ui.app
                .runtime
                .app
                .pending_snapshot()
                .unwrap()
                .authenticators
                .last()
                .unwrap()
                .clone()
        };
        let confirmed = pending_record(&ui);
        let commands = frame(&mut ui, true, Vec::new()).viewport;
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(ui.app.runtime.close_requested);

        assert_eq!(ui.points("重試").len(), 1);
        assert_eq!(ui.points("放棄").len(), 1);
        save.assert_counts(1, 0);
        let failed_cleanups = save.fail_cleanups(
            &mut ui,
            |_| {},
            |ui| {
                assert_eq!(pending_record(ui), confirmed);
                assert_eq!(requests.get(), usize::from(email));
            },
        );

        if discard {
            let commands = click(&mut ui, "放棄").viewport;
            assert!(commands.contains(&egui::ViewportCommand::Close));
            assert!(!ui.app.runtime.app.has_pending());
            assert!(ui.app.dialog.is_none());
            assert!(!ui.app.runtime.app.repository_state.needs_attention());
            assert!(ui.app.runtime.app.error.is_none());
            assert_eq!(ui.current(), &original);
            save.assert_counts(1, failed_cleanups);
        } else {
            let sample = crate::test_support::sample(150);
            let saved_clock = sample.record.clone();
            sync_sender.unwrap().send(Ok(sample)).unwrap();
            draw(&mut ui);
            assert_eq!(
                ui.app.runtime.pending_clock_record.as_ref(),
                Some(&saved_clock)
            );
            let output = save.retry(&mut ui, |_| {});
            assert!(output.viewport.contains(&egui::ViewportCommand::Close));
            assert_eq!(ui.current().authenticators.len(), 1);
            let record = &ui.current().authenticators[0];
            assert_eq!(record.secret, Secret::from_bytes(SEED));
            assert_eq!(ui.current().service_time_sync.battlenet, Some(saved_clock));
            save.assert_counts(2, failed_cleanups + 1);
        }
        assert_eq!(ui.app.runtime.sync_requests, usize::from(!discard));
        assert_eq!(requests.get(), usize::from(email));
    }
}

#[test]
fn email_recovery_save_without_acknowledgement_abandons_only_memory_and_keeps_both_files() {
    use bnauth_adapters::native;
    use std::{fs, path::PathBuf};

    const ERROR_SUMMARY: &str = "保存期間原資料檔被外部修改，或無法確認原資料備份是否完整；已保留所有檔案，沒有刪除原資料備份。";

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("BNAuth.bnauth"));
            let _ = fs::remove_file(self.0.join("BNAuth.rollback"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    struct SaveWithoutAcknowledgement {
        folder: PathBuf,
        blocked: bool,
    }
    impl bnauth_app::Repository for SaveWithoutAcknowledgement {
        fn state(&self) -> bnauth_app::RepositoryState {
            bnauth_app::RepositoryState {
                blocked: self.blocked,
                ..Default::default()
            }
        }

        fn commit(
            &mut self,
            candidate: &VaultSnapshot,
        ) -> Result<bnauth_app::CommitOutcome, String> {
            assert!(!self.blocked);
            let main = self.folder.join("BNAuth.bnauth");
            fs::copy(&main, self.folder.join("BNAuth.rollback")).unwrap();
            let mut installed = candidate.clone();
            installed.revision += 1;
            fs::write(&main, &*native::encode(&installed).unwrap()).unwrap();
            self.blocked = true;
            Err(bnauth_core::ErrorCode::WriteFailed
                .with_detail(ERROR_SUMMARY)
                .to_string())
        }

        fn retry_cleanup(&mut self) -> Result<(), String> {
            panic!("blocked save must not initiate cleanup")
        }
    }

    let original = VaultSnapshot::new_empty();
    let original_bytes = native::encode(&original).unwrap();
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "BNAuth-unconfirmed-recovery-{}",
        uuid::Uuid::new_v4()
    )));
    fs::create_dir(&fixture.0).unwrap();
    let main = fixture.0.join("BNAuth.bnauth");
    let rollback = fixture.0.join("BNAuth.rollback");
    fs::write(&main, &*original_bytes).unwrap();
    let folder = fixture.0.clone();
    let worker_vault = original.clone();
    let mut ui = ready(original.clone());
    ui.app.runtime.app = bnauth_app::Application::start(Box::new(move || {
        Ok((
            Box::new(SaveWithoutAcknowledgement {
                folder: folder.clone(),
                blocked: false,
            }),
            Some(worker_vault.clone()),
        ))
    }));
    until(&mut ui, |ui| {
        ui.app.runtime.app.phase == bnauth_app::Phase::Ready
    });
    let (sender, requests) = mock_reply(&mut ui);
    submit(&mut ui);
    send_seed(&sender);
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    assert_eq!(fs::read(&main).unwrap(), *original_bytes);
    assert!(!rollback.exists());
    assert!(!ui.app.runtime.app.has_pending());
    click(&mut ui, "確認");
    until(&mut ui, |ui| ui.app.runtime.app.repository_state.blocked);
    let installed_bytes = fs::read(&main).unwrap();
    let installed = native::decode(&installed_bytes).unwrap();
    assert_eq!(installed.revision, original.revision + 1);
    assert_eq!(installed.authenticators[0].secret, Secret::from_bytes(SEED));
    assert_eq!(ui.current(), &original);
    assert_eq!(fs::read(&rollback).unwrap(), *original_bytes);

    ui.size = MINIMUM_SIZE;
    let commands = frame(&mut ui, true, Vec::new()).viewport;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(ui.app.runtime.app.has_pending());
    assert!(!ui.points(bnauth_core::WRITE_FAILED_NOTICE).is_empty());
    assert!(ui.points(ERROR_SUMMARY).is_empty());
    click(&mut ui, "重試");
    assert!(ui.app.runtime.app.has_pending());
    assert!(!ui.app.runtime.app.saving);
    let model_token = ui.app.model.change_token();
    let commands = click(&mut ui, "放棄").viewport;
    assert!(commands.contains(&egui::ViewportCommand::Close));
    assert!(!ui.app.runtime.app.has_pending());
    assert!(ui.app.dialog.is_none());
    assert!(ui.app.runtime.app.repository_state.blocked);
    assert_eq!(ui.app.model.change_token(), model_token);
    assert_eq!(requests.get(), 1);
    drop(ui);

    assert_eq!(fs::read(&main).unwrap(), installed_bytes);
    assert_eq!(fs::read(&rollback).unwrap(), *original_bytes);
}
