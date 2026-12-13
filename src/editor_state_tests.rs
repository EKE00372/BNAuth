use super::*;

use crate::test_support::key_event;
use egui::text_edit::TextEditState;

const FIRST_SECRET: &str = "3132333435363738393031323334353637383930";
const SECOND_SECRET: &str = "3132333435363738393031323334353637383931";

#[derive(Clone, Copy, Debug)]
enum ImportField {
    Name,
    Description,
    Alias,
    Secret,
    Serial,
    Restore,
}

impl ImportField {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "名稱 *",
            Self::Description => "備註",
            Self::Alias => "別名",
            Self::Secret => "密鑰 *",
            Self::Serial => "序號",
            Self::Restore => "還原碼",
        }
    }

    fn value(self, ui: &GroupUi) -> &str {
        let form = ui.import();
        match self {
            Self::Name => &form.fields.name,
            Self::Description => &form.fields.description,
            Self::Alias => &form.fields.alias,
            Self::Secret => &form.secret,
            Self::Serial => &form.serial,
            Self::Restore => &form.restore,
        }
    }
}

fn open_fresh_import(ui: &mut GroupUi) {
    // Exercise the production import entry point, including its session boundary.
    ui.app.edit(&ui.ctx, None);
    ui.advance(4);
    assert!(ui.import().fields.name.is_empty());
    assert!(ui.import().secret.is_empty());
    assert!(ui.import().fields.alias.is_empty());
}

pub(super) fn import_ui() -> GroupUi {
    let mut ui = GroupUi::new();
    ui.use_memory_vault(bnauth_core::VaultSnapshot::new_empty());
    open_fresh_import(&mut ui);
    ui
}

pub(super) fn focus(ui: &mut GroupUi, label: &str) -> egui::Id {
    // Use the real editor one row below its painted label.
    let point = ui.point(label) + Vec2::new(0.0, 24.0);
    ui.click(point);
    let id = ui
        .ctx
        .memory(|memory| memory.focused())
        .unwrap_or_else(|| panic!("{label} editor was not focused"));
    assert!(TextEditState::load(&ui.ctx, id).is_some());
    // Keep subsequent undo assertions about text edits rather than a click's
    // cursor-only change; each completed edit below leaves the cursor at End.
    ui.key(egui::Key::End);
    id
}

pub(super) fn command(ui: &mut GroupUi, key: egui::Key) {
    let modifiers = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    for pressed in [true, false] {
        ui.frame(vec![key_event(key, pressed, modifiers)]);
    }
}

pub(super) fn settle_undo(ui: &mut GroupUi) {
    // Advance egui's logical clock past its one-second stable undo interval.
    // No wall-clock sleeps or fabricated undo records are needed.
    ui.frame(Vec::new());
    ui.time += 1.1;
    ui.frame(Vec::new());
}

fn replace_field(ui: &mut GroupUi, field: ImportField, value: &str) {
    focus(ui, field.label());
    command(ui, egui::Key::A);
    ui.type_text(value);
    assert_eq!(field.value(ui), value, "wrong editor for {field:?}");
    settle_undo(ui);
}

pub(super) fn cursor_indices(ui: &GroupUi, id: egui::Id) -> (usize, usize) {
    let range = TextEditState::load(&ui.ctx, id)
        .expect("Expected stored editor state")
        .cursor
        .char_range()
        .expect("Expected a stored selection");
    (range.primary.index.0, range.secondary.index.0)
}

const UNDO_EDITS: [(ImportField, &str, &str); 3] = [
    (
        ImportField::Name,
        "Original draft name",
        "Changed draft name",
    ),
    (ImportField::Alias, "別名-A", "別名-B"),
    (ImportField::Secret, FIRST_SECRET, SECOND_SECRET),
];

fn prepare_undoable_draft(ui: &mut GroupUi) {
    for (field, original, changed) in UNDO_EDITS {
        replace_field(ui, field, original);
        replace_field(ui, field, changed);
    }
}

#[test]
fn fresh_import_after_actual_close_cannot_undo_canceled_name_or_secret() {
    let mut ui = import_ui();
    prepare_undoable_draft(&mut ui);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());

    open_fresh_import(&mut ui);
    for (field, _, _) in UNDO_EDITS {
        focus(&mut ui, field.label());
        // Repeated undo/redo must also remain within the new empty session.
        for key in [egui::Key::Z, egui::Key::Z, egui::Key::Y] {
            command(&mut ui, key);
            assert!(
                field.value(&ui).is_empty(),
                "{field:?} restored canceled draft data after {key:?}"
            );
        }
    }
    assert!(ui.current().authenticators.is_empty());
    assert!(!ui.app.runtime.app.saving);
}

#[test]
fn same_import_draft_keeps_name_and_secret_undo_after_inline_preview() {
    let mut ui = import_ui();
    prepare_undoable_draft(&mut ui);
    ui.click(ui.point("預覽匯入"));
    assert!(ui.import().preview.is_some());
    for (field, original, changed) in UNDO_EDITS {
        assert_eq!(field.value(&ui), changed);
        focus(&mut ui, field.label());
        assert!(ui.import().preview.is_some());
        command(&mut ui, egui::Key::Z);
        assert_eq!(field.value(&ui), original);
        assert_eq!(
            ui.import().preview.is_some(),
            !matches!(field, ImportField::Secret)
        );
    }
    assert!(!ui.app.runtime.app.saving);
    assert!(ui.current().authenticators.is_empty());
}

#[test]
fn repeated_import_sessions_reuse_editor_ids_and_release_stored_states() {
    let mut ui = import_ui();
    let fields = [
        ImportField::Name,
        ImportField::Description,
        ImportField::Alias,
        ImportField::Secret,
        ImportField::Serial,
        ImportField::Restore,
    ];
    let ids = fields.map(|field| focus(&mut ui, field.label()));
    for (index, id) in ids.iter().enumerate() {
        assert!(
            !ids[..index].contains(id),
            "shared editor ID for {:?}",
            fields[index]
        );
    }
    for session in 0..20 {
        replace_field(&mut ui, ImportField::Name, &format!("Canceled {session}"));
        replace_field(&mut ui, ImportField::Secret, FIRST_SECRET);
        ui.click(ui.point("×"));
        assert!(ui.app.dialog.is_none());
        for (field, id) in fields.into_iter().zip(ids) {
            assert!(
                TextEditState::load(&ui.ctx, id).is_none(),
                "closed session {session} retained {field:?} text or undo state"
            );
        }
        open_fresh_import(&mut ui);
        assert_eq!(
            fields.map(|field| focus(&mut ui, field.label())),
            ids,
            "editor IDs changed after session {session}"
        );
    }
}

#[test]
fn formatted_serial_keeps_paste_and_edit_undo_through_inline_preview() {
    let mut ui = import_ui();
    replace_field(&mut ui, ImportField::Name, "Serial undo draft");
    replace_field(&mut ui, ImportField::Secret, FIRST_SECRET);
    let id = focus(&mut ui, ImportField::Serial.label());
    ui.frame(vec![egui::Event::Paste("us140403118994".into())]);
    assert_eq!(ui.import().serial, "us140403118994");

    command(&mut ui, egui::Key::Z);
    assert!(
        ui.import().serial.is_empty(),
        "one undo must remove the paste"
    );
    command(&mut ui, egui::Key::Y);
    assert_eq!(ui.import().serial, "us140403118994");
    assert_eq!(cursor_indices(&ui, id), (14, 14));
    settle_undo(&mut ui);

    ui.key(egui::Key::Backspace);
    ui.type_text("5");
    settle_undo(&mut ui);
    assert_eq!(ui.import().serial, "us140403118995");
    ui.click(ui.point("預覽匯入"));
    assert!(ui.import().preview.is_some());
    assert_eq!(ui.import().serial, "US-1404-0311-8995");
    let id = focus(&mut ui, ImportField::Serial.label());
    command(&mut ui, egui::Key::Z);
    assert_eq!(ui.import().serial, "us140403118995");
    assert!(ui.import().preview.is_none());
    command(&mut ui, egui::Key::Y);
    assert_eq!(ui.import().serial, "US-1404-0311-8995");
    assert_eq!(cursor_indices(&ui, id), (17, 17));
}
