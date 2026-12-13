use super::*;

#[path = "drag_ui_tests.rs"]
mod drag_ui_tests;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const WINDOW_SIZE: Vec2 = MINIMUM_SIZE;
const INPUT_CHAR_LIMIT: usize = 128;
const ALIAS_CHAR_LIMIT: usize = 64;

fn ready_ui(name: &str, description: &str) -> (GroupUi, Arc<AtomicUsize>) {
    let mut vault = bnauth_core::VaultSnapshot::new_empty();
    crate::test_support::add_entry(&mut vault, 0, name, description, &"11".repeat(20));
    ready_with_vault(vault)
}

fn ready_with_vault(vault: bnauth_core::VaultSnapshot) -> (GroupUi, Arc<AtomicUsize>) {
    let mut ui = GroupUi::new();
    let commits = ui.use_memory_vault(vault);
    ui.app.dialog = None;
    for _ in 0..4 {
        frame(&mut ui, Vec::new());
    }
    (ui, commits)
}

// Exercise the full production App::logic -> App::ui route, including search,
// dialogs, save detection and actual commit counts.
fn frame(ui: &mut GroupUi, events: Vec<egui::Event>) -> egui::CursorIcon {
    let mut input = lifecycle_ui_tests::viewport_input(ui, WINDOW_SIZE, false, false, false);
    input.events = events;
    ui.app_frame(input).platform_output.cursor_icon
}

fn click(ui: &mut GroupUi, point: Pos2) {
    for pressed in [true, false] {
        frame(
            ui,
            click_events(point, egui::PointerButton::Primary, pressed),
        );
    }
    frame(ui, Vec::new());
}

fn click_label(ui: &mut GroupUi, label: &str) {
    let point = ui.point(label);
    click(ui, point);
}

fn command(ui: &mut GroupUi, key: egui::Key) {
    send_key(ui, key, egui::Modifiers::CTRL | egui::Modifiers::COMMAND);
}

fn send_key(ui: &mut GroupUi, key: egui::Key, modifiers: egui::Modifiers) {
    for pressed in [true, false] {
        frame(ui, vec![key_event(key, pressed, modifiers)]);
    }
}

fn settle_undo(ui: &mut GroupUi) {
    frame(ui, Vec::new());
    ui.time += 1.1;
    frame(ui, Vec::new());
}

fn open_edit(ui: &mut GroupUi) {
    let id = ui.app.model.entries[0].record.id;
    ui.app.edit(&ui.ctx, Some(id));
    for _ in 0..4 {
        frame(ui, Vec::new());
    }
}

fn assert_no_writes(
    ui: &mut GroupUi,
    commits: &AtomicUsize,
    original: &bnauth_core::VaultSnapshot,
    token: u64,
) {
    // Give the real save detector and repository worker a chance to run before
    // counting, so an accidental asynchronous commit cannot escape the test.
    frame(ui, Vec::new());
    drain_memory_app(&mut ui.app.runtime.app);
    assert_eq!(commits.load(Ordering::Relaxed), 0);
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(original));
    assert_eq!(ui.app.model.snapshot(), *original);
    assert_eq!(ui.app.model.change_token(), token);
    assert!(!ui.app.runtime.app.saving);
    assert!(!ui.app.runtime.app.has_pending());
}

fn megabyte_json() -> String {
    // No line breaks: egui's single-line filtering must not be the reason this
    // approximately 1 MiB clipboard payload becomes small. Multi-byte scalars,
    // combining marks and emoji are deliberately interleaved across the limit.
    let row = r#"{"event":"繁體中文🧪👨‍👩‍👧‍👦 é","message":"clipboard log entry"}"#;
    let payload = row.repeat((1024_usize * 1024).div_ceil(row.len()));
    assert!(payload.len() >= 1024 * 1024);
    payload
}

fn assert_layout_is_bounded(ui: &GroupUi, expected: &str) -> bool {
    fn visit(shape: &egui::Shape, expected: &str, found: &mut bool) {
        match shape {
            egui::Shape::Text(text) => {
                let source = text.galley.text();
                assert!(
                    source.chars().count() <= INPUT_CHAR_LIMIT,
                    "a text galley laid out an over-limit clipboard payload"
                );
                *found |= source == expected;
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, expected, found);
                }
            }
            _ => {}
        }
    }
    let mut found = false;
    for shape in &ui.shapes {
        visit(&shape.shape, expected, &mut found);
    }
    found
}

#[test]
fn minimum_window_search_and_list_shortcuts_respect_focus_and_write_access() {
    let key = |ui: &mut GroupUi, key, modifiers| {
        for pressed in [true, false] {
            frame(
                ui,
                vec![
                    egui::Event::ModifiersChanged(modifiers),
                    key_event(key, pressed, modifiers),
                ],
            );
        }
    };
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    for read_only in [false, true] {
        let (mut ui, commits) = ready_ui("搜尋文字", "");
        let before = ui.app.model.snapshot();
        let token = ui.app.model.change_token();
        ui.app.runtime.app.repository_state.growth_limited = true;
        ui.app.runtime.app.repository_state.read_only = read_only;
        for _ in 0..3 {
            frame(&mut ui, Vec::new());
        }
        if read_only {
            let notice = ui.point(READ_ONLY_UPDATE_NOTICE);
            let reload = ui.point("重新讀取");
            assert!((notice.y - reload.y).abs() <= 1.0 && notice.x < reload.x);
        } else {
            assert!(ui.points(READ_ONLY_UPDATE_NOTICE).is_empty());
        }
        click_label(&mut ui, "根據名稱或別名查找");
        frame(&mut ui, vec![egui::Event::Text("搜尋".into())]);
        key(&mut ui, egui::Key::A, ctrl);
        assert!(ui.app.selected.is_empty());
        key(&mut ui, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(ui.app.query.is_empty());
        assert!(ui.app.dialog.is_none());
        click_label(&mut ui, "搜尋文字");
        click_label(&mut ui, "根據名稱或別名查找");
        key(&mut ui, egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(ui.app.selected.len(), 1);
        click_label(&mut ui, "搜尋文字");
        assert!(ui.app.selected.is_empty());
        key(&mut ui, egui::Key::A, ctrl);
        assert_eq!(ui.app.selected.len(), 1);
        assert_eq!(ui.points("已選 1").len(), 1);
        key(&mut ui, egui::Key::Delete, egui::Modifiers::NONE);
        if read_only {
            assert!(ui.app.dialog.is_none());
            click_label(&mut ui, "刪除");
            assert!(ui.app.dialog.is_none());
        } else {
            assert!(matches!(&ui.app.dialog, Some(Dialog::Delete(rows)) if rows.len() == 1));
            click_label(&mut ui, "×");
        }
        assert_eq!(ui.app.selected.len(), 1);
        assert_no_writes(&mut ui, &commits, &before, token);
    }
}

#[test]
fn minimum_window_edit_keeps_invalid_alias_and_limits_typing_and_paste() {
    let mut vault = list_vault(101);
    vault.authenticators[0].alias = "常用A".into();
    vault.authenticators[100].alias = "常用B".into();
    let (mut ui, commits) = ready_with_vault(vault);
    let before = ui.app.model.snapshot();
    let token = ui.app.model.change_token();
    open_edit(&mut ui);
    let bounds = ui.dialog_content_rect();
    for field in [
        DialogEditor::Name,
        DialogEditor::Description,
        DialogEditor::Alias,
    ] {
        assert!(bounds.contains_rect(ui.ctx.read_response(field.id()).unwrap().rect));
    }
    let replace = |ui: &mut GroupUi, paste, text: &str| {
        let field = ui.ctx.read_response(DialogEditor::Alias.id()).unwrap();
        click(ui, field.rect.center());
        command(ui, egui::Key::A);
        frame(ui, vec![edit_input(paste, text)]);
    };
    for paste in [false, true] {
        replace(&mut ui, paste, "有 空格");
        assert!(ui.has_invalid_border(DialogEditor::Alias));
        click_label(&mut ui, "套用");
        assert!(
            matches!(&ui.app.dialog, Some(Dialog::Edit { fields: EntryFields { alias, .. }, .. }) if alias == "有 空格")
        );
        let expected = "漢".repeat(ALIAS_CHAR_LIMIT);
        replace(&mut ui, paste, &format!("{expected}!"));
        frame(&mut ui, vec![egui::Event::Text("X".into())]);
        assert!(
            matches!(&ui.app.dialog, Some(Dialog::Edit { fields: EntryFields { alias, .. }, .. }) if alias == &expected)
        );
        assert!(!ui.has_invalid_border(DialogEditor::Alias));
    }
    click_label(&mut ui, "×");
    assert_no_writes(&mut ui, &commits, &before, token);

    open_edit(&mut ui);
    replace(&mut ui, true, "常用B");
    assert!(ui.has_invalid_border(DialogEditor::Alias));
    click_label(&mut ui, "套用");
    assert!(
        matches!(&ui.app.dialog, Some(Dialog::Edit { fields: EntryFields { alias, .. }, .. }) if alias == "常用B")
    );
    replace(&mut ui, false, "常用A");
    assert!(!ui.has_invalid_border(DialogEditor::Alias));
    click_label(&mut ui, "套用");
    assert!(ui.app.dialog.is_none());
    assert_no_writes(&mut ui, &commits, &before, token);
}

#[test]
fn megabyte_unicode_search_paste_is_bounded_before_layout_and_never_writes() {
    let (mut ui, commits) = ready_ui("原始名稱", "原始備註");
    let original = ui.current().clone();
    let token = ui.app.model.change_token();
    click_label(&mut ui, "全選");
    assert_eq!(ui.app.selected.len(), 1);
    click_label(&mut ui, "根據名稱或別名查找");
    let payload = megabyte_json();
    let expected: String = payload.chars().take(INPUT_CHAR_LIMIT).collect();
    frame(&mut ui, vec![egui::Event::Paste(payload)]);
    assert_eq!(ui.app.query, expected);
    assert!(ui.app.selected.is_empty());
    // A newly focused search may not paint its text in the paste frame. Every
    // galley emitted by that frame must already be bounded; its next ordinary
    // frame must paint the exact bounded query without any synthetic state.
    assert_layout_is_bounded(&ui, &expected);
    frame(&mut ui, Vec::new());
    assert!(
        assert_layout_is_bounded(&ui, &expected),
        "the search did not lay out the bounded query on its next frame"
    );
    assert_no_writes(&mut ui, &commits, &original, token);

    click_label(&mut ui, "×");
    assert!(ui.app.query.is_empty());
    click_label(&mut ui, "全選");
    assert_eq!(ui.app.selected.len(), 1);
    click_label(&mut ui, "取消");
    assert!(ui.app.selected.is_empty());
    assert_no_writes(&mut ui, &commits, &original, token);
}

#[derive(Clone, Copy, Debug)]
enum EditField {
    Name,
    Description,
}

impl EditField {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "名稱 *",
            Self::Description => "備註",
        }
    }

    fn value(self, ui: &GroupUi) -> &str {
        match ui.app.dialog.as_ref() {
            Some(Dialog::Edit {
                fields: EntryFields {
                    name, description, ..
                },
                ..
            }) => match self {
                Self::Name => name,
                Self::Description => description,
            },
            _ => panic!("Expected the edit draft for {self:?}"),
        }
    }
}

#[test]
fn megabyte_unicode_note_paste_is_bounded_and_keeps_draft_undo_redo() {
    let field = EditField::Description;
    let (mut ui, commits) = ready_ui("原始名稱🧪", "原始備註 é");
    let original = ui.current().clone();
    let token = ui.app.model.change_token();
    open_edit(&mut ui);
    let point = ui.point(field.label()) + Vec2::new(0.0, 24.0);
    click(&mut ui, point);
    assert!(ui.ctx.memory(|memory| memory.focused()).is_some());
    let before = field.value(&ui).to_owned();
    settle_undo(&mut ui);
    command(&mut ui, egui::Key::A);
    let payload = megabyte_json();
    let expected: String = payload.chars().take(INPUT_CHAR_LIMIT).collect();
    frame(&mut ui, vec![egui::Event::Paste(payload)]);
    assert_eq!(field.value(&ui), expected, "{field:?}");
    assert!(
        assert_layout_is_bounded(&ui, &expected),
        "the bounded edit value was not laid out in the paste frame"
    );

    settle_undo(&mut ui);
    command(&mut ui, egui::Key::Z);
    assert_eq!(field.value(&ui), before, "{field:?} undo");
    command(&mut ui, egui::Key::Y);
    assert_eq!(field.value(&ui), expected, "{field:?} redo");

    assert_eq!(expected.chars().count(), INPUT_CHAR_LIMIT);
    assert_no_writes(&mut ui, &commits, &original, token);
    click_label(&mut ui, "×");
    assert!(ui.app.dialog.is_none());
    assert_no_writes(&mut ui, &commits, &original, token);
}

#[test]
fn megabyte_unicode_import_name_paste_is_bounded_and_keeps_draft_undo_redo() {
    let (mut ui, commits) = ready_ui("原始名稱", "原始備註");
    let original = ui.current().clone();
    let token = ui.app.model.change_token();
    ui.app.edit(&ui.ctx, None);
    for _ in 0..4 {
        frame(&mut ui, Vec::new());
    }
    let point = ui.point(EditField::Name.label()) + Vec2::new(0.0, 24.0);
    click(&mut ui, point);
    settle_undo(&mut ui);
    let mut payload = megabyte_json();
    let expected: String = payload.chars().take(INPUT_CHAR_LIMIT).collect();
    payload.insert_str(0, "\0\u{000b}\u{001f}");
    frame(&mut ui, vec![egui::Event::Paste(payload)]);
    assert_eq!(ui.import().fields.name, expected);
    assert!(assert_layout_is_bounded(&ui, &expected));
    settle_undo(&mut ui);
    command(&mut ui, egui::Key::Z);
    assert!(ui.import().fields.name.is_empty());
    command(&mut ui, egui::Key::Y);
    assert_eq!(ui.import().fields.name, expected);
    let alias = ui.point("別名") + Vec2::new(0.0, 24.0);
    click(&mut ui, alias);
    let expected_alias = "龍".repeat(ALIAS_CHAR_LIMIT);
    frame(
        &mut ui,
        vec![egui::Event::Paste("龍".repeat(ALIAS_CHAR_LIMIT + 1))],
    );
    assert_eq!(ui.import().fields.alias, expected_alias);
    command(&mut ui, egui::Key::A);
    frame(
        &mut ui,
        vec![egui::Event::Text("虎".repeat(ALIAS_CHAR_LIMIT + 1))],
    );
    assert_eq!(ui.import().fields.alias, "虎".repeat(ALIAS_CHAR_LIMIT));
    click_label(&mut ui, "×");
    assert!(ui.app.dialog.is_none());
    assert_no_writes(&mut ui, &commits, &original, token);
}

#[test]
fn existing_names_and_notes_at_char_limit_survive_undo_and_unchanged_apply_without_writes() {
    for (name, note) in [("A", "N"), ("🧪", "備")] {
        let name = name.repeat(INPUT_CHAR_LIMIT);
        let note = note.repeat(INPUT_CHAR_LIMIT);
        let (mut ui, commits) = ready_ui(&name, &note);
        let original = ui.current().clone();
        let token = ui.app.model.change_token();
        open_edit(&mut ui);
        assert_eq!(EditField::Name.value(&ui), name);
        assert_eq!(EditField::Description.value(&ui), note);
        for expected in [&name, &note] {
            assert!(
                assert_layout_is_bounded(&ui, expected),
                "opening a full field must lay out the entire stored value"
            );
        }
        for field in [EditField::Name, EditField::Description] {
            let before = field.value(&ui).to_owned();
            let point = ui.point(field.label()) + Vec2::new(0.0, 24.0);
            click(&mut ui, point);
            settle_undo(&mut ui);
            command(&mut ui, egui::Key::A);
            frame(&mut ui, vec![egui::Event::Paste("暫時修改🧪".into())]);
            assert_eq!(field.value(&ui), "暫時修改🧪");
            settle_undo(&mut ui);
            command(&mut ui, egui::Key::Z);
            assert_eq!(field.value(&ui), before, "{field:?} undo");
            command(&mut ui, egui::Key::Y);
            assert_eq!(field.value(&ui), "暫時修改🧪", "{field:?} redo");
            command(&mut ui, egui::Key::Z);
            assert_eq!(field.value(&ui), before, "{field:?} second undo");
        }
        click_label(&mut ui, "套用");
        assert!(ui.app.dialog.is_none());
        assert_no_writes(&mut ui, &commits, &original, token);
    }
}

#[test]
fn search_128_scalar_boundary_preserves_unicode_and_lowercase_expansion() {
    for name in [
        "A".repeat(INPUT_CHAR_LIMIT),
        "中文🧪é".chars().cycle().take(INPUT_CHAR_LIMIT).collect(),
        "İ".repeat(INPUT_CHAR_LIMIT / 2),
    ] {
        let (mut ui, commits) = ready_ui(&name, "原始備註");
        let original = ui.current().clone();
        let token = ui.app.model.change_token();
        click_label(&mut ui, "根據名稱或別名查找");
        // U+0130 lowercases to two scalars (i + combining dot). The 128-scalar
        // search boundary applies to the entered query after that expansion.
        let query = name.to_lowercase();
        assert_eq!(query.chars().count(), INPUT_CHAR_LIMIT);
        frame(&mut ui, vec![egui::Event::Paste(query.clone())]);
        frame(&mut ui, vec![egui::Event::Text("X".into())]);
        assert_eq!(ui.app.query, query);
        assert_eq!(
            ui.app.visible_ids(),
            vec![ui.app.model.entries[0].record.id]
        );
        assert_no_writes(&mut ui, &commits, &original, token);
    }
}

fn edit_key(ui: &mut GroupUi, key: egui::Key, shift: bool) {
    send_key(
        ui,
        key,
        egui::Modifiers {
            shift,
            ..Default::default()
        },
    );
}

fn focus_edit_field(ui: &mut GroupUi, field: EditField) -> egui::Id {
    let point = ui.point(field.label()) + Vec2::new(0.0, 24.0);
    click(ui, point);
    let id = ui.ctx.memory(|memory| memory.focused()).unwrap();
    assert!(egui::text_edit::TextEditState::load(&ui.ctx, id).is_some());
    edit_key(ui, egui::Key::End, false);
    settle_undo(ui);
    id
}

fn edit_selection(ui: &GroupUi, id: egui::Id) -> egui::text::CCursorRange {
    egui::text_edit::TextEditState::load(&ui.ctx, id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap()
}

fn edit_input(paste: bool, text: &str) -> egui::Event {
    if paste {
        egui::Event::Paste(text.into())
    } else {
        egui::Event::Text(text.into())
    }
}

#[test]
fn partial_replacement_limits_typing_and_paste_and_saves_exactly_once() {
    for field in [EditField::Name, EditField::Description] {
        for paste in [false, true] {
            let before = "中".repeat(INPUT_CHAR_LIMIT);
            let (mut ui, commits) = ready_ui(&before, &before);
            let original = ui.current().clone();
            let token = ui.app.model.change_token();
            open_edit(&mut ui);
            let id = focus_edit_field(&mut ui, field);
            edit_key(&mut ui, egui::Key::ArrowLeft, true);
            settle_undo(&mut ui);
            let selection = edit_selection(&ui, id);
            assert_eq!(selection.primary.index.0, INPUT_CHAR_LIMIT - 1);
            assert_eq!(selection.secondary.index.0, INPUT_CHAR_LIMIT);

            // Replacing one selected character leaves room for one new character.
            frame(&mut ui, vec![edit_input(paste, "🧪X")]);
            frame(&mut ui, vec![egui::Event::Text("Y".into())]);
            let corrected = format!("{}🧪", "中".repeat(INPUT_CHAR_LIMIT - 1));
            assert_eq!(corrected.chars().count(), INPUT_CHAR_LIMIT);
            assert_eq!(field.value(&ui), corrected, "{field:?}, paste={paste}");
            assert_eq!(edit_selection(&ui, id).primary.index.0, INPUT_CHAR_LIMIT);
            assert_eq!(edit_selection(&ui, id).secondary.index.0, INPUT_CHAR_LIMIT);
            settle_undo(&mut ui);
            command(&mut ui, egui::Key::Z);
            assert_eq!(
                field.value(&ui),
                before,
                "{field:?} partial replacement undo"
            );
            command(&mut ui, egui::Key::Y);
            assert_eq!(
                field.value(&ui),
                corrected,
                "{field:?} partial replacement redo"
            );
            assert_no_writes(&mut ui, &commits, &original, token);

            click_label(&mut ui, "套用");
            assert!(ui.app.dialog.is_none());
            wait_runtime(&mut ui);
            let saved = ui.current();
            let mut expected = original.clone();
            expected.revision += 1;
            match field {
                EditField::Name => expected.authenticators[0].name = corrected,
                EditField::Description => expected.authenticators[0].description = corrected,
            }
            assert_eq!(
                saved, &expected,
                "{field:?}, paste={paste}: saved wrong replacement"
            );
            assert_eq!(ui.app.model.snapshot(), expected);
            assert_eq!(commits.load(Ordering::Relaxed), 1);
            assert!(!ui.app.runtime.app.saving);
            assert!(!ui.app.runtime.app.has_pending());
        }
    }
}

#[test]
fn ime_empty_commit_then_undo_and_paste_keeps_event_order_and_input_limit() {
    for field in [EditField::Name, EditField::Description] {
        let (mut ui, commits) = ready_ui("原始名稱", "原始備註");
        let original = ui.current().clone();
        let token = ui.app.model.change_token();
        open_edit(&mut ui);
        focus_edit_field(&mut ui, field);
        command(&mut ui, egui::Key::A);
        frame(
            &mut ui,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "組字abc".into(),
                active_range_chars: None,
            })],
        );
        assert_eq!(field.value(&ui), "組字abc", "{field:?} selected preedit");
        settle_undo(&mut ui);
        assert_no_writes(&mut ui, &commits, &original, token);

        // Native Windows composition can remain active across idle frames.
        // Commit clears it, Undo restores the settled short preedit, and the
        // following paste therefore uses the ordinary 128-scalar input cap.
        let modifiers = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
        frame(
            &mut ui,
            vec![
                egui::Event::Ime(egui::ImeEvent::Commit(String::new())),
                key_event(egui::Key::Z, true, modifiers),
                egui::Event::Paste("X".repeat(INPUT_CHAR_LIMIT + 1)),
            ],
        );
        assert_eq!(
            field.value(&ui),
            "X".repeat(INPUT_CHAR_LIMIT),
            "{field:?}: empty native IME commit must precede Undo and paste"
        );
        frame(&mut ui, vec![key_event(egui::Key::Z, false, modifiers)]);
        edit_key(&mut ui, egui::Key::Backspace, false);
        frame(
            &mut ui,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "拼音".into(),
                active_range_chars: None,
            })],
        );
        let prefix = "X".repeat(INPUT_CHAR_LIMIT - 1);
        assert_eq!(field.value(&ui), format!("{prefix}拼"));
        frame(
            &mut ui,
            vec![egui::Event::Ime(egui::ImeEvent::Commit("組字".into()))],
        );
        assert_eq!(field.value(&ui), format!("{prefix}組"));
        assert_no_writes(&mut ui, &commits, &original, token);
        click_label(&mut ui, "×");
        assert!(ui.app.dialog.is_none());
        assert_no_writes(&mut ui, &commits, &original, token);
    }
}
