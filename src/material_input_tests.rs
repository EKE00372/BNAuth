use super::editor_state_tests::{command, cursor_indices, focus, import_ui, settle_undo};
use super::*;
use crate::test_support::key_event;

const SECRET: &str = "3132333435363738393031323334353637383930";
const SERIAL_LABEL: &str = "序號";
const RESTORE_LABEL: &str = "還原碼";
const DISPLAY_SERIAL: &str = "US-1404-0311-8994";

fn material_text<'a>(ui: &'a GroupUi, label: &str) -> &'a str {
    match label {
        "密鑰 *" => &ui.import().secret,
        SERIAL_LABEL => &ui.import().serial,
        RESTORE_LABEL => &ui.import().restore,
        _ => panic!("Unknown field: {label}"),
    }
}

fn paste_with_undo_redo(ui: &mut GroupUi, label: &str, input: &str, expected: &str) -> egui::Id {
    let id = focus(ui, label);
    let end = (expected.len(), expected.len());
    ui.frame(vec![egui::Event::Paste(input.into())]);
    assert_eq!(material_text(ui, label), expected, "{label}: {input:?}");
    assert_eq!(cursor_indices(ui, id), end);
    settle_undo(ui);
    command(ui, egui::Key::Z);
    assert!(material_text(ui, label).is_empty(), "{label}");
    command(ui, egui::Key::Y);
    assert_eq!(material_text(ui, label), expected, "{label}");
    assert_eq!(cursor_indices(ui, id), end);
    id
}

fn reject_preview(ui: &mut GroupUi, field: DialogEditor) {
    assert!(!ui.has_invalid_border(field), "{field:?}");
    ui.click(ui.point("預覽匯入"));
    assert!(ui.import().preview.is_none());
    assert!(ui.has_invalid_border(field), "{field:?}");
}

fn preview_entry(ui: &mut GroupUi) -> bnauth_core::Authenticator {
    ui.click(ui.point("預覽匯入"));
    let form = ui.import();
    let preview = form.preview.as_ref().expect("valid recovery material");
    preview.record(
        &form.fields.name,
        &form.fields.description,
        &form.fields.alias,
    )
}

#[test]
fn serial_paste_accepts_compact_dashed_and_mixed_input_with_cursor_and_undo() {
    for (input, accepted) in [
        ("us140403118994", "us140403118994"),
        ("\u{3000}us140403118994\u{3000}", "us140403118994"),
        ("us-1404-0311-8994", "us-1404-0311-8994"),
        ("\u{3000}us中1404 0311🧪8994é", "us140403118994"),
    ] {
        let mut ui = import_ui();
        let id = paste_with_undo_redo(&mut ui, SERIAL_LABEL, input, accepted);
        ui.key(egui::Key::Backspace);
        ui.type_text("5");
        assert_eq!(
            ui.import().serial,
            format!("{}5", &accepted[..accepted.len() - 1])
        );
        assert_eq!(cursor_indices(&ui, id), (accepted.len(), accepted.len()));
        ui.click(ui.point("預覽匯入"));
        assert_eq!(ui.import().serial, "US-1404-0311-8995");
    }

    let mut ui = import_ui();
    focus(&mut ui, "密鑰 *");
    ui.type_text(SECRET);
    focus(&mut ui, SERIAL_LABEL);
    ui.frame(vec![egui::Event::Paste("us/1404-0311-8994".into())]);
    assert_eq!(ui.import().serial, "us/1404-0311-8994");
    reject_preview(&mut ui, DialogEditor::Serial);
    assert_eq!(ui.import().serial, "us/1404-0311-8994");
    assert!(ui.points("序號的分隔符位置無效。").is_empty());
}

#[test]
fn filtered_serial_paste_maps_both_selection_endpoints_and_ignores_invalid_replacement() {
    for (input, reverse) in [
        ("us140403118994", false),
        ("us140403118994", true),
        ("中u s1404　0311🧪8994", false),
        ("中u s1404　0311🧪8994", true),
    ] {
        let mut ui = import_ui();
        let id = focus(&mut ui, SERIAL_LABEL);
        let mut events = vec![egui::Event::Paste(input.into())];
        let shift = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        if reverse {
            for _ in 0..2 {
                events.push(key_event(egui::Key::ArrowLeft, true, egui::Modifiers::NONE));
            }
            for _ in 0..8 {
                events.push(key_event(egui::Key::ArrowLeft, true, shift));
            }
        } else {
            events.push(key_event(egui::Key::Home, true, egui::Modifiers::NONE));
            for _ in 0..4 {
                events.push(key_event(
                    egui::Key::ArrowRight,
                    true,
                    egui::Modifiers::NONE,
                ));
            }
            for _ in 0..8 {
                events.push(key_event(egui::Key::ArrowRight, true, shift));
            }
        }
        ui.frame(events);
        assert_eq!(ui.import().serial, "us140403118994");
        let expected = if reverse { (4, 12) } else { (12, 4) };
        assert_eq!(cursor_indices(&ui, id), expected);
        ui.frame(Vec::new());
        assert_eq!(cursor_indices(&ui, id), expected);

        for event in [
            egui::Event::Text("中 é🧪".into()),
            egui::Event::Paste(" ／．－\u{3000}中文".into()),
        ] {
            ui.frame(vec![event]);
            assert_eq!(ui.import().serial, "us140403118994");
            assert_eq!(cursor_indices(&ui, id), expected);
        }
    }
}

#[test]
fn restore_preserves_ascii_input_and_formats_only_valid_submissions() {
    let mut ui = import_ui();
    let original = "ab-12cd.34/ef";
    let id = paste_with_undo_redo(&mut ui, RESTORE_LABEL, "中 ab-12 cd.34/ef🧪é", original);
    settle_undo(&mut ui);

    let shift = egui::Modifiers {
        shift: true,
        ..Default::default()
    };
    ui.frame(
        (0..5)
            .map(|_| key_event(egui::Key::ArrowLeft, true, shift))
            .collect(),
    );
    assert_eq!(cursor_indices(&ui, id), (8, 13));
    for event in [
        egui::Event::Text("中é！ ".into()),
        egui::Event::Paste(" ／．－🧪".into()),
    ] {
        ui.frame(vec![event]);
        assert_eq!(ui.import().restore, original);
        assert_eq!(cursor_indices(&ui, id), (8, 13));
    }
    ui.type_text("q中!");
    assert_eq!(ui.import().restore, "ab-12cd.q!");
    assert_eq!(cursor_indices(&ui, id), (10, 10));
    settle_undo(&mut ui);
    command(&mut ui, egui::Key::Z);
    assert_eq!(ui.import().restore, original);
    command(&mut ui, egui::Key::Y);
    assert_eq!(ui.import().restore, "ab-12cd.q!");
    assert_eq!(cursor_indices(&ui, id), (10, 10));

    focus(&mut ui, "密鑰 *");
    ui.type_text(SECRET);
    assert!(!ui.has_invalid_border(DialogEditor::Name));
    reject_preview(&mut ui, DialogEditor::RestoreCode);
    assert_eq!(ui.import().restore, "ab-12cd.q!");
    assert!(ui.has_invalid_border(DialogEditor::Name));
    focus(&mut ui, "名稱 *");
    ui.type_text("測試驗證器");
    assert!(!ui.has_invalid_border(DialogEditor::Name));
    assert!(ui.has_invalid_border(DialogEditor::RestoreCode));

    focus(&mut ui, RESTORE_LABEL);
    command(&mut ui, egui::Key::A);
    ui.type_text("ab12cd345");
    reject_preview(&mut ui, DialogEditor::RestoreCode);
    focus(&mut ui, RESTORE_LABEL);
    ui.type_text("67");
    reject_preview(&mut ui, DialogEditor::RestoreCode);
    assert_eq!(ui.import().restore, "ab12cd34567");
    focus(&mut ui, RESTORE_LABEL);
    ui.key(egui::Key::Backspace);
    assert_eq!(ui.import().restore, "ab12cd3456");
    let entry = preview_entry(&mut ui);
    assert_eq!(ui.import().restore, "AB12CD3456");
    assert_eq!(entry.restore_code.as_deref(), Some("AB12CD3456"));
}

#[test]
fn extra_pasted_digits_survive_filtering_and_block_preview_until_corrected() {
    let mut ui = import_ui();
    focus(&mut ui, "名稱 *");
    ui.type_text("測試驗證器");
    let fields = [
        ("密鑰 *", DialogEditor::Secret, SECRET),
        (SERIAL_LABEL, DialogEditor::Serial, DISPLAY_SERIAL),
        (RESTORE_LABEL, DialogEditor::RestoreCode, "ab12cd3456"),
    ];
    for (label, editor, valid) in fields {
        let payload = format!("{}{valid}中9", "中！ ".repeat(128));
        paste_with_undo_redo(&mut ui, label, &payload, &format!("{valid}9"));
        assert!(!ui.has_invalid_border(editor));
    }
    ui.click(ui.point("預覽匯入"));
    assert!(ui.import().preview.is_none());
    for (label, editor, valid) in fields {
        assert_eq!(material_text(&ui, label), format!("{valid}9"));
        assert!(ui.has_invalid_border(editor));
        focus(&mut ui, label);
        ui.key(egui::Key::Backspace);
        assert_eq!(material_text(&ui, label), valid);
        assert!(!ui.has_invalid_border(editor));
    }
    ui.click(ui.point("預覽匯入"));
    assert!(ui.import().preview.is_some());
}

#[test]
fn ime_and_accessibility_input_preserve_rejected_selections_and_filter_commits() {
    for (label, before, commit, expected) in [
        (
            SERIAL_LABEL,
            DISPLAY_SERIAL,
            "eu-9999-8888-7777中!",
            "eu-9999-8888-7777!",
        ),
        (RESTORE_LABEL, "AB12CD34EF", "x y-z中09", "xy-z09"),
    ] {
        let mut ui = import_ui();
        let id = focus(&mut ui, label);
        ui.frame(vec![egui::Event::Paste(before.into())]);
        command(&mut ui, egui::Key::A);
        let selection = cursor_indices(&ui, id);
        assert_ne!(selection.0, selection.1);

        for event in [
            egui::ImeEvent::Preedit {
                text: "ni".into(),
                active_range_chars: Some(0..2),
            },
            egui::ImeEvent::Commit("中文！ ".into()),
        ] {
            ui.frame(vec![egui::Event::Ime(event)]);
            assert_eq!(material_text(&ui, label), before, "{label}");
            assert_eq!(cursor_indices(&ui, id), selection);
        }
        for action in [
            egui::accesskit::Action::SetValue,
            egui::accesskit::Action::ReplaceSelectedText,
        ] {
            ui.frame(vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    action,
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: id.accesskit_id(),
                    data: Some(egui::accesskit::ActionData::Value("中文！ ".into())),
                },
            )]);
            assert_eq!(material_text(&ui, label), before, "{label} {action:?}");
            assert_eq!(cursor_indices(&ui, id), selection);
        }
        ui.frame(vec![egui::Event::Ime(egui::ImeEvent::Commit(
            commit.into(),
        ))]);
        assert_eq!(material_text(&ui, label), expected, "{label}");
        let end = expected.chars().count();
        assert_eq!(cursor_indices(&ui, id), (end, end));
    }
}

#[test]
fn existing_restore_json_keeps_mixed_case_after_metadata_render_and_apply() {
    let restore = "AbCd123456";
    let vault = crate::test_support::with_credentials(
        "既有驗證器",
        "既有備註",
        SECRET,
        "US140403118994",
        restore,
    );
    let json = bnauth_adapters::native::encode(&vault).unwrap();
    let loaded = bnauth_adapters::native::decode(&json).unwrap();
    assert_eq!(
        loaded.authenticators[0].restore_code.as_deref(),
        Some(restore)
    );
    let mut ui = GroupUi::new();
    ui.use_memory_vault(loaded.clone());
    let token = ui.app.model.change_token();
    let id = ui.app.model.entries[0].record.id;
    ui.open(Dialog::details(&ui.app.model, &ui.app.model.entries[0]));
    assert_eq!(ui.points(restore).len(), 1);
    ui.click(ui.point("×"));
    ui.app.edit(&ui.ctx, Some(id));
    ui.advance(4);
    ui.click(ui.point("套用"));
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.model.change_token(), token);
    assert_eq!(ui.app.model.snapshot(), loaded);
    assert_eq!(
        bnauth_adapters::native::encode(&ui.app.model.snapshot()).unwrap(),
        json
    );
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&loaded));
    assert!(!ui.app.runtime.app.saving);
    assert!(!ui.app.runtime.app.has_pending());
}

#[test]
fn valid_74_character_secret_autofills_the_serial_and_requires_a_name() {
    let mut ui = import_ui();
    assert_eq!(
        ui.points("接受 40 位密鑰或 74 位 WinAuth 未加密 secretdata，74位資料會自動帶入序號。")
            .len(),
        1
    );
    assert_eq!(ui.points("名稱 *").len(), 1);
    for (serial, restore) in [
        (SERIAL_LABEL, RESTORE_LABEL),
        ("US-1234-5678-9012", "A2C4E6G8J0"),
    ] {
        let (left, right) = (ui.point(serial), ui.point(restore));
        assert!(left.x < right.x && (left.y - right.y).abs() < 1.0);
    }
    assert!(ui.import().serial.is_empty() && ui.import().restore.is_empty());
    focus(&mut ui, "密鑰 *");
    let suffix: String = DISPLAY_SERIAL
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let packed = format!("{SECRET}{suffix}");
    assert_eq!(packed.len(), 74);
    let invalid = format!("{}!", &SECRET[..39]);
    ui.frame(vec![egui::Event::Paste(invalid.clone())]);
    assert_eq!(ui.import().secret, invalid);
    reject_preview(&mut ui, DialogEditor::Secret);
    let replace_key = |ui: &mut GroupUi, key: &str| {
        focus(ui, "密鑰 *");
        command(ui, egui::Key::A);
        ui.frame(vec![egui::Event::Paste(key.into())]);
    };
    replace_key(&mut ui, &packed);
    assert_eq!(ui.import().serial, DISPLAY_SERIAL);
    assert_eq!(focus(&mut ui, SERIAL_LABEL), DialogEditor::Serial.id());
    command(&mut ui, egui::Key::A);
    ui.key(egui::Key::Backspace);
    assert_eq!(ui.import().serial, DISPLAY_SERIAL);
    ui.click(ui.point("預覽匯入"));
    assert!(ui.import().fields.name.is_empty());
    assert!(ui.import().preview.is_none());
    assert!(ui.has_invalid_border(DialogEditor::Name));
    assert!(!ui.has_invalid_border(DialogEditor::Secret));
    let name = "自訂驗證器名稱";
    focus(&mut ui, "名稱 *");
    ui.type_text(name);

    let overlong = format!("{packed}0");
    replace_key(&mut ui, &overlong);
    assert!(ui.import().serial.is_empty() && !ui.import().serial_is_embedded);
    reject_preview(&mut ui, DialogEditor::Secret);
    assert_eq!(ui.import().secret, overlong.to_ascii_uppercase());
    focus(&mut ui, "密鑰 *");
    ui.key(egui::Key::Backspace);
    assert_eq!(ui.import().serial, DISPLAY_SERIAL);
    assert!(!ui.has_invalid_border(DialogEditor::Secret));
    let entry = preview_entry(&mut ui);
    assert_eq!(entry.serial.as_deref(), Some("US140403118994"));
    assert_eq!(entry.name, name);
    assert_eq!(entry.secret.hex(), SECRET);

    replace_key(&mut ui, &"11".repeat(20));
    assert!(ui.import().preview.is_none());
    assert!(ui.import().serial.is_empty());
    assert!(ui.points("確認").is_empty());
    focus(&mut ui, SERIAL_LABEL);
    ui.type_text("EU123456789012");
    assert_eq!(ui.import().serial, "EU123456789012");
    assert!(!ui.app.runtime.app.saving);
}
