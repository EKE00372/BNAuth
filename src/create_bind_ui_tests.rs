use super::*;
use crate::app::create_bind::{LOGIN_URL, Reply};
use bnauth_adapters::create_bind::{CreateBindFailure, CreatedAuthenticator};
use bnauth_core::{RecoveryMaterial, Secret, VaultSnapshot};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Sender},
    },
};

const CALLBACK: &str = "https://localhost/?ST=US-offline-fixture-session-token-1234567890";
const SERIAL: &str = "US-1234-5678-9012";
const RESTORE: &str = "ABCD123456";
const NAME: &str = "  新建驗證器  ";
const NOTE: &str = "  自訂備註  ";
const SEED: [u8; 20] = *b"12345678901234567890";
const SUCCESS_NOTICE: &str = "戰網帳號已成功綁定驗證器。按下確認將驗證器資料存入 BNAuth。";
const DISCARD_NOTICE: &str = "放棄操作會丟失驗證器資料，但戰網帳號的驗證器不會解綁。";
const NOT_SENT_NOTICE: &str = "綁定請求尚未送出。";
const SESSION_TOKEN_NOTICE: &str = "請重新取得 Session Token 然後再試一次。";
const BINDING_UNCONFIRMED_NOTICE: &str = "無法確認是否綁定成功。";
const ACCOUNT_SETUP_DETAIL: &str = "Battle.net 要求完成帳號設定。請先綁定手機號碼並完成簡訊驗證。";
const TRANSACTION_RESIDUE_PATH: &str =
    r"D:\BNAuth-fixture\.BNAuth.bnauth.00000000-0000-0000-0000-000000000001.tmp";
const REMOVED_UNCERTAIN_NOTICE: &str = "綁定結果不確定。帳號可能已綁定驗證器，但 BNAuth 未取得完整資料。請先到 Battle.net 核對綁定狀態；確認帳號沒有驗證器後，再重新登入並建立。";

#[derive(Default)]
struct FrameOutput {
    viewport: Vec<egui::ViewportCommand>,
    copied: Vec<String>,
}

fn frame(ui: &mut GroupUi, closing: bool, events: Vec<egui::Event>) -> FrameOutput {
    ui.time += 0.04;
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, ui.size)),
        time: Some(ui.time),
        events,
        ..Default::default()
    };
    if closing {
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
    }
    let ctx = ui.ctx.clone();
    let mut app_frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |root| {
        eframe::App::logic(&mut ui.app, root.ctx(), &mut app_frame);
        eframe::App::ui(&mut ui.app, root, &mut app_frame);
    });
    output.textures_delta.clear();
    ui.shapes = output.shapes;
    FrameOutput {
        viewport: output
            .viewport_output
            .remove(&egui::ViewportId::ROOT)
            .unwrap()
            .commands,
        copied: output
            .platform_output
            .commands
            .into_iter()
            .filter_map(|command| match command {
                egui::OutputCommand::CopyText(value) => Some(value),
                _ => None,
            })
            .collect(),
    }
}

fn draw(ui: &mut GroupUi) {
    frame(ui, false, Vec::new());
}

fn click(ui: &mut GroupUi, label: &str) -> FrameOutput {
    // The dialog title and its submit button both say 建立並綁定.
    let point = ui
        .points(label)
        .into_iter()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| panic!("No visible text: {label}"));
    click_at(ui, point)
}

fn click_at(ui: &mut GroupUi, point: Pos2) -> FrameOutput {
    let mut result = FrameOutput::default();
    for pressed in [true, false] {
        let output = frame(
            ui,
            false,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        result.viewport.extend(output.viewport);
        result.copied.extend(output.copied);
    }
    let output = frame(ui, false, Vec::new());
    result.viewport.extend(output.viewport);
    result.copied.extend(output.copied);
    result
}

fn until(ui: &mut GroupUi, done: impl Fn(&GroupUi) -> bool) -> FrameOutput {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut result = FrameOutput::default();
    loop {
        let output = frame(ui, false, Vec::new());
        result.viewport.extend(output.viewport);
        result.copied.extend(output.copied);
        if done(ui) {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "create-and-bind test did not finish"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn ready(vault: VaultSnapshot) -> GroupUi {
    let mut ui = GroupUi::new();
    ui.use_memory_vault(vault);
    ui.app.dialog = None;
    for _ in 0..3 {
        draw(&mut ui);
    }
    ui
}

fn current(ui: &GroupUi) -> &VaultSnapshot {
    ui.app.runtime.app.current.as_deref().unwrap()
}

fn text_is_red(ui: &GroupUi, label: &str) -> bool {
    fn matches(shape: &egui::Shape, label: &str) -> bool {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => text
                .galley
                .job
                .sections
                .iter()
                .all(|section| section.format.color == RED),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| matches(shape, label)),
            _ => false,
        }
    }
    ui.shapes.iter().any(|shape| matches(&shape.shape, label))
}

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

fn mock_replies(ui: &mut GroupUi, count: usize) -> (Vec<Sender<Reply>>, Rc<Cell<usize>>) {
    let (senders, receivers): (Vec<_>, Vec<_>) = (0..count).map(|_| mpsc::channel()).unzip();
    let receivers = RefCell::new(receivers.into_iter());
    let requests = Rc::new(Cell::new(0));
    let dispatched = requests.clone();
    ui.app.runtime.create_bind.dispatch = Some(Box::new(move |_, deadline| {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero());
        dispatched.set(dispatched.get() + 1);
        receivers.borrow_mut().next().ok_or("人工回覆已取用")
    }));
    (senders, requests)
}

fn open_form(ui: &mut GroupUi) {
    click(ui, "＋ 新增");
    assert_eq!(ui.points("從密鑰恢復").len(), 1);
    assert_eq!(ui.points("從 Email 恢復").len(), 1);
    assert_eq!(ui.points("建立並綁定").len(), 1);
    click(ui, "建立並綁定");
    assert!(matches!(ui.app.dialog, Some(Dialog::CreateBind(_))));
    draw(ui);
}

fn replace(ui: &mut GroupUi, editor: DialogEditor, value: &str) {
    ui.ctx
        .memory_mut(|memory| memory.request_focus(editor.id()));
    frame(
        ui,
        false,
        vec![
            egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Paste(value.to_owned()),
        ],
    );
}

fn try_replace_locked(ui: &mut GroupUi, editor: DialogEditor, value: &str) {
    let field = ui.ctx.read_response(editor.id()).unwrap();
    assert!(!field.enabled());
    click_at(ui, field.rect.center());
    assert!(!ui.ctx.memory(|memory| memory.has_focus(editor.id())));
    frame(
        ui,
        false,
        vec![
            egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Text("鍵盤輸入".to_owned()),
            egui::Event::Paste(value.to_owned()),
        ],
    );
    draw(ui);
}

fn submit(ui: &mut GroupUi) {
    open_form(ui);
    fill_metadata(ui);
    replace(ui, DialogEditor::CreateBindUrl, CALLBACK);
    click(ui, "建立並綁定");
    assert!(ui.app.runtime.create_bind.in_progress());
}

fn fill_metadata(ui: &mut GroupUi) {
    replace(ui, DialogEditor::CreateBindName, NAME);
    replace(ui, DialogEditor::CreateBindDescription, NOTE);
}

fn assert_metadata_enabled(ui: &GroupUi, enabled: bool) {
    for editor in [
        DialogEditor::CreateBindName,
        DialogEditor::CreateBindDescription,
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
    ui.size = Vec2::new(
        crate::runtime::MIN_WINDOW_WIDTH as f32,
        crate::runtime::MIN_WINDOW_HEIGHT as f32,
    );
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
    assert!(ui.has_invalid_border(DialogEditor::CreateBindName));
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
    assert_eq!(current(&ui), &original);

    replace(&mut ui, DialogEditor::CreateBindUrl, CALLBACK);
    click(&mut ui, "建立並綁定");
    assert_metadata_enabled(&ui, false);
    assert!(
        !ui.ctx
            .memory(|memory| memory.has_focus(DialogEditor::CreateBindUrl.id()))
    );
    try_replace_locked(&mut ui, DialogEditor::CreateBindName, "等待時不能改名");
    try_replace_locked(
        &mut ui,
        DialogEditor::CreateBindDescription,
        "等待時不能改備註",
    );
    assert_eq!(ui.points(NAME).len(), 1);
    assert_eq!(ui.points(NOTE).len(), 1);
    let error = bnauth_core::ErrorCode::retry_connection().to_string();
    senders[0]
        .send(Err(CreateBindFailure::NotSent(error.clone())))
        .unwrap();
    until(&mut ui, |ui| !ui.app.runtime.create_bind.in_progress());
    assert_eq!(ui.points(&error).len(), 1);
    assert!(text_is_red(&ui, &error));
    assert_eq!(ui.points(SESSION_TOKEN_NOTICE).len(), 1);
    assert!(text_is_red(&ui, SESSION_TOKEN_NOTICE));
    assert!(ui.point(SESSION_TOKEN_NOTICE).y > ui.point(&error).y);
    assert!(ui.points(NOT_SENT_NOTICE).is_empty());
    assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
    assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
    assert_metadata_enabled(&ui, true);
    replace(&mut ui, DialogEditor::CreateBindName, "尚未送出後可修改");
    replace(
        &mut ui,
        DialogEditor::CreateBindDescription,
        "可重新填寫備註",
    );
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
        until(&mut ui, |ui| !ui.app.runtime.create_bind.in_progress());
        assert_eq!(ui.points(&expired_token).len(), 1);
        assert!(text_is_red(&ui, &expired_token));
        assert_eq!(ui.points(SESSION_TOKEN_NOTICE).len(), 1);
        assert!(text_is_red(&ui, SESSION_TOKEN_NOTICE));
        assert!(ui.point(SESSION_TOKEN_NOTICE).y > ui.point(&expired_token).y);
        assert!(ui.points(NOT_SENT_NOTICE).is_empty());
        assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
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
        until(&mut ui, |ui| !ui.app.runtime.create_bind.in_progress());
        assert_eq!(ui.points(&expired_token).len(), 1);
        assert!(text_is_red(&ui, &expired_token));
        assert_eq!(ui.points(SESSION_TOKEN_NOTICE).len(), 1);
        assert!(text_is_red(&ui, SESSION_TOKEN_NOTICE));
        assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert!(ui.point(SESSION_TOKEN_NOTICE).y > ui.point(&expired_token).y);
        assert!(ui.points(NOT_SENT_NOTICE).is_empty());
        assert_eq!(ui.points("建立並綁定").len(), 1, "only the title remains");
        assert_metadata_enabled(&ui, false);
        try_replace_locked(&mut ui, DialogEditor::CreateBindName, "先核對帳號狀態");
        try_replace_locked(
            &mut ui,
            DialogEditor::CreateBindDescription,
            "不確定時不能改備註",
        );
        assert_eq!(ui.points(NAME).len(), 1);
        assert_eq!(ui.points(NOTE).len(), 1);
        assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
        assert_eq!(ui.points("建立並綁定").len(), 1);
        assert_eq!(requests.get(), previous_requests + 2);
        click(&mut ui, "重新開始");
        assert_eq!(
            requests.get(),
            previous_requests + 2,
            "resetting the form must not send a request"
        );
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert_metadata_enabled(&ui, true);
        assert_eq!(ui.points(NAME).len(), 1);
        assert_eq!(ui.points(NOTE).len(), 1);
        replace(&mut ui, DialogEditor::CreateBindName, "重新開始後可修改");
        replace(
            &mut ui,
            DialogEditor::CreateBindDescription,
            "重新開始後的新備註",
        );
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
        until(&mut ui, |ui| !ui.app.runtime.create_bind.in_progress());
        assert_eq!(ui.points(&setup_error).len(), 1);
        assert!(text_is_red(&ui, &setup_error));
        assert!(ui.points(NOT_SENT_NOTICE).is_empty());
        assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert!(ui.points(LOGIN_URL).is_empty());
        assert!(ui.points("取得 Session Token").is_empty());
        assert_eq!(ui.points("建立並綁定").len(), 1);
        assert_metadata_enabled(&ui, false);
        try_replace_locked(&mut ui, DialogEditor::CreateBindName, "手機驗證前不能改名");
        try_replace_locked(
            &mut ui,
            DialogEditor::CreateBindDescription,
            "手機驗證前不能改備註",
        );
        assert_eq!(ui.points(NAME).len(), 1);
        assert_eq!(ui.points(NOTE).len(), 1);
        assert!(!ui.app.runtime.app.has_pending());
        assert_eq!(current(&ui), &original);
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
                vec![egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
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
    assert_eq!(current(&ui), &original);
}

#[test]
fn a_created_authenticator_is_saved_only_after_naming_and_confirmation() {
    let mut original = large_list_vault();
    original.groups.truncate(4);
    original.groups[1].name = "建立來源".into();
    original.groups[2].name = "建立目標".into();
    original.groups[3].name = "已滿分組".into();
    original.authenticators = original.authenticators[..100]
        .iter()
        .chain(&original.authenticators[200..299])
        .chain(&original.authenticators[300..400])
        .cloned()
        .collect::<Vec<_>>()
        .into();
    original.validate().unwrap();
    let target_group = original.groups[2].id;
    let mut ui = ready(original.clone());
    // The current default group is full. Preflight must choose the first group with room.
    assert_eq!(
        ui.app.model.group_count(ui.app.group),
        bnauth_core::MAX_GROUP_ENTRIES
    );
    let (senders, requests) = mock_replies(&mut ui, 1);
    submit(&mut ui);
    senders[0].send(Ok(fixture())).unwrap();
    until(&mut ui, |ui| !ui.points("確認").is_empty());
    assert_eq!(current(&ui), &original);
    assert!(!ui.app.runtime.app.has_pending());
    assert_eq!(ui.points(SUCCESS_NOTICE).len(), 1);
    assert!(ui.points("取消").is_empty());
    assert!(ui.points("複製驗證器資料").is_empty());
    assert!(ui.points(LOGIN_URL).is_empty());
    assert_eq!(ui.points(SERIAL).len(), 1);
    assert_eq!(ui.points(RESTORE).len(), 1);
    assert_metadata_enabled(&ui, false);
    let code = bnauth_core::totp(&Secret::from_bytes(SEED), ui.app.runtime.frame_time).unwrap();
    assert_eq!(
        ui.points(&format!("{} {}", &code[..4], &code[4..])).len(),
        1
    );
    try_replace_locked(&mut ui, DialogEditor::CreateBindName, "");
    try_replace_locked(
        &mut ui,
        DialogEditor::CreateBindDescription,
        "結果後不能改備註",
    );
    assert_eq!(ui.points(NAME).len(), 1);
    assert_eq!(ui.points(NOTE).len(), 1);
    assert!(!ui.has_invalid_border(DialogEditor::CreateBindName));
    assert!(ui.app.runtime.create_bind.in_progress());
    assert_eq!(ui.points(SUCCESS_NOTICE).len(), 1);
    assert_eq!(current(&ui), &original);

    let full_labels = [ui.points("預設").len(), ui.points("已滿分組").len()];
    let target_labels = ui.points("建立目標").len();
    click(&mut ui, "建立來源");
    assert_eq!(ui.points("預設").len(), full_labels[0]);
    assert_eq!(ui.points("已滿分組").len(), full_labels[1]);
    assert_eq!(ui.points("建立目標").len(), target_labels + 1);
    click(&mut ui, "建立目標");
    click(&mut ui, "確認");
    until(&mut ui, |ui| {
        !ui.app.runtime.app.saving && current(ui).revision > original.revision
    });
    assert_eq!(
        current(&ui).authenticators.len(),
        original.authenticators.len() + 1
    );
    assert_eq!(
        &current(&ui).authenticators[..original.authenticators.len()],
        original.authenticators.as_slice()
    );
    let record = current(&ui).authenticators.last().unwrap();
    assert_eq!(record.secret, Secret::from_bytes(SEED));
    assert_eq!(record.group_id, target_group);
    assert_eq!(record.sort_order, bnauth_core::MAX_GROUP_ENTRIES as u32 - 1);
    assert_eq!(record.serial.as_deref(), Some("US123456789012"));
    assert_eq!(record.restore_code.as_deref(), Some(RESTORE));
    assert_eq!(record.name, NAME);
    assert_eq!(record.description, NOTE);
    assert_eq!(requests.get(), 1);
    assert!(!ui.app.runtime.create_bind.in_progress());
}

#[test]
fn binding_waits_for_its_reply_and_requires_explicit_abandon_after_success() {
    let original = VaultSnapshot::new_empty();
    let mut ui = ready(original.clone());
    let (senders, requests) = mock_replies(&mut ui, 1);
    submit(&mut ui);
    click(&mut ui, "×");
    assert!(matches!(ui.app.dialog, Some(Dialog::CreateBind(_))));
    assert!(ui.app.runtime.create_bind.in_progress());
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
    assert!(ui.app.runtime.create_bind.in_progress());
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
    assert!(ui.app.runtime.create_bind.in_progress());
    click(&mut ui, "放棄");
    assert!(ui.app.dialog.is_none());
    assert!(!ui.app.runtime.create_bind.in_progress());
    assert!(!ui.app.runtime.close_blocked());
    assert_eq!(current(&ui), &original);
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
        until(&mut ui, |ui| !ui.app.runtime.create_bind.in_progress());
        assert_eq!(ui.points(&error).len(), 1);
        assert!(text_is_red(&ui, &error));
        assert_eq!(ui.points(BINDING_UNCONFIRMED_NOTICE).len(), 1);
        assert!(text_is_red(&ui, BINDING_UNCONFIRMED_NOTICE));
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
        assert!(ui.point(BINDING_UNCONFIRMED_NOTICE).y > ui.point(&error).y);
        assert!(ui.points(NOT_SENT_NOTICE).is_empty());
        assert_eq!(ui.points("建立並綁定").len(), 1);
        assert_eq!(failed_requests.get(), 1);
        click(&mut ui, "×");
        assert!(ui.app.dialog.is_none());
        assert!(!ui.app.runtime.create_bind.in_progress());
        assert!(!ui.app.runtime.app.has_pending());
        assert!(!ui.app.runtime.close_blocked());
        assert_eq!(failed_requests.get(), 1);
        assert_eq!(current(&ui), &original);
    }
}

#[test]
fn create_and_bind_checks_read_only_and_capacity_before_sending() {
    for state in ["readonly", "group-full", "vault-full"] {
        let original = if state == "readonly" {
            VaultSnapshot::new_empty()
        } else {
            let mut vault = large_list_vault();
            if state == "group-full" {
                vault
                    .authenticators
                    .truncate(bnauth_core::MAX_GROUP_ENTRIES);
                vault.groups.truncate(1);
            }
            vault
        };
        let mut ui = ready(original.clone());
        let (_senders, requests) = mock_replies(&mut ui, 1);
        if state == "readonly" {
            ui.app.runtime.app.repository_state.read_only = true;
            draw(&mut ui);
        }
        if state == "group-full" {
            open_form(&mut ui);
            fill_metadata(&mut ui);
            replace(&mut ui, DialogEditor::CreateBindUrl, CALLBACK);
            assert_eq!(ui.points("無可用分組").len(), 1);
            click(&mut ui, "建立並綁定");
            assert_eq!(ui.points("無可用分組").len(), 1);
        } else {
            click(&mut ui, "＋ 新增");
            assert!(ui.points("建立並綁定").is_empty());
        }
        assert_eq!(requests.get(), 0, "sent request for {state}");
        assert!(!ui.app.runtime.create_bind.in_progress());
        assert!(!ui.app.runtime.app.has_pending());
        assert_eq!(current(&ui), &original);
    }
}

struct FailFirstSave {
    attempts: Arc<AtomicUsize>,
    records: Arc<Mutex<Vec<bnauth_core::Authenticator>>>,
    cleanups: Arc<AtomicUsize>,
    release: Arc<Mutex<mpsc::Receiver<()>>>,
    leave_residue: bool,
    block_on_failure: bool,
    residue_present: Arc<AtomicBool>,
    cleanup_error: bnauth_core::ErrorCode,
    state: bnauth_app::RepositoryState,
}

impl bnauth_app::Repository for FailFirstSave {
    fn commit(&mut self, candidate: &VaultSnapshot) -> Result<bnauth_app::CommitOutcome, String> {
        let [record] = candidate.authenticators.as_slice() else {
            panic!("expected one generated authenticator");
        };
        self.records.lock().unwrap().push(record.clone());
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .expect("the test must release the save worker");
        if attempt == 0 {
            self.state.cleanup_required = self.leave_residue;
            self.state.blocked = self.block_on_failure;
            return Err(bnauth_core::ErrorCode::WriteFailed.notice().to_string());
        }
        assert!(!self.state.needs_attention());
        candidate.validate()?;
        let mut snapshot = candidate.clone();
        snapshot.revision += 1;
        Ok(bnauth_app::CommitOutcome {
            snapshot,
            warning: None,
        })
    }

    fn retry_cleanup(&mut self) -> Result<(), String> {
        assert!(self.state.cleanup_required && !self.state.blocked);
        self.cleanups.fetch_add(1, Ordering::SeqCst);
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .expect("the test must release the cleanup worker");
        if self.residue_present.load(Ordering::Acquire) {
            return Err(self
                .cleanup_error
                .manual_delete(TRANSACTION_RESIDUE_PATH)
                .to_string());
        }
        self.state.cleanup_required = false;
        Ok(())
    }

    fn defer_cleanup(&mut self) {
        self.state.cleanup_required = false;
    }

    fn state(&self) -> bnauth_app::RepositoryState {
        self.state
    }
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
        for label in [
            "手動保存驗證器資料",
            "複製",
            "複製全部",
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
        assert!(ui.points("複製全部").is_empty());
        assert_eq!(click(ui, "複製").copied, vec![all_credentials.clone()]);
    };
    for (discard, leave_residue, blocked, cleanup_error) in [
        (false, false, false, bnauth_core::ErrorCode::FileInUse),
        (true, false, false, bnauth_core::ErrorCode::FileInUse),
        (false, true, false, bnauth_core::ErrorCode::FileInUse),
        (true, false, true, bnauth_core::ErrorCode::FileInUse),
        (false, true, false, bnauth_core::ErrorCode::DeleteFailed),
        (true, true, false, bnauth_core::ErrorCode::DeleteFailed),
    ] {
        let original = VaultSnapshot::new_empty();
        let mut ui = ready(original.clone());
        ui.size = Vec2::new(
            crate::runtime::MIN_WINDOW_WIDTH as f32,
            crate::runtime::MIN_WINDOW_HEIGHT as f32,
        );
        let attempts = Arc::new(AtomicUsize::new(0));
        let records = Arc::new(Mutex::new(Vec::new()));
        let cleanups = Arc::new(AtomicUsize::new(0));
        let residue_present = Arc::new(AtomicBool::new(true));
        let worker_residue_present = residue_present.clone();
        let (release, gate) = mpsc::channel();
        let worker_release = Arc::new(Mutex::new(gate));
        let worker_attempts = attempts.clone();
        let worker_records = records.clone();
        let worker_cleanups = cleanups.clone();
        let worker_vault = original.clone();
        ui.app.runtime.app = bnauth_app::Application::start(Box::new(move || {
            Ok((
                Box::new(FailFirstSave {
                    attempts: worker_attempts.clone(),
                    records: worker_records.clone(),
                    cleanups: worker_cleanups.clone(),
                    release: worker_release.clone(),
                    leave_residue,
                    block_on_failure: blocked,
                    residue_present: worker_residue_present.clone(),
                    cleanup_error,
                    state: Default::default(),
                }),
                Some(worker_vault.clone()),
            ))
        }));
        until(&mut ui, |ui| {
            ui.app.runtime.app.phase == bnauth_app::Phase::Ready
        });
        let (senders, requests) = mock_replies(&mut ui, 1);
        submit(&mut ui);
        senders[0].send(Ok(fixture())).unwrap();
        until(&mut ui, |ui| !ui.points("確認").is_empty());
        click(&mut ui, "確認");
        assert!(ui.app.runtime.app.saving);
        assert_saving(&ui);
        release.send(()).unwrap();
        until(&mut ui, |ui| ui.app.runtime.app.error.is_some());
        assert!(ui.app.runtime.app.has_pending());
        assert!(!ui.app.runtime.create_bind.in_progress());
        assert!(ui.app.dialog.is_none());
        assert_eq!(current(&ui), &original);
        assert_eq!(ui.points(DISCARD_NOTICE).len(), 1);
        assert!(text_is_red(&ui, DISCARD_NOTICE));
        assert!(ui.points(SESSION_TOKEN_NOTICE).is_empty());
        assert!(ui.points(REMOVED_UNCERTAIN_NOTICE).is_empty());
        assert!(ui.points(BINDING_UNCONFIRMED_NOTICE).is_empty());
        assert_eq!(ui.app.runtime.app.repository_state.blocked, blocked);
        assert_eq!(
            ui.app.runtime.app.repository_state.cleanup_required,
            leave_residue
        );
        copy_credentials(&mut ui);
        if blocked {
            click(&mut ui, "重試");
            assert!(!ui.app.runtime.app.saving);
            assert_eq!(attempts.load(Ordering::SeqCst), 1);
            assert_eq!(cleanups.load(Ordering::SeqCst), 0);
            copy_credentials(&mut ui);
        }
        let output = frame(&mut ui, true, Vec::new());
        assert!(
            output
                .viewport
                .contains(&egui::ViewportCommand::CancelClose)
        );
        assert!(ui.app.runtime.close_requested);
        let failed_cleanups = if cleanup_error == bnauth_core::ErrorCode::DeleteFailed {
            2
        } else {
            1
        };
        if leave_residue {
            let cleanup_notice = cleanup_error
                .manual_delete(TRANSACTION_RESIDUE_PATH)
                .to_string();
            for attempt in 1..=failed_cleanups {
                click(&mut ui, "重試");
                assert!(ui.app.runtime.app.cleaning);
                assert_saving(&ui);
                release.send(()).unwrap();
                until(&mut ui, |ui| {
                    !ui.app.runtime.app.cleaning
                        && ui.app.runtime.app.error.as_deref() == Some(cleanup_notice.as_str())
                });
                assert!(ui.app.runtime.app.has_pending());
                assert!(ui.app.runtime.app.repository_state.cleanup_required);
                assert!(!ui.app.runtime.app.repository_state.blocked);
                assert!(!ui.points(cleanup_error.description()).is_empty());
                assert!(
                    !ui.points(&format!("請手動刪除下列檔案：\n{TRANSACTION_RESIDUE_PATH}"))
                        .is_empty()
                );
                assert_eq!(attempts.load(Ordering::SeqCst), 1);
                assert_eq!(cleanups.load(Ordering::SeqCst), attempt);
                assert_eq!(requests.get(), 1);
                assert_eq!(current(&ui), &original);
                copy_credentials(&mut ui);
            }
        }
        if discard {
            let mut output = click(&mut ui, "放棄");
            assert!(!ui.app.runtime.app.has_pending());
            assert!(!ui.app.runtime.create_bind.in_progress());
            assert!(ui.app.dialog.is_none());
            assert!(!ui.app.runtime.close_blocked());
            output
                .viewport
                .extend(frame(&mut ui, false, Vec::new()).viewport);
            assert!(output.viewport.contains(&egui::ViewportCommand::Close));
            assert_eq!(current(&ui), &original);
            assert_eq!(attempts.load(Ordering::SeqCst), 1);
            assert_eq!(requests.get(), 1);
            assert_eq!(records.lock().unwrap().len(), 1);
        } else {
            if leave_residue {
                residue_present.store(false, Ordering::Release);
            }
            let mut output = click(&mut ui, "重試");
            if leave_residue {
                assert!(ui.app.runtime.app.cleaning);
                assert_saving(&ui);
                release.send(()).unwrap();
                output
                    .viewport
                    .extend(until(&mut ui, |ui| ui.app.runtime.app.saving).viewport);
            }
            assert!(ui.app.runtime.app.saving);
            assert_saving(&ui);
            release.send(()).unwrap();
            output.viewport.extend(
                until(&mut ui, |ui| current(ui).revision == original.revision + 1).viewport,
            );
            assert!(output.viewport.contains(&egui::ViewportCommand::Close));
            assert_eq!(attempts.load(Ordering::SeqCst), 2);
            assert_eq!(requests.get(), 1);
            assert!(!ui.app.runtime.create_bind.in_progress());
            let records = records.lock().unwrap();
            assert_eq!(records.len(), 2);
            for record in records.iter() {
                assert_eq!(record.secret, Secret::from_bytes(SEED));
                assert_eq!(record.serial.as_deref(), Some("US123456789012"));
                assert_eq!(record.restore_code.as_deref(), Some(RESTORE));
                assert_eq!(record.name, NAME);
                assert_eq!(record.description, NOTE);
            }
            assert_eq!(records[0], records[1]);
        }
        assert_eq!(
            cleanups.load(Ordering::SeqCst),
            if leave_residue {
                failed_cleanups + usize::from(!discard)
            } else {
                0
            }
        );
        for label in [
            "手動保存驗證器資料",
            "複製全部",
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
