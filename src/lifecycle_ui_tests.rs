use super::*;
use crate::test_support::{add_entry, add_group, click_events, key_event, sample};
use bnauth_core::VaultSnapshot;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

const CLOCK_DEVIATION_NOTICE: &str = "E13：時間偏差過大，請重新校時";
const NORMAL_SIZE: Vec2 = Vec2::new(
    crate::runtime::DEFAULT_WINDOW_WIDTH as f32,
    crate::runtime::DEFAULT_WINDOW_HEIGHT as f32,
);

fn ready_ui() -> GroupUi {
    let mut ui = GroupUi::new();
    let vault = VaultSnapshot::new_empty();
    ui.use_memory_vault(vault);
    ui.app.dialog = None;
    for _ in 0..3 {
        visible_frame(&mut ui, NORMAL_SIZE, false);
    }
    ui
}

fn ready_ui_with_authenticator() -> GroupUi {
    ready_ui_with_named_authenticator("既有人工驗證器")
}

fn ready_ui_with_named_authenticator(name: &str) -> GroupUi {
    ready_ui_with_authenticator_details(name, "")
}

fn ready_ui_with_authenticator_details(name: &str, description: &str) -> GroupUi {
    let mut ui = ready_ui();
    let mut vault = ui.current().clone();
    add_entry(
        &mut vault,
        0,
        name,
        description,
        "1111111111111111111111111111111111111111",
    );
    ui.use_memory_vault(vault);
    for _ in 0..3 {
        visible_frame(&mut ui, NORMAL_SIZE, false);
    }
    ui
}

pub(super) fn viewport_input(
    ui: &mut GroupUi,
    size: Vec2,
    minimized: bool,
    occluded: bool,
    closing: bool,
) -> egui::RawInput {
    let mut input = ui.input(size, Vec::new());
    let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    viewport.native_pixels_per_point = Some(1.0);
    viewport.maximized = Some(false);
    viewport.minimized = Some(minimized);
    viewport.occluded = Some(occluded);
    let origin = if minimized {
        Pos2::new(-32_000.0, -32_000.0)
    } else {
        Pos2::new(100.0, 60.0)
    };
    viewport.outer_rect = Some(Rect::from_min_size(origin, size));
    viewport.inner_rect = viewport.outer_rect;
    if closing {
        viewport.events.push(egui::ViewportEvent::Close);
    }
    input
}

/// Follow eframe's visible-frame order, including logic before painting.
fn visible_frame(ui: &mut GroupUi, size: Vec2, closing: bool) -> Vec<egui::ViewportCommand> {
    visible_frame_at(ui, size, Pos2::new(100.0, 60.0), 1.0, closing)
}

pub(super) fn interactive_frame(ui: &mut GroupUi, events: Vec<egui::Event>) {
    let mut input = viewport_input(ui, NORMAL_SIZE, false, false, false);
    input.events = events;
    ui.app_frame(input);
}

fn advance_visible(ui: &mut GroupUi, frames: usize) {
    for _ in 0..frames {
        interactive_frame(ui, Vec::new());
    }
}

pub(super) fn click_visible(ui: &mut GroupUi, point: Pos2) {
    for pressed in [true, false] {
        interactive_frame(
            ui,
            click_events(point, egui::PointerButton::Primary, pressed),
        );
    }
    interactive_frame(ui, Vec::new());
}

pub(super) fn click_label(ui: &mut GroupUi, label: &str) {
    let point = ui.point(label);
    click_visible(ui, point);
}

fn hover_submenu(ui: &mut GroupUi, action: &str) {
    let point = ui.point(action);
    for _ in 0..10 {
        interactive_frame(ui, vec![egui::Event::PointerMoved(point)]);
    }
}

fn replace_visible_text(ui: &mut GroupUi, current: &str, replacement: &str) {
    let point = *ui.points(current).last().unwrap();
    click_visible(ui, point);
    let modifiers = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    interactive_frame(
        ui,
        vec![
            key_event(egui::Key::A, true, modifiers),
            egui::Event::Text(replacement.into()),
        ],
    );
}

#[test]
fn limit_length_notes_survive_preview_details_and_unchanged_edit_without_writes() {
    fn contains_text(shape: &egui::Shape, text: &str) -> bool {
        match shape {
            egui::Shape::Text(shape) => shape.galley.text() == text,
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, text)),
            _ => false,
        }
    }

    for note in [
        "戰網帳號\tLatin e\u{301} 👩\u{200d}💻 🇹🇼\r\n第二行。\n"
            .chars()
            .cycle()
            .take(bnauth_core::MAX_ENTRY_CHARS)
            .collect::<String>(),
        "𠀋".repeat(bnauth_core::MAX_ENTRY_CHARS),
    ] {
        let mut ui = ready_ui_with_authenticator_details("長備註帳號", &note);
        let gate = gated_repository(&mut ui, 0);
        gate.release();
        let original = ui.current().clone();
        let id = ui.app.model.entries[0].record.id;
        let token = ui.app.model.change_token();
        assert_eq!(original.authenticators[0].description, note);
        assert_eq!(ui.app.model.entries[0].record.description, note);
        let preview = note.replace(['\r', '\n', '\t'], " ");
        assert!(
            ui.shapes
                .iter()
                .any(|shape| contains_text(&shape.shape, &preview))
        );

        ui.app.dialog = Some(Dialog::details(&ui.app.model, &ui.app.model.entries[0]));
        advance_visible(&mut ui, 4);
        assert!(!ui.points("驗證器資料").is_empty());
        // Inspect the actual label's complete layout source. Most of this long
        // label is outside the viewport, so its center need not be visible.
        assert!(
            ui.shapes
                .iter()
                .any(|shape| contains_text(&shape.shape, &note))
        );
        click_label(&mut ui, "×");
        assert!(ui.app.dialog.is_none());

        ui.app.edit(&ui.ctx, Some(id));
        advance_visible(&mut ui, 4);
        match ui.app.dialog.as_ref() {
            Some(Dialog::Edit {
                fields: EntryFields {
                    name, description, ..
                },
                ..
            }) => {
                assert_eq!(name, &original.authenticators[0].name);
                assert_eq!(description, &note);
            }
            _ => panic!("Expected the original complete edit form"),
        }
        click_label(&mut ui, "套用");
        assert!(ui.app.dialog.is_none());

        let physical_size = Vec2::new(1200.0, 1800.0);
        let physical_origin = Pos2::new(100.0, 60.0);
        for (native_dpi, zoom) in [(1.0, 1.5), (2.0, 1.25), (1.0, 1.0)] {
            ui.ctx.set_zoom_factor(zoom);
            for _ in 0..4 {
                physical_frame(&mut ui, physical_size, physical_origin, native_dpi);
            }
            assert_eq!(gate.commits(), 0);
            assert_eq!(ui.app.model.change_token(), token);
            assert_eq!(ui.app.model.snapshot(), original);
            assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
            assert_eq!(ui.app.model.entries[0].record.description, note);
            assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
        }
        let json = bnauth_adapters::native::encode(&ui.app.model.snapshot()).unwrap();
        assert_eq!(bnauth_adapters::native::decode(&json).unwrap(), original);
    }
}

#[test]
fn unchanged_edit_skips_writing_and_failed_renames_keep_the_row_until_retry_or_discard() {
    for name in [
        "既有人工驗證器",
        "  帳號",
        "帳號  ",
        "  帳號  ",
        "\u{3000}帳號\u{3000}",
    ] {
        // The normal import path preserves these valid names; do not patch rows
        // directly to manufacture a state that users cannot create.
        let mut ui = ready_ui_with_named_authenticator(name);
        let gate = gated_repository(&mut ui, 0);
        gate.release();
        let original = ui.current().clone();
        assert_eq!(original.authenticators[0].name, name);
        let id = ui.app.model.entries[0].record.id;
        let token = ui.app.model.change_token();
        for _ in 0..2 {
            ui.app.edit(&ui.ctx, Some(id));
            advance_visible(&mut ui, 4);
            click_label(&mut ui, "套用");
            assert!(ui.app.dialog.is_none());
            assert!(ui.app.notifications.visible(Instant::now()).is_empty());
            assert_eq!(gate.commits(), 0, "{name:?}");
            assert_eq!(ui.app.model.change_token(), token, "{name:?}");
            assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
            // Includes the exact name, revision and every other field.
            assert_eq!(ui.app.model.snapshot(), original);
            assert!(!ui.app.runtime.app.saving);
            assert!(!ui.app.runtime.app.has_pending());
        }
    }

    for retry in [false, true] {
        let mut ui = ready_ui_with_authenticator();
        let id = ui.app.model.entries[0].record.id;
        let token = ui.app.model.change_token();
        let gate = gated_repository(&mut ui, 1);
        let original = ui.current().clone();
        ui.app.query = original.authenticators[0].name.clone();
        ui.app.selected.insert(id);
        ui.app.edit(&ui.ctx, Some(id));
        advance_visible(&mut ui, 4);
        replace_visible_text(
            &mut ui,
            &original.authenticators[0].name,
            " 實際修改的名稱  ",
        );
        click_label(&mut ui, "套用");
        assert!(ui.app.runtime.app.saving);
        assert_eq!(ui.app.model.entries[0].record, original.authenticators[0]);
        assert_eq!(ui.app.model.change_token(), token);
        gate.release();
        wait_hidden(&mut ui, false);
        assert!(ui.app.runtime.app.has_pending());
        assert_eq!(ui.app.model.entries[0].record, original.authenticators[0]);
        assert_eq!(ui.app.model.change_token(), token);
        assert!(ui.app.selected.contains(&id));
        assert_eq!(gate.commits(), 1);
        advance_visible(&mut ui, 3);
        let retry_button = ui.point("重試");
        let discard_button = ui.point("放棄");
        assert!(retry_button.x < discard_button.x);
        assert!((retry_button.y - discard_button.y).abs() < 1.0);
        assert!(discard_button.x > NORMAL_SIZE.x / 2.0);
        let action = if retry { retry_button } else { discard_button };
        click_visible(&mut ui, action);
        wait_hidden(&mut ui, false);
        assert!(!ui.app.runtime.app.has_pending());
        if retry {
            assert_eq!(gate.commits(), 2);
            let saved = ui.current();
            assert_eq!(saved.revision, original.revision + 1);
            assert_eq!(saved.authenticators[0].name, " 實際修改的名稱  ");
            assert_eq!(ui.app.model.entries[0].record, saved.authenticators[0]);
            assert!(ui.app.visible_ids().is_empty());
            assert!(!ui.app.selected.contains(&id));
        } else {
            assert_eq!(gate.commits(), 1);
            assert_eq!(ui.app.model.change_token(), token);
            assert_eq!(ui.saved_vault(), &original);
            assert_eq!(ui.app.visible_ids(), vec![id]);
            assert!(ui.app.selected.contains(&id));
        }
    }
}

#[test]
fn notes_only_edit_preserves_the_exact_imported_name_and_saves_once() {
    for name in [
        "帳號",
        "  帳號",
        "帳號  ",
        "  帳號  ",
        "\u{3000}帳號\u{3000}",
    ] {
        let mut ui = ready_ui_with_authenticator_details(name, "原始備註");
        let gate = gated_repository(&mut ui, 0);
        let original = ui.current().clone();
        let id = ui.app.model.entries[0].record.id;
        ui.app.edit(&ui.ctx, Some(id));
        advance_visible(&mut ui, 4);
        replace_visible_text(&mut ui, "原始備註", "只修改備註");
        click_label(&mut ui, "套用");
        assert_eq!(ui.app.model.entries[0].record.description, "原始備註");
        gate.release();
        wait_hidden(&mut ui, false);
        assert!(ui.app.dialog.is_none());
        assert_eq!(gate.commits(), 1);
        let saved = ui.current().clone();
        assert_eq!(saved.revision, original.revision + 1);
        let mut expected = original.authenticators[0].clone();
        expected.description = "只修改備註".into();
        assert_eq!(saved.authenticators[0], expected, "{name:?}");
        assert_eq!(ui.app.model.entries[0].record, expected);
        let json = bnauth_adapters::native::encode(&saved).unwrap();
        assert_eq!(bnauth_adapters::native::decode(&json).unwrap(), saved);

        // Reopening and applying this form unchanged must not submit again.
        ui.app.edit(&ui.ctx, Some(id));
        advance_visible(&mut ui, 4);
        click_label(&mut ui, "套用");
        assert!(ui.app.dialog.is_none());
        assert_eq!(gate.commits(), 1);
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&saved));
        assert!(!ui.app.runtime.app.has_pending());
    }
}

#[test]
fn batch_move_offers_only_groups_that_will_receive_records_and_saves_once() {
    let mut ui = ready_ui_with_authenticator();
    let mut vault = ui.current().clone();
    let source = vault.group_memberships[0].group_id;
    ui.app.selected.insert(ui.app.model.entries[0].record.id);
    interactive_frame(&mut ui, Vec::new());
    click_label(&mut ui, "移動");
    assert!(!egui::Popup::is_any_open(&ui.ctx));

    let target = add_group(&mut vault, "移動目標");
    for mixed in [false, true] {
        let mut vault = vault.clone();
        let mut second = vault.authenticators[0].clone();
        second.id = uuid::Uuid::new_v4();
        second.secret = bnauth_core::Secret::from_bytes([2; 20]);
        let second_id = second.id;
        vault.append_authenticator(second, source, 1);
        if mixed {
            let shared = add_group(&mut vault, "已含部分成員");
            vault.group_memberships.push(bnauth_core::GroupMembership {
                group_id: shared,
                authenticator_id: second_id,
                sort_order: 0,
            });
        }
        ui.use_memory_vault(vault.clone());
        let fail_first_move = !mixed;
        let gate = gated_repository(&mut ui, usize::from(fail_first_move));
        gate.release();
        ui.app.query.clear();
        let selected: BTreeSet<_> = ui
            .app
            .model
            .entries
            .iter()
            .map(|entry| entry.record.id)
            .collect();
        ui.app.selected = selected.clone();
        let original_order = ui.app.model.filtered(ui.app.model.groups[0].id, "", false);
        advance_visible(&mut ui, 4);
        click_label(&mut ui, "移動");
        assert!(ui.points("預設    2").is_empty());
        assert!(ui.points("已含部分成員    1").is_empty());
        let target_item = ui.point("移動目標    0");
        assert_eq!(gate.commits(), 0);
        click_visible(&mut ui, target_item);
        wait_hidden(&mut ui, false);
        if fail_first_move {
            assert!(ui.app.runtime.app.has_pending());
            assert_eq!(ui.app.selected, selected);
            advance_visible(&mut ui, 3);
            click_label(&mut ui, "放棄");
            advance_visible(&mut ui, 3);
            assert!(!ui.app.runtime.app.has_pending());
            assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&vault));
            assert_eq!(ui.app.selected, selected);
            let model = &ui.app.model;
            assert_eq!(
                model.filtered(model.groups[0].id, "", false),
                original_order
            );
            assert_eq!(model.group_count(model.groups[0].id), 2);
            assert_eq!(model.group_count(model.groups[1].id), 0);
            assert_eq!(gate.commits(), 1);

            click_label(&mut ui, "移動");
            click_label(&mut ui, "移動目標    0");
            wait_hidden(&mut ui, false);
        }
        assert_eq!(gate.commits(), 1 + usize::from(fail_first_move));
        assert!(ui.app.selected.is_empty());
        let saved = ui.saved_vault();
        assert_eq!(saved.revision, vault.revision + 1);
        let mut expected_links = vault.group_memberships.clone();
        for link in expected_links
            .iter_mut()
            .filter(|link| link.group_id == source)
        {
            link.group_id = target;
        }
        assert_eq!(saved.group_memberships, expected_links);
        assert_eq!(saved.authenticators, vault.authenticators);
        saved.validate().unwrap();
    }
}

#[test]
fn row_copy_menu_saves_one_link_and_keeps_the_source() {
    let mut ui = ready_ui_with_authenticator_details("要複製的驗證器", "備註\n第二行");
    let mut vault = ui.current().clone();
    let target = add_group(&mut vault, "複製目標");
    let record = &mut vault.authenticators[0];
    record.serial = Some("US123456789012".into());
    record.restore_code = Some("AB12CD34EF".into());
    let before = record.clone();
    let mut existing = before.clone();
    existing.id = uuid::Uuid::new_v4();
    existing.secret = bnauth_core::Secret::from_bytes([3; 20]);
    existing.name = "目標組既有紀錄".into();
    vault.append_authenticator(existing.clone(), target, 0);
    ui.use_memory_vault(vault);
    ui.app.query.clear();
    let gate = gated_repository(&mut ui, 1);
    gate.release();
    advance_visible(&mut ui, 4);
    let more = Pos2::new(NORMAL_SIZE.x - 36.0, ui.point("要複製的驗證器").y + 29.0);
    click_visible(&mut ui, more);
    assert!(ui.points("從分組移除").is_empty());
    for action in ["移動至分組", "複製到分組"] {
        hover_submenu(&mut ui, action);
        assert!(ui.points("預設    1").is_empty());
        assert!(!ui.points("複製目標    1").is_empty());
    }
    click_label(&mut ui, "複製目標    1");
    wait_runtime(&mut ui);
    assert!(ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.model.entries.len(), 2);
    assert_eq!(ui.app.model.group_count(target), 1);
    assert_eq!(ui.app.visible_ids(), vec![before.id]);
    ui.app.runtime.retry_pending_save().unwrap();
    wait_runtime(&mut ui);
    assert_eq!(gate.commits(), 2);
    assert_eq!(ui.app.model.group_count(target), 2);
    assert_eq!(ui.app.visible_ids(), vec![before.id]);
    ui.app.query = "要複製".into();
    assert_eq!(ui.app.visible_ids(), vec![before.id]);
    let saved = ui.saved_vault();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.authenticators.len(), 2);
    assert_eq!(saved.authenticators[0], before);
    assert_eq!(saved.authenticators[1], existing);
    assert_eq!(saved.group_memberships.len(), 3);
    assert_eq!(saved.group_memberships[0].group_id, saved.groups[0].id);
    assert_eq!(saved.group_memberships[0].authenticator_id, before.id);
    assert_eq!(saved.group_memberships[1].authenticator_id, existing.id);
    assert_eq!(
        saved.group_memberships[2],
        bnauth_core::GroupMembership {
            group_id: target,
            authenticator_id: before.id,
            sort_order: 1
        }
    );
    assert_eq!(ui.app.group, saved.groups[0].id);
    assert_eq!(ui.app.runtime.sync_requests, 0);
}

#[test]
fn unchanged_loaded_group_rename_never_saves_on_close_or_focus_loss() {
    for name in [
        "分組",
        "  分組",
        "分組  ",
        "  分組  ",
        "\u{3000}分組\u{3000}",
    ] {
        for close in [true, false] {
            let mut ui = ready_ui();
            ui.size = NORMAL_SIZE;
            let mut vault = ui.current().clone();
            add_group(&mut vault, name);
            // Exercise the supported readable-file boundary, with no patched UI rows.
            let json = bnauth_adapters::native::encode(&vault).unwrap();
            let original = bnauth_adapters::native::decode(&json).unwrap();
            ui.use_memory_vault(original.clone());
            let gate = gated_repository(&mut ui, 0);
            gate.release();
            let id = ui.app.model.groups[1].id;
            let token = ui.app.model.change_token();
            ui.open(Dialog::groups(&ui.app.model));
            ui.edit_group(id);
            advance_visible(&mut ui, 3);
            let point = if close {
                ui.point("×")
            } else {
                ui.group_point(original.groups[0].id)
            };
            click_visible(&mut ui, point);
            if !close {
                click_label(&mut ui, "輸入名稱後按 Enter 新增");
                interactive_frame(&mut ui, vec![egui::Event::Text("暫時新增".into())]);
                ui.key(egui::Key::Enter);
                let added = ui.group_draft().groups.last().unwrap().id;
                let delete = ui.action_point(added, "刪除");
                click_visible(&mut ui, delete);
                click_label(&mut ui, "套用");
            }
            assert_eq!(gate.commits(), 0, "{name:?}, close={close}");
            assert_eq!(ui.app.model.change_token(), token);
            assert_eq!(ui.app.model.snapshot(), original);
            assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
            assert!(!ui.app.runtime.app.has_pending());
            assert!(!ui.app.runtime.app.saving);

            // Keep the rename in the draft until Apply, including when it still has focus.
            ui.open(Dialog::groups(&ui.app.model));
            ui.edit_group(id);
            interactive_frame(&mut ui, vec![egui::Event::Text("實際修改的分組".into())]);
            assert_eq!(gate.commits(), 0);
            click_label(&mut ui, "套用");
            wait_hidden(&mut ui, false);
            assert_eq!(gate.commits(), 1);
            let saved = ui.current();
            assert_eq!(saved.groups[1].name, "實際修改的分組");
            assert_eq!(saved.revision, original.revision + 1);
        }
    }
}

#[test]
fn delete_confirmation_is_read_only_until_confirm_and_saves_the_selected_batch_once() {
    let mut ui = ready_ui();
    let vault = list_vault(1_000);
    ui.use_memory_vault(vault.clone());
    ui.app.query = "row 0".into();
    let matches = ui.app.visible_ids();
    let gate = gated_repository(&mut ui, 1);
    gate.release();
    let ids: BTreeSet<_> = vault.authenticators[..100].iter().map(|e| e.id).collect();
    let token = ui.app.model.change_token();
    interactive_frame(&mut ui, Vec::new());
    assert_eq!(gate.commits(), 0);
    for attempt in 0..3 {
        let commits = gate.commits();
        ui.app.selected = ids.clone();
        advance_visible(&mut ui, 3);
        click_label(&mut ui, "刪除");
        advance_visible(&mut ui, 4);
        assert!(matches!(ui.app.dialog, Some(Dialog::Delete(_))));
        assert_eq!(gate.commits(), commits);
        assert_eq!(ui.app.model.change_token(), token);
        assert_eq!(ui.app.model.snapshot(), vault);
        assert!(!ui.app.runtime.app.has_pending());
        let dialog = ui.dialog_content_rect();
        let action = ui
            .points(if attempt == 0 { "×" } else { "確認" })
            .into_iter()
            .find(|point| dialog.contains(*point))
            .expect("Expected the delete dialog action");
        click_visible(&mut ui, action);
        assert!(ui.app.dialog.is_none());
        if attempt == 0 {
            assert_eq!(gate.commits(), 0);
            assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&vault));
        } else if attempt == 1 {
            wait_hidden(&mut ui, false);
            assert!(ui.app.runtime.app.has_pending());
            ui.app.discard_unsaved_changes();
            assert_eq!(ui.app.model.change_token(), token);
            assert_eq!(ui.app.selected, ids);
            assert_eq!(ui.app.visible_ids(), matches);
            assert_eq!(gate.commits(), 1);
        }
    }
    wait_hidden(&mut ui, false);
    assert_eq!(gate.commits(), 2);
    assert!(ui.app.selected.is_empty());
    assert_eq!(ui.app.visible_ids(), matches[100..]);
    let saved = ui.saved_vault();
    assert_eq!(saved.revision, vault.revision + 1);
    assert!(saved.authenticators.iter().eq(&vault.authenticators[100..]));
    assert_eq!(saved.groups, vault.groups);
    saved.validate().unwrap();

    ui.app.query = "row 01".into();
    interactive_frame(&mut ui, Vec::new());
    click_label(&mut ui, "全選");
    assert_eq!(ui.app.selected.len(), 100);
    click_label(&mut ui, "刪除");
    click_label(&mut ui, "確認");
    wait_hidden(&mut ui, false);
    assert!(ui.app.visible_ids().is_empty());
    assert!(ui.app.selected.is_empty());
    let saved = ui.saved_vault();
    saved.validate().unwrap();
    let reordered = ui.app.model.filtered(vault.groups[0].id, "", true);
    let visible: Vec<_> = reordered
        .iter()
        .map(|&id| ui.app.model.entry(id).unwrap().record.id)
        .collect();
    assert_eq!(
        visible,
        vault
            .authenticators
            .iter()
            .skip(200)
            .map(|v| v.id)
            .collect::<Vec<_>>()
    );
    assert_eq!(gate.commits(), 3);
}

fn visible_frame_at(
    ui: &mut GroupUi,
    size: Vec2,
    origin: Pos2,
    native_dpi: f32,
    closing: bool,
) -> Vec<egui::ViewportCommand> {
    ui.size = size;
    let mut input = viewport_input(ui, size, false, false, closing);
    let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    viewport.native_pixels_per_point = Some(native_dpi);
    viewport.outer_rect = Some(Rect::from_min_size(origin, size));
    viewport.inner_rect = viewport.outer_rect;
    ui.app_frame(input)
        .viewport_output
        .remove(&egui::ViewportId::ROOT)
        .unwrap()
        .commands
}

/// Supply native pixel coordinates using the same conversion as egui-winit.
/// The first input after set_zoom_factor still uses the previous GUI zoom.
fn physical_frame(ui: &mut GroupUi, physical_size: Vec2, physical_origin: Pos2, native_dpi: f32) {
    let pixels_per_point = native_dpi * ui.ctx.zoom_factor();
    let size = physical_size / pixels_per_point;
    let origin = physical_origin / pixels_per_point;
    visible_frame_at(ui, size, origin, native_dpi, false);
}

fn hidden_frame(ui: &mut GroupUi, minimized: bool, closing: bool) -> Vec<egui::ViewportCommand> {
    let size = ui.size;
    let input = viewport_input(ui, size, minimized, !minimized, closing);
    let ctx = ui.ctx.clone();
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_logic(&input, |ctx| {
        eframe::App::logic(&mut ui.app, ctx, &mut frame);
    });
    output
        .viewport_commands
        .remove(&egui::ViewportId::ROOT)
        .unwrap_or_default()
}

fn wait_hidden(ui: &mut GroupUi, minimized: bool) -> Vec<egui::ViewportCommand> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut commands = Vec::new();
    loop {
        commands.extend(hidden_frame(ui, minimized, false));
        let app = &ui.app.runtime.app;
        if app.phase != bnauth_app::Phase::Loading && !app.saving && !app.cleaning {
            return commands;
        }
        assert!(Instant::now() < deadline, "hidden worker did not finish");
        std::thread::yield_now();
    }
}

#[derive(Default)]
struct SaveControl {
    released: AtomicBool,
    failures: AtomicUsize,
    candidates: Mutex<Vec<VaultSnapshot>>,
    state: Mutex<bnauth_app::RepositoryState>,
}

impl SaveControl {
    fn wait_for_release(&self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.released.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                return Err("人工保存閘門逾時".into());
            }
            std::thread::yield_now();
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum SaveMode {
    Normal,
    Unverified,
    DiscardResidue,
    RetryCleanup,
}

#[derive(Default)]
pub(super) struct SaveGate(Arc<SaveControl>);

impl SaveGate {
    pub(super) fn release(&self) {
        self.0.released.store(true, Ordering::Release);
    }

    pub(super) fn fail_next(&self, count: usize) {
        self.0.failures.store(count, Ordering::SeqCst);
    }

    pub(super) fn candidates(&self) -> MutexGuard<'_, Vec<VaultSnapshot>> {
        self.0.candidates.lock().unwrap()
    }

    pub(super) fn commits(&self) -> usize {
        self.candidates().len()
    }

    pub(super) fn state(&self) -> MutexGuard<'_, bnauth_app::RepositoryState> {
        self.0.state.lock().unwrap()
    }

    pub(super) fn start(
        &self,
        mode: SaveMode,
        load: impl Fn() -> Result<Option<VaultSnapshot>, String> + Send + 'static,
    ) -> bnauth_app::Application {
        let control = self.0.clone();
        bnauth_app::Application::start(Box::new(move || {
            Ok((Box::new(GatedRepository(control.clone(), mode)), load()?))
        }))
    }

    pub(super) fn load(&self, ui: &mut GroupUi, vault: Option<VaultSnapshot>) {
        ui.app.runtime.app = self.start(SaveMode::Normal, move || Ok(vault.clone()));
        wait_runtime(ui);
    }
}

impl Drop for SaveGate {
    fn drop(&mut self) {
        // A failed assertion must not leave Application::drop waiting for a gate.
        self.release();
    }
}

struct GatedRepository(Arc<SaveControl>, SaveMode);

impl bnauth_app::Repository for GatedRepository {
    fn state(&self) -> bnauth_app::RepositoryState {
        *self.0.state.lock().unwrap()
    }

    fn commit(&mut self, candidate: &VaultSnapshot) -> Result<bnauth_app::CommitOutcome, String> {
        self.0.candidates.lock().unwrap().push(candidate.clone());
        match self.1 {
            SaveMode::Unverified => {
                self.0.state.lock().unwrap().blocked = true;
                return Err(bnauth_core::ErrorCode::WriteFailed
                    .with_detail("無法讀回設定檔核對或恢復檔案保護。")
                    .to_string());
            }
            SaveMode::DiscardResidue | SaveMode::RetryCleanup => {
                self.0.state.lock().unwrap().cleanup_required = true;
                return Err("人工保存失敗，暫存檔需清理".into());
            }
            SaveMode::Normal => {}
        }
        self.0.wait_for_release()?;
        // Commits are serialized on the application worker.
        if self.0.failures.load(Ordering::SeqCst) > 0 {
            self.0.failures.fetch_sub(1, Ordering::SeqCst);
            return Err("人工延後保存失敗".into());
        }
        crate::test_support::saved_snapshot(candidate)
    }

    fn retry_cleanup(&mut self) -> Result<(), String> {
        assert!(
            matches!(self.1, SaveMode::RetryCleanup),
            "discard must preserve the files"
        );
        self.0.wait_for_release()?;
        self.defer_cleanup();
        Ok(())
    }

    fn defer_cleanup(&mut self) {
        self.0.state.lock().unwrap().cleanup_required = false;
    }
}

pub(super) fn repository_mode(ui: &mut GroupUi, mode: SaveMode) -> SaveGate {
    let vault = ui.current().clone();
    let gate = SaveGate::default();
    ui.app.runtime.app = gate.start(mode, move || Ok(Some(vault.clone())));
    drain_memory_app(&mut ui.app.runtime.app);
    gate
}

pub(super) fn gated_repository(ui: &mut GroupUi, failures: usize) -> SaveGate {
    let gate = repository_mode(ui, SaveMode::Normal);
    gate.fail_next(failures);
    gate
}

#[test]
fn crossflow_failed_save_without_residue_keeps_its_error_and_offers_no_cleanup() {
    let mut ui = ready_ui();
    let original = ui.current().clone();
    let gate = gated_repository(&mut ui, 1);
    ui.open(Dialog::groups(&ui.app.model));
    ui.click(ui.point("輸入名稱後按 Enter 新增"));
    ui.type_text("等待重試");
    ui.click(ui.point("套用"));
    gate.release();
    wait_hidden(&mut ui, true);
    ui.view = TestView::Saving;
    ui.advance(3);
    assert!(ui.app.runtime.app.has_pending());
    assert!(!ui.app.runtime.app.repository_state.needs_attention());
    assert!(!ui.points("人工延後保存失敗").is_empty());
    for _ in 0..3 {
        visible_frame(&mut ui, NORMAL_SIZE, false);
        let app = &ui.app.runtime.app;
        assert_eq!(app.error.as_deref(), Some("人工延後保存失敗"));
        assert!(app.has_pending() && !app.saving && !app.cleaning);
        assert_eq!(app.current.as_deref(), Some(&original));
        assert_eq!(ui.points("重試").len(), 1);
        assert_eq!(ui.points("放棄").len(), 1);
    }
    assert_eq!(gate.commits(), 1);
    assert_eq!(ui.app.model.groups.len(), 1);
    let draft = ui.app.runtime.app.pending_snapshot().unwrap();
    assert_eq!(draft.groups.last().unwrap().name, "等待重試");
    click_label(&mut ui, "重試");
    wait_hidden(&mut ui, true);
    assert_eq!(gate.commits(), 2);
    assert!(ui.app.runtime.pending_save.is_none());
    assert!(!ui.app.runtime.app.has_pending());
    let saved = ui.saved_vault();
    assert_eq!(saved.revision, original.revision + 1);
    assert_eq!(saved.groups.last().unwrap().name, "等待重試");
}

#[test]
fn crossflow_import_saves_once_and_failed_candidate_owns_its_retry() {
    for fail_commit in [false, true] {
        let mut ui = ready_ui_with_authenticator();
        let original = ui.current().clone();
        let gate = gated_repository(&mut ui, if fail_commit { 2 } else { 0 });
        ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
        ui.click(ui.point("預覽匯入"));
        let moved_to = Pos2::new(150.0, 90.0);
        // Moving the viewport cannot create an additional save.
        visible_frame_at(&mut ui, NORMAL_SIZE, moved_to, 1.0, false);
        ui.frame(Vec::new());
        ui.click(ui.point("確認"));
        assert!(ui.app.dialog.is_none());
        assert!(ui.app.runtime.app.saving && ui.app.runtime.app.has_pending());
        assert_eq!(ui.app.runtime.sync_requests, 0);
        gate.release();
        wait_hidden(&mut ui, true);
        if fail_commit {
            assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
            assert!(ui.app.runtime.app.has_pending());
            ui.view = TestView::Saving;
            ui.frame(Vec::new());
            ui.click(ui.point("重試"));
            wait_hidden(&mut ui, true);
            assert!(ui.app.runtime.app.has_pending());
            ui.frame(Vec::new());
            let token = ui.app.model.change_token();
            let cached = ui.first_code();
            ui.click(ui.point("放棄"));
            assert!(ui.app.runtime.pending_save.is_none());
            assert_eq!(ui.app.model.snapshot(), original);
            assert_eq!(ui.app.model.change_token(), token);
            assert_eq!(ui.first_code(), cached);
        } else {
            let saved = ui.saved_vault();
            assert_eq!(saved.revision, original.revision + 1);
            let mut existing = saved.authenticators.iter();
            let added = existing.next_back().unwrap();
            assert!(existing.eq(original.authenticators.iter()));
            assert_eq!(added.name, import_draft(ui.app.group).fields.name);
        }
        for _ in 0..3 {
            visible_frame_at(&mut ui, NORMAL_SIZE, moved_to, 1.0, false);
        }
        assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
        assert_eq!(ui.app.runtime.sync_requests, usize::from(!fail_commit));
        assert_eq!(gate.commits(), if fail_commit { 2 } else { 1 });
    }
}

#[test]
fn hidden_close_protects_failed_candidate_until_discard() {
    for minimized in [true, false] {
        let mut ui = ready_ui();
        let _gate = repository_mode(&mut ui, SaveMode::DiscardResidue);
        ui.submit_group("待保存分組");
        wait_hidden(&mut ui, minimized);
        let app = &ui.app.runtime.app;
        assert!(app.has_pending());
        assert!(app.repository_state.cleanup_required);
        assert!(app.error.is_some());

        let commands = hidden_frame(&mut ui, minimized, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        assert!(commands.contains(&egui::ViewportCommand::Focus));
        assert!(ui.app.runtime.close_requested);
        let commands = visible_frame(&mut ui, NORMAL_SIZE, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(!commands.contains(&egui::ViewportCommand::Close));

        ui.view = TestView::Saving;
        ui.frame(Vec::new());
        ui.click(ui.point("放棄"));
        assert!(ui.app.runtime.pending_save.is_none());
        let commands = hidden_frame(&mut ui, minimized, false);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert_eq!(ui.current().groups.len(), 1);
        let app = &ui.app.runtime.app;
        assert!(!app.has_pending());
        assert!(!app.repository_state.needs_attention());
        assert!(app.error.is_none());
        assert_eq!(app.current.as_deref().unwrap().revision, 0);
    }
}

#[test]
fn time_sync_waits_for_a_result_and_reports_failures_after_the_sender_exits() {
    for previously_synced in [false, true] {
        for error in [
            "E11：連線異常，請重試",
            "E12：HTTP 錯誤，服務回傳 HTTP 503。",
        ] {
            let mut ui = ready_ui_with_authenticator();
            if previously_synced {
                let saved = ui
                    .app
                    .model
                    .snapshot()
                    .with_battlenet_clock(Some(sample(0).record));
                ui.use_memory_vault(saved);
                ui.app.load_shared_clock();
            }
            let original = ui.current().clone();
            let last_success = &original.service_time_sync.battlenet;
            let gate = gated_repository(&mut ui, 0);
            gate.release();
            let sender = ui.start_manual_sync();

            // An in-flight request has no result yet; keep waiting without
            // changing the current clock or reporting an error.
            for _ in 0..3 {
                visible_frame(&mut ui, NORMAL_SIZE, false);
                assert!(ui.app.runtime.sync_rx.is_some());
                assert_eq!(ui.app.runtime.clock.last_success(), last_success.as_ref());
                assert!(ui.app.runtime.clock.last_error().is_none());
                assert_eq!(ui.app.notifications.visible(Instant::now()), ["正在校時"]);
            }

            // Match the production worker: send one Result, then exit. The
            // receive operation must preserve the Result's inner error.
            sender.send(Err(error.to_owned().into())).unwrap();
            drop(sender);
            visible_frame(&mut ui, NORMAL_SIZE, false);
            let runtime = &ui.app.runtime;
            assert!(runtime.sync_rx.is_none());
            assert_eq!(runtime.clock.is_synced(), previously_synced);
            assert_eq!(runtime.clock.last_success(), last_success.as_ref());
            assert_eq!(runtime.clock.last_error(), Some(error));
            let first_paint = Instant::now();
            assert_eq!(ui.app.notifications.visible(first_paint), [error]);
            assert!(
                ui.app
                    .notifications
                    .visible(first_paint + Duration::from_secs(5))
                    .is_empty()
            );
            for _ in 0..3 {
                visible_frame(&mut ui, NORMAL_SIZE, false);
                assert!(ui.app.notifications.visible(Instant::now()).is_empty());
            }
            let runtime = &ui.app.runtime;
            assert!(!runtime.app.saving && !runtime.app.cleaning && !runtime.app.has_pending());
            assert_eq!(runtime.sync_requests, 1);
            assert!(runtime.app.error.is_none());
            assert_eq!(runtime.app.current.as_deref(), Some(&original));
            assert_eq!(ui.app.model.snapshot(), original);
            assert_eq!(gate.commits(), 0);
        }
    }
}

#[test]
fn time_sync_success_is_saved_and_failed_rounds_keep_the_last_saved_calibration() {
    for (manual, rounds) in [
        (false, &[true][..]),
        (false, &[false][..]),
        (true, &[true, false, true][..]),
    ] {
        for hidden in [None, Some(true), Some(false)] {
            let mut ui = ready_ui_with_authenticator();
            let original = ui.current().clone();
            let gate = gated_repository(&mut ui, 0);
            gate.release();
            let mut expected_record = None;
            let mut successful_rounds = 0;
            for (round, &succeeds) in rounds.iter().enumerate() {
                let sender = if manual {
                    let sender = ui.start_manual_sync();
                    assert_eq!(ui.app.notifications.visible(Instant::now()), ["正在校時"]);
                    sender
                } else {
                    let (sender, receiver) = std::sync::mpsc::channel();
                    ui.app.runtime.sync_rx = Some(receiver);
                    sender
                };
                let result = if succeeds {
                    successful_rounds += 1;
                    let sample = sample(successful_rounds as i64 * 100);
                    expected_record = Some(sample.record.clone());
                    Ok(sample)
                } else {
                    Err(bnauth_core::ErrorCode::retry_connection().into())
                };
                sender.send(result).unwrap();
                match hidden {
                    Some(minimized) => {
                        hidden_frame(&mut ui, minimized, false);
                    }
                    None => {
                        visible_frame(&mut ui, NORMAL_SIZE, false);
                    }
                }
                if !manual {
                    assert!(ui.app.notifications.visible(Instant::now()).is_empty());
                }
                wait_hidden(&mut ui, true);
                let runtime = &ui.app.runtime;
                assert!(runtime.sync_rx.is_none());
                assert_eq!(runtime.sync_requests, if manual { round + 1 } else { 0 });
                assert_eq!(runtime.clock.is_synced(), expected_record.is_some());
                assert!(!runtime.app.saving && !runtime.app.has_pending());
                let current = runtime.app.current.as_deref().unwrap();
                assert_eq!(current.service_time_sync.battlenet, expected_record);
                assert_eq!(current.authenticators, original.authenticators);
                assert_eq!(current.groups, original.groups);
                assert_eq!(current.revision, original.revision + successful_rounds);
                assert_eq!(gate.commits(), successful_rounds as usize);
                if manual {
                    assert_eq!(
                        ui.app.notifications.visible(Instant::now()),
                        [if succeeds {
                            "校時成功"
                        } else {
                            "E11：連線異常，請重試"
                        }]
                    );
                } else {
                    assert!(ui.app.notifications.visible(Instant::now()).is_empty());
                }
            }
        }
    }
}

#[test]
fn a_successful_sync_received_during_close_is_saved_before_close_but_failure_does_not_write() {
    for hidden in [None, Some(true), Some(false)] {
        for succeeds in [true, false] {
            let mut ui = ready_ui_with_authenticator();
            let original = ui.current().clone();
            let gate = gated_repository(&mut ui, 0);
            let sample = sample(0);
            let expected = sample.record.clone();
            ui.start_manual_sync()
                .send(if succeeds {
                    Ok(sample)
                } else {
                    Err(bnauth_core::ErrorCode::retry_connection().into())
                })
                .unwrap();
            let commands = match hidden {
                Some(minimized) => hidden_frame(&mut ui, minimized, true),
                None => visible_frame(&mut ui, NORMAL_SIZE, true),
            };
            assert_eq!(
                commands.contains(&egui::ViewportCommand::CancelClose),
                succeeds
            );
            assert_eq!(ui.app.runtime.close_blocked(), succeeds);
            gate.release();
            wait_hidden(&mut ui, true);
            let runtime = &ui.app.runtime;
            assert!(runtime.close_requested && !runtime.close_blocked());
            assert_eq!(runtime.clock.is_synced(), succeeds);
            let current = runtime.app.current.as_deref().unwrap();
            assert_eq!(current.revision, original.revision + u64::from(succeeds));
            assert_eq!(
                current.service_time_sync.battlenet.as_ref(),
                succeeds.then_some(&expected)
            );
            assert_eq!(current.authenticators, original.authenticators);
            assert_eq!(gate.commits(), usize::from(succeeds));
        }
    }
}

#[test]
fn time_sync_during_a_data_save_waits_for_its_ack_and_preserves_both_changes() {
    for fail_commit in [false, true] {
        let mut ui = ready_ui_with_authenticator();
        let original = ui.current().clone();
        let gate = gated_repository(&mut ui, usize::from(fail_commit));
        let sender = ui.start_manual_sync();
        ui.submit_group("與校時同時保存的資料");
        assert!(ui.app.runtime.app.saving);
        let sample = sample(0);
        let expected = sample.record.clone();
        sender.send(Ok(sample)).unwrap();
        drop(sender);
        visible_frame(&mut ui, NORMAL_SIZE, false);
        assert!(ui.app.runtime.clock.is_synced());
        assert_eq!(
            ui.app.runtime.pending_clock_record.as_ref(),
            Some(&expected)
        );
        assert!(ui.app.runtime.clock_save_inflight.is_none());
        gate.release();
        wait_hidden(&mut ui, true);
        let runtime = &ui.app.runtime;
        assert_eq!(runtime.app.has_pending(), fail_commit);
        let current = runtime.app.current.as_deref().unwrap();
        if fail_commit {
            assert_eq!(current, &original);
            assert_eq!(runtime.pending_clock_record.as_ref(), Some(&expected));
            assert_eq!(runtime.app.error.as_deref(), Some("人工延後保存失敗"));
        } else {
            assert_eq!(current.revision, original.revision + 2);
            assert_eq!(current.groups.len(), original.groups.len() + 1);
            assert_eq!(
                current.service_time_sync.battlenet.as_ref(),
                Some(&expected)
            );
            assert_eq!(current.authenticators, original.authenticators);
            assert!(
                runtime.pending_clock_record.is_none() && runtime.clock_save_inflight.is_none()
            );
        }
        assert_eq!(gate.commits(), if fail_commit { 1 } else { 2 });
    }
}

impl GroupUi {
    pub(super) fn assert_committed(&self, mut candidate: VaultSnapshot) {
        candidate.revision += 1;
        assert_eq!(self.saved_vault(), &candidate);
    }
}

#[test]
fn import_without_calibration_reuses_an_active_sync_and_saves_its_result() {
    let mut ui = ready_ui_with_authenticator();
    let original = ui.current().clone();
    let gate = gated_repository(&mut ui, 0);
    let sender = ui.start_manual_sync();
    let draft = import_draft(ui.app.group);
    let name = draft.fields.name.clone();
    ui.open(Dialog::Import(Box::new(draft)));
    ui.click(ui.point("預覽匯入"));
    ui.click(ui.point("確認"));
    assert!(ui.app.runtime.app.saving);
    assert_eq!(ui.current(), &original);
    let pending = ui.app.runtime.app.pending_snapshot().unwrap().clone();
    assert_eq!(
        pending.authenticators.len(),
        original.authenticators.len() + 1
    );
    assert_eq!(pending.authenticators.last().unwrap().name, name);
    assert_eq!(pending.revision, original.revision);
    gate.release();
    wait_hidden(&mut ui, true);
    ui.assert_committed(pending);
    let mut imported = ui.current().clone();
    assert!(ui.app.runtime.pending_save.is_none());
    assert!(ui.app.runtime.sync_rx.is_some());
    assert_eq!(ui.app.runtime.sync_requests, 1);
    let sample = sample(0);
    let expected = sample.record.clone();
    sender.send(Ok(sample)).unwrap();
    drop(sender);
    wait_hidden(&mut ui, true);
    let runtime = &ui.app.runtime;
    assert!(runtime.clock.is_synced() && runtime.sync_rx.is_none());
    assert!(!runtime.app.saving && !runtime.app.has_pending());
    imported.service_time_sync.battlenet = Some(expected);
    ui.assert_committed(imported);
    assert_eq!(gate.commits(), 2);
}

#[test]
fn hidden_save_completion_finishes_close_after_data_and_calibration_are_saved() {
    let mut ui = ready_ui_with_authenticator();
    let gate = gated_repository(&mut ui, 0);
    let sender = ui.start_manual_sync();
    ui.submit_group("待保存分組");
    visible_frame_at(
        &mut ui,
        Vec2::new(460.0, 932.0),
        Pos2::new(150.0, 90.0),
        1.0,
        false,
    );
    let sample = sample(0);
    let history = sample.record.clone();
    sender.send(Ok(sample)).unwrap();
    drop(sender);
    let commands = hidden_frame(&mut ui, true, true);
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    gate.release();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let commands = hidden_frame(&mut ui, true, false);
        let runtime = &ui.app.runtime;
        let current = runtime.app.current.as_deref().unwrap();
        if commands.contains(&egui::ViewportCommand::Close) {
            assert_eq!(
                current.revision, 2,
                "both the data edit and successful calibration must be acknowledged"
            );
            assert!(!runtime.app.saving && !runtime.app.has_pending());
            assert_eq!(current.groups.len(), 2);
            assert_eq!(current.service_time_sync.battlenet.as_ref(), Some(&history));
            assert_eq!(runtime.clock.last_success(), Some(&history));
            assert!(runtime.clock.is_synced());
            break;
        }
        assert!(Instant::now() < deadline, "hidden close did not complete");
        std::thread::yield_now();
    }
    assert_eq!(gate.commits(), 2);
}

#[test]
fn clock_warning_is_shown_on_busy_pages_and_not_replaced_by_hidden_commit_ack() {
    for paint_before_ack in [true, false] {
        let mut ui = ready_ui();
        let gate = gated_repository(&mut ui, 0);
        ui.submit_group("待保存分組");
        ui.app.warn(CLOCK_DEVIATION_NOTICE);
        for _ in 0..3 {
            if paint_before_ack {
                visible_frame(&mut ui, NORMAL_SIZE, false);
            } else {
                hidden_frame(&mut ui, true, false);
            }
        }
        if paint_before_ack {
            assert!(!ui.points(CLOCK_DEVIATION_NOTICE).is_empty());
        }
        gate.release();
        wait_hidden(&mut ui, true);
        assert_eq!(ui.current().revision, 1);
        for _ in 0..3 {
            visible_frame(&mut ui, NORMAL_SIZE, false);
        }
        assert!(ui.point(CLOCK_DEVIATION_NOTICE).y < ui.point("已保存").y);
    }
}

#[test]
fn closing_after_discard_of_an_unverified_save_does_not_commit_a_late_sync_result() {
    let mut ui = ready_ui_with_authenticator();
    let original = ui.current().clone();
    let gate = repository_mode(&mut ui, SaveMode::Unverified);
    let sender = ui.start_manual_sync();
    ui.submit_group("待核對的分組");
    wait_hidden(&mut ui, true);
    let app = &ui.app.runtime.app;
    assert!(!app.saving && !app.cleaning && app.has_pending());
    assert!(app.repository_state.blocked);

    let moved_to = Pos2::new(150.0, 90.0);
    visible_frame_at(&mut ui, NORMAL_SIZE, moved_to, 1.0, false);
    assert!(!ui.points("寫入失敗").is_empty());
    assert!(ui.points("無法讀回設定檔核對或恢復檔案保護。").is_empty());
    click_label(&mut ui, "放棄");
    assert!(ui.points("寫入失敗").is_empty());
    assert_eq!(ui.points(READ_ONLY_UPDATE_NOTICE).len(), 1);
    assert_eq!(ui.points("重新讀取").len(), 1);
    assert!(!ui.points("既有人工驗證器").is_empty());
    click_label(&mut ui, "＋ 新增");
    assert!(ui.points("從密鑰恢復").is_empty());
    let runtime = &ui.app.runtime;
    assert!(runtime.app.error.is_none());
    assert!(!runtime.close_requested);
    assert!(!runtime.close_blocked());

    let sample = sample(0);
    let history = sample.record.clone();
    sender.send(Ok(sample)).unwrap();
    drop(sender);
    let commands = visible_frame_at(&mut ui, NORMAL_SIZE, moved_to, 1.0, true);
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    let runtime = &ui.app.runtime;
    assert!(runtime.close_requested && !runtime.close_blocked());
    assert!(runtime.clock.is_synced() && runtime.sync_rx.is_none());
    assert_eq!(runtime.clock.last_success(), Some(&history));
    assert!(!runtime.app.saving && !runtime.app.cleaning && !runtime.app.has_pending());
    assert!(runtime.app.repository_state.blocked);
    assert_eq!(runtime.app.current.as_deref(), Some(&original));
    assert_eq!(gate.commits(), 1);
}

fn wait_for_hidden_save_failure(ui: &mut GroupUi, minimized: bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        // The original raw Close exists only in the earlier busy frame.
        let commands = hidden_frame(ui, minimized, false);
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        let app = &ui.app.runtime.app;
        if !app.save_in_progress() {
            assert!(app.has_pending());
            assert_eq!(app.current.as_deref().unwrap().groups.len(), 1);
            assert!(commands.contains(&egui::ViewportCommand::CancelClose));
            assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
            assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
            assert!(commands.contains(&egui::ViewportCommand::Focus));
            return;
        }
        assert!(
            Instant::now() < deadline,
            "failed save was not polled while hidden"
        );
        std::thread::yield_now();
    }
}

#[test]
fn hidden_close_during_save_reveals_a_later_failure_without_losing_the_candidate() {
    let mut ui = ready_ui();
    let gate = gated_repository(&mut ui, 1);
    ui.submit_group("待保存分組");
    let commands = hidden_frame(&mut ui, true, true);
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    assert!(!commands.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(!commands.contains(&egui::ViewportCommand::Focus));
    gate.release();

    wait_for_hidden_save_failure(&mut ui, true);
    assert_eq!(
        ui.app.runtime.app.error.as_deref(),
        Some("人工延後保存失敗")
    );
    let commands = hidden_frame(&mut ui, true, false);
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    assert!(!commands.contains(&egui::ViewportCommand::Focus));
    assert!(ui.app.runtime.app.has_pending());
}

#[test]
fn hidden_close_reveals_a_failed_retry_after_cleanup_once() {
    for minimized in [true, false] {
        let mut ui = ready_ui();
        let gate = repository_mode(&mut ui, SaveMode::RetryCleanup);
        ui.submit_group("待保存分組");
        wait_hidden(&mut ui, minimized);
        assert!(ui.app.runtime.app.has_pending());
        ui.view = TestView::Saving;
        ui.frame(Vec::new());
        ui.click(ui.point("重試"));

        // The raw Close occurs while saving/cleaning, before its result exists.
        let commands = hidden_frame(&mut ui, minimized, true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        assert!(!commands.contains(&egui::ViewportCommand::Focus));
        gate.release();
        wait_for_hidden_save_failure(&mut ui, minimized);
        let app = &ui.app.runtime.app;
        assert!(app.warning.is_none());
        assert!(app.repository_state.cleanup_required);
        assert_eq!(app.error.as_deref(), Some("人工保存失敗，暫存檔需清理"));
        assert_eq!(app.current.as_deref().unwrap().revision, 0);
        for _ in 0..3 {
            let commands = hidden_frame(&mut ui, minimized, false);
            assert!(commands.contains(&egui::ViewportCommand::CancelClose));
            assert!(!commands.contains(&egui::ViewportCommand::Close));
            assert!(!commands.contains(&egui::ViewportCommand::Minimized(false)));
            assert!(!commands.contains(&egui::ViewportCommand::Visible(true)));
            assert!(!commands.contains(&egui::ViewportCommand::Focus));
        }
        assert_eq!(
            gate.commits(),
            2,
            "cleanup must resume the pending save exactly once"
        );
    }
}

#[test]
fn window_movement_resizing_zoom_and_close_never_commit() {
    let mut ui = ready_ui_with_authenticator();
    let gate = gated_repository(&mut ui, 0);
    gate.release();
    let original = ui.current().clone();
    for (size, origin, native_dpi, zoom) in [
        (NORMAL_SIZE, Pos2::new(150.0, 90.0), 1.0, 1.0),
        (
            Vec2::new(2160.0, 3840.0),
            Pos2::new(-1800.0, 60.0),
            1.0,
            1.0,
        ),
        (Vec2::new(1600.0, 1808.0), Pos2::new(600.0, 120.0), 2.0, 1.5),
        (Vec2::new(320.0, 452.0), Pos2::new(80.0, 40.0), 1.0, 1.0),
    ] {
        ui.ctx.set_zoom_factor(zoom);
        for _ in 0..4 {
            physical_frame(&mut ui, size, origin, native_dpi);
        }
        assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
        assert_eq!(ui.app.model.snapshot(), original);
        assert_eq!(gate.commits(), 0);
    }

    let id = ui.app.model.entries[0].record.id;
    ui.app.edit(&ui.ctx, Some(id));
    let commands = hidden_frame(&mut ui, true, true);
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
    assert!(commands.contains(&egui::ViewportCommand::Focus));
    assert!(!ui.app.runtime.close_requested);
    assert!(matches!(ui.app.dialog, Some(Dialog::Edit { .. })));
    visible_frame(&mut ui, NORMAL_SIZE, false);
    click_label(&mut ui, "×");
    assert!(ui.app.dialog.is_none());
    assert!(!ui.app.runtime.close_requested);

    let commands = hidden_frame(&mut ui, true, true);
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(!ui.app.runtime.close_blocked());
    assert_eq!(gate.commits(), 0);
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));

    let open_read_only_dialogs: [fn(&mut GroupUi); 3] = [
        |ui| ui.app.open_dialog(&ui.ctx, Dialog::Info),
        |ui| {
            ui.app.open_dialog(
                &ui.ctx,
                Dialog::details(&ui.app.model, &ui.app.model.entries[0]),
            );
        },
        |ui| ui.app.open_export(&ui.ctx, ExportTarget::Full),
    ];
    for open_dialog in open_read_only_dialogs {
        let mut ui = ready_ui_with_authenticator();
        let gate = gated_repository(&mut ui, 0);
        gate.release();
        let original = ui.current().clone();
        open_dialog(&mut ui);
        assert!(ui.app.dialog.is_some());
        let commands = visible_frame(&mut ui, NORMAL_SIZE, true);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(ui.app.runtime.close_requested);
        assert_eq!(gate.commits(), 0);
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
    }
}

#[test]
fn loading_hidden_and_loaded_frames_do_not_reposition_or_write() {
    let mut ui = ready_ui();
    let original = ui.current().clone();
    let vault = original.clone();
    let gate = SaveGate::default();
    let worker = gate.0.clone();
    ui.app.runtime.app = gate.start(SaveMode::Normal, move || {
        worker.wait_for_release()?;
        Ok(Some(vault.clone()))
    });
    let mut commands = Vec::new();
    for _ in 0..3 {
        commands.extend(hidden_frame(&mut ui, false, false));
        assert_eq!(ui.app.runtime.app.phase, bnauth_app::Phase::Loading);
    }
    for _ in 0..3 {
        commands.extend(visible_frame_at(
            &mut ui,
            NORMAL_SIZE,
            Pos2::new(150.0, 90.0),
            1.0,
            false,
        ));
        assert_eq!(ui.app.runtime.app.phase, bnauth_app::Phase::Loading);
    }
    for _ in 0..3 {
        commands.extend(hidden_frame(&mut ui, false, false));
        assert_eq!(ui.app.runtime.app.phase, bnauth_app::Phase::Loading);
    }
    gate.release();
    commands.extend(wait_hidden(&mut ui, false));
    for _ in 0..3 {
        commands.extend(visible_frame_at(
            &mut ui,
            NORMAL_SIZE,
            Pos2::new(120.0, 80.0),
            1.0,
            false,
        ));
    }
    assert!(!commands.iter().any(|command| matches!(
        command,
        egui::ViewportCommand::OuterPosition(_) | egui::ViewportCommand::InnerSize(_)
    )));
    assert_eq!(ui.app.runtime.app.phase, bnauth_app::Phase::Ready);
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
    assert_eq!(ui.app.model.snapshot(), original);
    assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
    assert_eq!(gate.commits(), 0);
}

#[path = "membership_ui_tests.rs"]
mod membership_ui_tests;
