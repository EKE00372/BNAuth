use super::add_ui_test_support::*;
use super::*;
use crate::app::create_bind::{LOGIN_URL, Reply};
use bnauth_adapters::create_bind::{CreateBindFailure, CreatedAuthenticator};
use bnauth_core::{Authenticator, ErrorCode, RecoveryMaterial, Secret, VaultSnapshot};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc::{self, Sender},
};

const CALLBACK: &str = "https://localhost/?ST=US-offline-fixture-session-token-1234567890";
const NAME: &str = "  新建驗證器  ";
const NOTE: &str = "  自訂備註  ";
const ALIAS: &str = "綁定-A";
const SUCCESS_NOTICE: &str = "戰網帳號已成功綁定驗證器。按下確認將驗證器資料存入 BNAuth。";
const DISCARD_NOTICE: &str = "放棄操作會丟失驗證器資料，但戰網帳號的驗證器不會解綁。";
const SAVED_NOTICE: &str = "已保存建立並綁定的驗證器";
const SESSION_TOKEN_NOTICE: &str = "請重新取得 Session Token 然後再試一次。";
const BINDING_UNCONFIRMED_NOTICE: &str = "無法確認是否綁定成功。";
const ACCOUNT_SETUP_DETAIL: &str = "Battle.net 要求完成帳號設定。請先綁定手機號碼並完成簡訊驗證。";

fn text_rect(ui: &GroupUi, label: &str) -> Rect {
    fn find(shape: &egui::Shape, clip: Rect, label: &str) -> Option<Rect> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                clip.contains(rect.center()).then_some(rect)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, clip, label)),
            _ => None,
        }
    }
    ui.shapes
        .iter()
        .find_map(|shape| find(&shape.shape, shape.clip_rect, label))
        .unwrap_or_else(|| panic!("No visible text bounds: {label}"))
}

fn fixture() -> CreatedAuthenticator {
    CreatedAuthenticator {
        material: RecoveryMaterial::new(SERIAL, RESTORE).unwrap(),
        secret: Secret::from_bytes(SEED),
    }
}

pub(super) fn mock_replies(
    ui: &mut GroupUi,
    count: usize,
) -> (Vec<Sender<Reply>>, Rc<Cell<usize>>) {
    let (senders, receivers): (Vec<_>, Vec<_>) = (0..count).map(|_| mpsc::channel()).unzip();
    let receivers = RefCell::new(receivers.into_iter());
    let requests = Rc::new(Cell::new(0));
    let dispatched = requests.clone();
    ui.app.runtime.bind_dispatch = Some(Box::new(move |_, deadline| {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero());
        dispatched.set(dispatched.get() + 1);
        receivers.borrow_mut().next().ok_or("人工回覆已取用")
    }));
    (senders, requests)
}

fn open_form(ui: &mut GroupUi) {
    open_add_menu(ui);
    click(ui, "建立並綁定");
    assert!(matches!(ui.app.dialog, Some(Dialog::CreateBind(_))));
    draw(ui);
}

fn try_replace_locked(ui: &mut GroupUi, editor: DialogEditor, value: &str) {
    let field = ui.ctx.read_response(editor.id()).unwrap();
    assert!(!field.enabled());
    click_at(ui, field.rect.center());
    assert!(!ui.ctx.memory(|memory| memory.has_focus(editor.id())));
    let mut events = clear_events();
    events.push(egui::Event::Text("鍵盤輸入".to_owned()));
    events.push(egui::Event::Paste(value.to_owned()));
    frame(ui, false, events);
    draw(ui);
}

fn submit(ui: &mut GroupUi) {
    open_form(ui);
    fill_metadata(ui);
    replace(ui, DialogEditor::CreateBindUrl, CALLBACK);
    click(ui, "建立並綁定");
    assert!(ui.bind_in_progress());
}

fn fill_metadata(ui: &mut GroupUi) {
    replace(ui, DialogEditor::Name, NAME);
    replace(ui, DialogEditor::Description, NOTE);
    replace(ui, DialogEditor::Alias, ALIAS);
}

fn assert_metadata_enabled(ui: &GroupUi, enabled: bool) {
    for editor in [
        DialogEditor::Name,
        DialogEditor::Description,
        DialogEditor::Alias,
    ] {
        assert_eq!(
            ui.ctx.read_response(editor.id()).unwrap().enabled(),
            enabled
        );
    }
}

#[test]
fn create_and_bind_preserves_the_requested_initial_steps_and_retries_a_failed_request() {
    let original = VaultSnapshot::new_empty();
    let mut ui = ready(original.clone());
    ui.size = MINIMUM_SIZE;
    draw(&mut ui);
    let session_token_statuses = [400, 401, 429];
    let (senders, requests) = mock_replies(&mut ui, session_token_statuses.len() * 2 + 4);
    open_form(&mut ui);
    for label in [
        "建立前請先在 Battle.net 綁定手機號碼並完成簡訊驗證。",
        "取得 Session Token",
        LOGIN_URL,
        "複製網址到瀏覽器打開：",
        "登入後，將404頁面的網址複製貼上：",
    ] {
        assert_eq!(
            ui.points(label).len(),
            1,
            "missing initial instruction: {label}"
        );
    }
    assert_eq!(ui.points("名稱 *").len(), 1);
    assert_eq!(ui.points("備註").len(), 1);
    assert_eq!(ui.points("別名").len(), 1);
    assert_metadata_enabled(&ui, true);
    let phone = ui.point("建立前請先在 Battle.net 綁定手機號碼並完成簡訊驗證。");
    assert!(text_is_red(
        &ui,
        "建立前請先在 Battle.net 綁定手機號碼並完成簡訊驗證。"
    ));
    let name = ui.point("名稱 *");
    let note = ui.point("備註");
    let section = ui.point("取得 Session Token");
    let copy_prompt = ui.point("複製網址到瀏覽器打開：");
    assert!(phone.y < name.y && name.y < note.y && note.y < section.y && section.y < copy_prompt.y);
    let copy_prompt_rect = text_rect(&ui, "複製網址到瀏覽器打開：");
    let url_rect = text_rect(&ui, LOGIN_URL);
    let paste_prompt_rect = text_rect(&ui, "登入後，將404頁面的網址複製貼上：");
    assert!((url_rect.top() - copy_prompt_rect.bottom()).abs() <= 1.0);
    assert!(
        (paste_prompt_rect.top() - url_rect.bottom()).abs() <= 1.0,
        "the URL and paste instructions must remain adjacent in the text stack"
    );
    let bounds = ui.dialog_content_rect();
    let input = ui
        .ctx
        .read_response(DialogEditor::CreateBindUrl.id())
        .unwrap()
        .rect;
    assert!(
        bounds.contains_rect(input),
        "URL field must fit the minimum window"
    );
    assert!(
        ui.points("建立並綁定")
            .iter()
            .all(|point| bounds.contains(*point)),
        "title and submit button must remain visible in the minimum window"
    );
    assert_eq!(click(&mut ui, "複製").copied, vec![LOGIN_URL.to_owned()]);

    click(&mut ui, "建立並綁定");
    assert!(ui.has_invalid_border(DialogEditor::Name));
    assert!(ui.has_invalid_border(DialogEditor::CreateBindUrl));
    assert_eq!(requests.get(), 0);
    fill_metadata(&mut ui);
    replace(
        &mut ui,
        DialogEditor::CreateBindUrl,
        "https://example.test/?ST=unrelated",
    );
    click(&mut ui, "建立並綁定");
    assert!(ui.has_invalid_border(DialogEditor::CreateBindUrl));
    assert_eq!(requests.get(), 0);
    assert_eq!(ui.current(), &original);

    replace(&mut ui, DialogEditor::CreateBindUrl, CALLBACK);
    click(&mut ui, "建立並綁定");
    assert_metadata_enabled(&ui, false);
    assert!(
        !ui.ctx
            .memory(|memory| memory.has_focus(DialogEditor::CreateBindUrl.id()))
    );
    try_replace_locked(&mut ui, DialogEditor::Name, "等待時不能改名");
    try_replace_locked(&mut ui, DialogEditor::Alias, "等待時不能更換別名");
    assert_eq!(ui.points(ALIAS).len(), 1);
    try_replace_locked(&mut ui, DialogEditor::Description, "等待時不能改備註");
    assert_eq!(ui.points(NAME).len(), 1);
    assert_eq!(ui.points(NOTE).len(), 1);
    let error = bnauth_core::ErrorCode::retry_connection().to_string();
    senders[0]
        .send(Err(CreateBindFailure::NotSent(error.clone())))
        .unwrap();
    until(&mut ui, |ui| !ui.bind_in_progress());
    assert_eq!(ui.points(&error).len(), 1);
    assert!(text_is_red(&ui, &error));
    assert_eq!(ui.points(SESSION_TOKEN_NOTICE).len(), 1);
    assert!(text_is_red(&ui, SESSION_TOKEN_NOTICE));
    assert!(ui.point(SESSION_TOKEN_NOTICE).y > ui.point(&error).y);
    assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
    assert_metadata_enabled(&ui, true);
    replace(&mut ui, DialogEditor::Name, "尚未送出後可修改");
    replace(&mut ui, DialogEditor::Description, "可重新填寫備註");
    assert_eq!(ui.points("尚未送出後可修改").len(), 1);
    assert_eq!(ui.points("可重新填寫備註").len(), 1);
    fill_metadata(&mut ui);
    assert!(
        ui.ctx
            .read_response(DialogEditor::CreateBindUrl.id())
            .unwrap()
            .enabled()
    );
    for status in session_token_statuses {
        let previous_requests = requests.get();
        // Before the binding POST is sent, the same form can retry directly.
        replace(&mut ui, DialogEditor::CreateBindUrl, CALLBACK);
        click(&mut ui, "建立並綁定");
        assert_eq!(requests.get(), previous_requests + 1);
        let expired_token = bnauth_core::ErrorCode::http(status).to_string();
        senders[previous_requests]
            .send(Err(CreateBindFailure::NotSent(expired_token.clone())))
            .unwrap();
        until(&mut ui, |ui| !ui.bind_in_progress());
        assert_eq!(ui.points(&expired_token).len(), 1);
        assert!(text_is_red(&ui, &expired_token));
        assert_eq!(ui.points(SESSION_TOKEN_NOTICE).len(), 1);
        assert!(text_is_red(&ui, SESSION_TOKEN_NOTICE));
        assert!(ui.point(SESSION_TOKEN_NOTICE).y > ui.point(&expired_token).y);
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert_metadata_enabled(&ui, true);
        replace(
            &mut ui,
            DialogEditor::CreateBindUrl,
            &format!("https://localhost/?ST=US-new-login-after-oauth-{status}-1234567890"),
        );
        click(&mut ui, "建立並綁定");
        assert_eq!(requests.get(), previous_requests + 2);
        senders[previous_requests + 1]
            .send(Err(CreateBindFailure::Uncertain(expired_token.clone())))
            .unwrap();
        until(&mut ui, |ui| !ui.bind_in_progress());
        assert_eq!(ui.points(&expired_token).len(), 1);
        assert!(text_is_red(&ui, &expired_token));
        assert_eq!(ui.points(SESSION_TOKEN_NOTICE).len(), 1);
        assert!(text_is_red(&ui, SESSION_TOKEN_NOTICE));
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert!(ui.point(SESSION_TOKEN_NOTICE).y > ui.point(&expired_token).y);
        assert_eq!(ui.points("建立並綁定").len(), 1, "only the title remains");
        assert_metadata_enabled(&ui, false);
        try_replace_locked(&mut ui, DialogEditor::Name, "先核對帳號狀態");
        try_replace_locked(&mut ui, DialogEditor::Description, "不確定時不能改備註");
        assert_eq!(ui.points(NAME).len(), 1);
        assert_eq!(ui.points(NOTE).len(), 1);
        assert_eq!(ui.points("建立並綁定").len(), 1);
        assert_eq!(requests.get(), previous_requests + 2);
        click(&mut ui, "重新開始");
        assert_eq!(
            requests.get(),
            previous_requests + 2,
            "resetting the form must not send a request"
        );
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert_metadata_enabled(&ui, true);
        assert_eq!(ui.points(ALIAS).len(), 1);
        assert_eq!(ui.points(NAME).len(), 1);
        assert_eq!(ui.points(NOTE).len(), 1);
        replace(&mut ui, DialogEditor::Name, "重新開始後可修改");
        replace(&mut ui, DialogEditor::Description, "重新開始後的新備註");
        assert_eq!(ui.points("重新開始後可修改").len(), 1);
        assert_eq!(ui.points("重新開始後的新備註").len(), 1);
        fill_metadata(&mut ui);
        click(&mut ui, "建立並綁定");
        assert!(ui.has_invalid_border(DialogEditor::CreateBindUrl));
        assert_eq!(
            requests.get(),
            previous_requests + 2,
            "the previous login URL must be cleared"
        );
    }
    let previous_requests = requests.get();
    replace(
        &mut ui,
        DialogEditor::CreateBindUrl,
        "https://localhost/?ST=US-new-login-after-account-check-1234567890",
    );
    click(&mut ui, "建立並綁定");
    assert_eq!(requests.get(), previous_requests + 1);
    let setup_error = bnauth_core::ErrorCode::ConnectionFailed
        .with_detail(ACCOUNT_SETUP_DETAIL)
        .to_string();
    for restart in [true, false] {
        let sent_requests = requests.get();
        senders[sent_requests - 1]
            .send(Err(CreateBindFailure::AccountSetupRequired(
                setup_error.clone(),
            )))
            .unwrap();
        until(&mut ui, |ui| !ui.bind_in_progress());
        assert_eq!(ui.points(&setup_error).len(), 1);
        assert!(text_is_red(&ui, &setup_error));
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert!(ui.points(LOGIN_URL).is_empty());
        assert!(ui.points("取得 Session Token").is_empty());
        assert_eq!(ui.points("建立並綁定").len(), 1);
        assert_metadata_enabled(&ui, false);
        try_replace_locked(&mut ui, DialogEditor::Name, "手機驗證前不能改名");
        try_replace_locked(&mut ui, DialogEditor::Description, "手機驗證前不能改備註");
        assert_eq!(ui.points(NAME).len(), 1);
        assert_eq!(ui.points(NOTE).len(), 1);
        assert!(!ui.app.runtime.app.has_pending());
        assert_eq!(ui.current(), &original);
        if restart {
            click(&mut ui, "重新開始");
            assert_eq!(requests.get(), sent_requests);
            assert_metadata_enabled(&ui, true);
            assert_eq!(ui.points("取得 Session Token").len(), 1);
            assert!(ui.points(&setup_error).is_empty());
            let url = ui
                .ctx
                .read_response(DialogEditor::CreateBindUrl.id())
                .unwrap();
            click_at(&mut ui, url.rect.center());
            frame(
                &mut ui,
                false,
                vec![logical_key(egui::Key::Z, egui::Modifiers::COMMAND)],
            );
            click(&mut ui, "建立並綁定");
            assert!(ui.has_invalid_border(DialogEditor::CreateBindUrl));
            assert_eq!(
                requests.get(),
                sent_requests,
                "setup failure must clear the old URL and Undo"
            );
            replace(
                &mut ui,
                DialogEditor::CreateBindUrl,
                "https://localhost/?ST=US-new-login-after-phone-check-1234567890",
            );
            click(&mut ui, "建立並綁定");
            assert_eq!(requests.get(), sent_requests + 1);
        } else {
            click(&mut ui, "×");
            assert!(ui.app.dialog.is_none());
            assert!(!ui.app.runtime.close_blocked());
            assert_eq!(requests.get(), sent_requests);
            submit(&mut ui);
            assert_eq!(requests.get(), sent_requests + 1);
        }
    }
    assert_eq!(requests.get(), senders.len());
    senders[requests.get() - 1].send(Ok(fixture())).unwrap();
    until(&mut ui, |ui| !ui.points(SUCCESS_NOTICE).is_empty());
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.current(), &original);
}

#[test]
fn a_created_authenticator_is_saved_only_after_naming_and_confirmation() {
    let (original, target_group) = target_vault(2, "建立目標", "綁定-a");
    let mut ui = ready(original.clone());
    let (senders, requests) = mock_replies(&mut ui, 1);
    open_form(&mut ui);
    replace(&mut ui, DialogEditor::CreateBindUrl, CALLBACK);
    click(&mut ui, "建立並綁定");
    assert!(ui.has_invalid_border(DialogEditor::Name));
    assert!(!ui.has_invalid_border(DialogEditor::CreateBindUrl));
    assert_eq!(requests.get(), 0);
    fill_metadata(&mut ui);
    for invalid in ["綁定-a", "全形Ａ", "有 空格"] {
        replace(&mut ui, DialogEditor::Alias, invalid);
        click(&mut ui, "建立並綁定");
        assert!(ui.has_invalid_border(DialogEditor::Alias));
        assert_eq!(requests.get(), 0);
    }
    replace(&mut ui, DialogEditor::Alias, ALIAS);
    click(&mut ui, "建立並綁定");
    assert_eq!(requests.get(), 1);
    senders[0].send(Ok(fixture())).unwrap();
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    assert_eq!(ui.current(), &original);
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.points(SUCCESS_NOTICE).len(), 1);
    assert!(ui.points(SAVED_NOTICE).is_empty());
    assert!(ui.points("取消").is_empty());
    assert!(ui.points("複製驗證器資料").is_empty());
    assert!(ui.points(LOGIN_URL).is_empty());
    assert_eq!(ui.points(SERIAL).len(), 1);
    assert_eq!(ui.points(RESTORE).len(), 1);
    assert_metadata_enabled(&ui, false);
    let secret = Secret::from_bytes(SEED);
    ui.assert_preview_code(&secret);
    try_replace_locked(&mut ui, DialogEditor::Name, "");
    try_replace_locked(&mut ui, DialogEditor::Alias, "不能改別名");
    try_replace_locked(&mut ui, DialogEditor::Description, "結果後不能改備註");
    assert_eq!(ui.points(NAME).len(), 1);
    assert_eq!(ui.points(NOTE).len(), 1);
    assert!(!ui.has_invalid_border(DialogEditor::Name));
    assert!(ui.bind_in_progress());
    assert_eq!(ui.points(SUCCESS_NOTICE).len(), 1);
    assert_eq!(ui.current(), &original);

    choose_destination(&mut ui, "建立目標");
    ui.assert_preview_code(&secret);
    assert_eq!(ui.app.runtime.sync_requests, 0);
    click(&mut ui, "確認");
    until(&mut ui, |ui| {
        !ui.app.runtime.app.saving && ui.current().revision > original.revision
    });
    assert_bound_metadata(assert_added(&ui, &original, target_group, 101));
    assert_eq!(ui.app.notifications.visible(Instant::now()), [SAVED_NOTICE]);
    assert_eq!(ui.app.runtime.sync_requests, 1);
    assert_eq!(requests.get(), 1);
    assert!(ui.app.dialog.is_none());
}

#[test]
fn binding_waits_for_its_reply_and_requires_explicit_abandon_after_success() {
    let original = VaultSnapshot::new_empty();
    let mut ui = ready(original.clone());
    let (senders, requests) = mock_replies(&mut ui, 1);
    submit(&mut ui);
    click(&mut ui, "×");
    assert!(ui.bind_in_progress());
    let output = frame(&mut ui, true, Vec::new());
    assert!(
        output
            .viewport
            .contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(!ui.app.runtime.close_requested);

    senders[0].send(Ok(fixture())).unwrap();
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    assert!(ui.points("取消").is_empty());
    click(&mut ui, "×");
    assert!(ui.bind_in_progress());
    assert_eq!(ui.points("返回").len(), 1);
    assert_eq!(ui.points("放棄").len(), 1);
    let copied = click(&mut ui, "複製驗證器資料").copied;
    assert_eq!(
        copied,
        vec![format!(
            "密鑰：{}\n序號：{SERIAL}\n還原碼：{RESTORE}",
            Secret::from_bytes(SEED).hex(),
        )]
    );
    click(&mut ui, "返回");
    assert!(!ui.points("確認").is_empty());
    click(&mut ui, "×");
    assert!(ui.bind_in_progress());
    click(&mut ui, "放棄");
    assert!(ui.app.dialog.is_none());
    assert!(!ui.app.runtime.close_blocked());
    assert_eq!(ui.current(), &original);
    assert_eq!(ui.app.runtime.sync_requests, 0);
    assert_eq!(requests.get(), 1);

    let error = bnauth_core::ErrorCode::ConnectionFailed
        .notice()
        .to_string();
    for disconnected in [false, true] {
        let (failed_senders, failed_requests) = mock_replies(&mut ui, 1);
        submit(&mut ui);
        if !disconnected {
            failed_senders[0]
                .send(Err(CreateBindFailure::Uncertain(error.clone())))
                .unwrap();
        }
        drop(failed_senders);
        until(&mut ui, |ui| !ui.bind_in_progress());
        assert_eq!(ui.points(&error).len(), 1);
        assert!(text_is_red(&ui, &error));
        assert_eq!(ui.points(BINDING_UNCONFIRMED_NOTICE).len(), 1);
        assert!(text_is_red(&ui, BINDING_UNCONFIRMED_NOTICE));
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.point(BINDING_UNCONFIRMED_NOTICE).y > ui.point(&error).y);
        assert_eq!(ui.points("建立並綁定").len(), 1);
        assert_eq!(failed_requests.get(), 1);
        click(&mut ui, "×");
        assert!(ui.app.dialog.is_none());
        assert!(!ui.app.runtime.app.has_pending());
        assert!(!ui.app.runtime.close_blocked());
        assert_eq!(failed_requests.get(), 1);
        assert_eq!(ui.current(), &original);
    }
}

#[cfg(windows)]
#[test]
fn binding_rechecks_the_open_primary_after_filling_the_form() {
    let disk = DiskVault::new();
    let mut ui = disk.open(draw);
    let (senders, requests) = mock_replies(&mut ui, 1);
    open_form(&mut ui);
    fill_metadata(&mut ui);
    replace(&mut ui, DialogEditor::CreateBindUrl, CALLBACK);
    disk.set_read_only(true);
    click(&mut ui, "建立並綁定");
    disk.assert_add_blocked(&ui);
    assert_eq!(requests.get(), 0);

    disk.set_read_only(false);
    click(&mut ui, "重新讀取");
    until(&mut ui, |ui| {
        ui.app.runtime.app.phase == bnauth_app::Phase::Ready
    });
    assert!(ui.app.runtime.app.repository_state.allows_growth());
    assert!(ui.points(READ_ONLY_UPDATE_NOTICE).is_empty());
    assert_eq!(requests.get(), 0);
    submit(&mut ui);
    assert_eq!(requests.get(), 1);
    senders[0].send(Ok(fixture())).unwrap();
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    click(&mut ui, "確認");
    until(&mut ui, |ui| {
        ui.current().revision == disk.original.revision + 1
    });
    assert_eq!(ui.current().authenticators[0].alias, ALIAS);
    assert_eq!(requests.get(), 1);
}

fn assert_bound_metadata(record: &Authenticator) {
    assert_eq!(record.alias, ALIAS);
    assert_eq!(record.serial.as_deref(), Some("US123456789012"));
    assert_eq!(record.restore_code.as_deref(), Some(RESTORE));
    assert_eq!(record.name, NAME);
    assert_eq!(record.description, NOTE);
}

#[test]
fn local_save_retries_the_bound_secret_and_discard_drops_it_without_another_request() {
    let secret = Secret::from_bytes(SEED).hex().to_string();
    let all_credentials = format!("序列號：{SERIAL}\n還原碼：{RESTORE}\n密鑰：{secret}");
    let credential_rows = [
        format!("序列號：{SERIAL}"),
        format!("還原碼：{RESTORE}"),
        format!("密鑰：{secret}"),
    ];
    let assert_saving = |ui: &GroupUi| {
        assert_eq!(ui.points("正在保存").len(), 1);
        assert!(ui.points(SAVED_NOTICE).is_empty());
        for label in [
            "手動保存驗證器資料",
            "複製",
            credential_rows[0].as_str(),
            credential_rows[1].as_str(),
            credential_rows[2].as_str(),
        ] {
            assert!(
                ui.points(label).is_empty(),
                "credentials shown while saving: {label}"
            );
        }
    };
    let copy_credentials = |ui: &mut GroupUi| {
        let bounds = Rect::from_min_size(Pos2::ZERO, ui.size);
        for label in [
            "手動保存驗證器資料",
            credential_rows[0].as_str(),
            credential_rows[1].as_str(),
            credential_rows[2].as_str(),
            "複製",
            "重試",
            "放棄",
        ] {
            assert_eq!(
                ui.points(label).len(),
                1,
                "missing pending credential: {label}"
            );
            assert!(
                bounds.contains_rect(text_rect(ui, label)),
                "pending credential controls must fit the minimum window: {label}"
            );
        }
        let heading = text_rect(ui, "手動保存驗證器資料");
        let copy = text_rect(ui, "複製");
        assert!(heading.top() < copy.bottom() && copy.top() < heading.bottom());
        assert!(heading.bottom() < text_rect(ui, &credential_rows[0]).top());
        assert!(ui.point(&credential_rows[0]).y > ui.point(DISCARD_NOTICE).y);
        let row_height = text_rect(ui, &credential_rows[0]).height();
        let mut previous_bottom = heading.bottom();
        for row in &credential_rows {
            let rect = text_rect(ui, row);
            assert!(rect.top() > previous_bottom);
            assert!(
                (rect.height() - row_height).abs() <= 1.0,
                "each credential label and value must fit on one line: {row}"
            );
            previous_bottom = rect.bottom();
        }
        assert!(previous_bottom < text_rect(ui, "重試").top());
        assert!(previous_bottom < text_rect(ui, "放棄").top());
        assert_eq!(click(ui, "複製").copied, vec![all_credentials.clone()]);
    };
    use AddFailure::{Blocked, Residue, Write};
    for (discard, failure) in [
        (false, Write),
        (true, Write),
        (false, Residue(ErrorCode::FileInUse)),
        (true, Blocked),
        (false, Residue(ErrorCode::DeleteFailed)),
        (true, Residue(ErrorCode::DeleteFailed)),
    ] {
        let original = VaultSnapshot::new_empty();
        let mut ui = ready(original.clone());
        ui.size = MINIMUM_SIZE;
        let save = failing_save(&mut ui, failure);
        let (senders, requests) = mock_replies(&mut ui, 1);
        submit(&mut ui);
        senders[0].send(Ok(fixture())).unwrap();
        until(&mut ui, |ui| !ui.points("確認").is_empty());
        click(&mut ui, "確認");
        assert!(ui.app.runtime.app.saving);
        assert_saving(&ui);
        assert_eq!(ui.app.runtime.sync_requests, 0);
        save.fail_write(&mut ui);
        assert!(ui.app.dialog.is_none());
        assert_eq!(ui.points(DISCARD_NOTICE).len(), 1);
        assert!(text_is_red(&ui, DISCARD_NOTICE));
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.points(SAVED_NOTICE).is_empty());
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        copy_credentials(&mut ui);
        if matches!(failure, Blocked) {
            click(&mut ui, "重試");
            assert!(!ui.app.runtime.app.saving);
            save.assert_counts(1, 0);
            copy_credentials(&mut ui);
        }
        let output = frame(&mut ui, true, Vec::new());
        assert!(
            output
                .viewport
                .contains(&egui::ViewportCommand::CancelClose)
        );
        assert!(ui.app.runtime.close_requested);
        let failed_cleanups = save.fail_cleanups(&mut ui, assert_saving, |ui| {
            assert_eq!(requests.get(), 1);
            copy_credentials(ui);
        });
        if discard {
            let mut output = click(&mut ui, "放棄");
            assert!(!ui.app.runtime.app.has_pending());
            assert!(ui.app.dialog.is_none());
            assert!(!ui.app.runtime.close_blocked());
            output.extend(frame(&mut ui, false, Vec::new()));
            assert!(output.viewport.contains(&egui::ViewportCommand::Close));
            assert_eq!(ui.current(), &original);
            save.assert_counts(1, failed_cleanups);
        } else {
            let output = save.retry(&mut ui, assert_saving);
            assert!(output.viewport.contains(&egui::ViewportCommand::Close));
            assert!(ui.app.dialog.is_none());
            save.assert_counts(
                2,
                failed_cleanups + usize::from(matches!(failure, Residue(_))),
            );
            let record = save.first_record();
            assert_eq!(record.secret, Secret::from_bytes(SEED));
            assert_bound_metadata(&record);
        }
        assert_eq!(requests.get(), 1);
        // The user requested close before retrying or discarding the failed save.
        assert_eq!(ui.app.runtime.sync_requests, 0);
        for label in [
            "手動保存驗證器資料",
            credential_rows[0].as_str(),
            credential_rows[1].as_str(),
            credential_rows[2].as_str(),
        ] {
            assert!(
                ui.points(label).is_empty(),
                "credentials retained after completion: {label}"
            );
        }
    }
}
