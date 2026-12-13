use super::*;
use crate::test_support::{click_events, key_event, pointer_button};
use egui::{
    Event, Key, Modifiers,
    PointerButton::{self, Primary, Secondary},
};

#[derive(Clone, Copy, Debug)]
enum Target {
    Reorder,
    Group,
}

fn drag_ui() -> (GroupUi, Arc<AtomicUsize>) {
    drag_ui_with_shared_member(false)
}

fn drag_ui_with_shared_member(shared: bool) -> (GroupUi, Arc<AtomicUsize>) {
    let mut vault = bnauth_core::VaultSnapshot::new_empty();
    for name in ["Drag Target", "Other"] {
        crate::test_support::add_group(&mut vault, name);
    }
    for (group, name, secret) in [
        (0, "Drag First", "1".repeat(40)),
        (2, "Other record", "3".repeat(40)),
        (0, "Drag Second", "2".repeat(40)),
    ] {
        crate::test_support::add_entry(&mut vault, group, name, "Complete note 🧪", &secret);
    }
    if shared {
        vault.group_memberships.push(bnauth_core::GroupMembership {
            group_id: vault.groups[2].id,
            authenticator_id: vault.authenticators[0].id,
            sort_order: 1,
        });
    }
    vault.validate().unwrap();
    let (mut ui, commits) = ready_with_vault(vault);
    for _ in 0..2 {
        frame(&mut ui, Vec::new());
    }
    assert_eq!(commits.load(Ordering::Relaxed), 0);
    (ui, commits)
}

fn button_frame(ui: &mut GroupUi, point: Pos2, button: PointerButton, pressed: bool) {
    frame(
        ui,
        vec![pointer_button(point, button, pressed, Modifiers::NONE)],
    );
}

fn begin_drag(ui: &mut GroupUi, button: PointerButton, modifiers: Modifiers) {
    let source = ui.point("Drag First");
    frame(ui, vec![Event::PointerMoved(source)]);
    frame(ui, vec![pointer_button(source, button, true, modifiers)]);
    frame(ui, vec![Event::PointerMoved(source + Vec2::new(20.0, 0.0))]);
}

fn over_target(ui: &mut GroupUi, target: Target) -> Pos2 {
    let point = match target {
        Target::Reorder => ui.point("Drag Second") + Vec2::new(0.0, 25.0),
        Target::Group => ui.point("Drag Target"),
    };
    for _ in 0..2 {
        frame(ui, vec![Event::PointerMoved(point)]);
    }
    point
}

fn reject_tab_drop(ui: &mut GroupUi, label: &str) {
    begin_drag(ui, Primary, Modifiers::NONE);
    let point = ui.point(label);
    let cursor = frame(ui, vec![Event::PointerMoved(point)]);
    assert_eq!(cursor, egui::CursorIcon::NoDrop);
    assert!(ui.app.drop.is_none());
    button_frame(ui, point, Primary, false);
}

fn finish_drag_and_assert_saved_once(
    ui: &mut GroupUi,
    commits: &AtomicUsize,
    before: &bnauth_core::VaultSnapshot,
    target: Target,
) {
    let point = over_target(ui, target);
    button_frame(ui, point, Primary, false);
    // Let the real runtime receive the worker result and apply the saved model.
    wait_runtime(ui);
    for _ in 0..4 {
        frame(ui, Vec::new());
    }
    let saved = ui.current();
    let mut expected = before.clone();
    expected.revision += 1;
    expected.group_memberships[2].sort_order = 0;
    let source_names: &[&str] = match target {
        Target::Reorder => {
            expected.group_memberships[0].sort_order = 1;
            &["Drag Second", "Drag First"]
        }
        Target::Group => {
            expected.group_memberships[0].group_id = before.groups[1].id;
            &["Drag Second"]
        }
    };
    assert_eq!(saved, &expected, "{target:?}: wrong persisted snapshot");
    let reopened = crate::model::VaultModel::from_snapshot(saved);
    for model in [&ui.app.model, &reopened] {
        let names: Vec<_> = model
            .filtered(model.groups[0].id, "", false)
            .iter()
            .map(|id| model.entry(*id).unwrap().record.name.as_str())
            .collect();
        assert_eq!(names, source_names);
    }
    assert_eq!(commits.load(Ordering::Relaxed), 1, "{target:?}");
    assert!(!ui.app.runtime.app.has_pending());
    assert!(!ui.app.runtime.app.saving);
    assert!(ui.app.dragging.is_none());
    assert!(ui.app.drag_origin.is_none());
}

#[test]
fn secondary_drag_never_reorders_moves_or_saves() {
    for target in [Target::Reorder, Target::Group] {
        let (mut ui, commits) = drag_ui();
        let before = ui.current().clone();
        let token = ui.app.model.change_token();
        begin_drag(&mut ui, Secondary, Modifiers::NONE);
        let point = over_target(&mut ui, target);
        assert!(ui.app.dragging.is_none(), "{target:?}");
        button_frame(&mut ui, point, Secondary, false);
        assert!(ui.app.dragging.is_none());
        assert!(ui.app.drag_origin.is_none());
        assert_no_writes(&mut ui, &commits, &before, token);
    }
}

#[test]
fn primary_held_on_blank_does_not_authorize_secondary_drag_and_next_primary_drag_saves_once() {
    for target in [Target::Reorder, Target::Group] {
        let (mut ui, commits) = drag_ui();
        let before = ui.current().clone();
        let token = ui.app.model.change_token();
        // Start on the unused footer gap, outside row, scrollbar and resize
        // hit regions. The primary press therefore owns no data row.
        let footer = ui.point("總共 3 個，本組 2 個");
        let blank = Pos2::new(250.0, footer.y);
        frame(&mut ui, vec![Event::PointerMoved(blank)]);
        button_frame(&mut ui, blank, Primary, true);
        assert!(ui.app.dragging.is_none());
        begin_drag(&mut ui, Secondary, Modifiers::NONE);
        let point = over_target(&mut ui, target);
        assert!(ui.ctx.input(|input| input.pointer.button_down(Primary)));
        assert!(ui.app.dragging.is_none(), "{target:?}: wrong press origin");
        for button in [Secondary, Primary] {
            button_frame(&mut ui, point, button, false);
            assert!(ui.app.dragging.is_none());
            assert!(ui.app.drag_origin.is_none());
        }
        assert_no_writes(&mut ui, &commits, &before, token);

        // A fresh primary press on the row must establish a new source after
        // the rejected gesture, without retaining or blocking its old state.
        begin_drag(&mut ui, Primary, Modifiers::NONE);
        finish_drag_and_assert_saved_once(&mut ui, &commits, &before, target);
    }
}

#[test]
fn secondary_release_during_primary_drag_waits_for_primary_and_saves_once() {
    for target in [Target::Reorder, Target::Group] {
        let (mut ui, commits) = drag_ui();
        let before = ui.current().clone();
        let token = ui.app.model.change_token();
        let first = before.authenticators[0].id;
        begin_drag(&mut ui, Primary, Modifiers::NONE);
        // Tap the secondary button over a row, then continue the left drag.
        // A tab's deliberate right-click context menu is a separate interaction.
        let point = over_target(&mut ui, Target::Reorder);
        assert_eq!(
            ui.app.dragged_entry().map(|entry| entry.record.id),
            Some(first)
        );
        for pressed in [true, false] {
            button_frame(&mut ui, point, Secondary, pressed);
        }
        assert!(ui.ctx.input(|input| input.pointer.button_down(Primary)));
        assert_eq!(
            ui.app.dragged_entry().map(|entry| entry.record.id),
            Some(first),
            "{target:?}: premature drop"
        );
        assert_no_writes(&mut ui, &commits, &before, token);
        finish_drag_and_assert_saved_once(&mut ui, &commits, &before, target);
    }
}

#[test]
fn primary_drag_reorder_and_group_drop_save_once() {
    for target in [Target::Reorder, Target::Group] {
        let (mut ui, commits) = drag_ui_with_shared_member(true);
        let before = ui.current().clone();
        if matches!(target, Target::Group) {
            let token = ui.app.model.change_token();
            reject_tab_drop(&mut ui, "Other");
            assert_no_writes(&mut ui, &commits, &before, token);
        }
        begin_drag(&mut ui, Primary, Modifiers::NONE);
        finish_drag_and_assert_saved_once(&mut ui, &commits, &before, target);
    }
}

#[test]
fn delete_on_mouse_release_cannot_reuse_selection_after_move_or_removal() {
    let delete = |pressed| key_event(Key::Delete, pressed, Modifiers::NONE);
    for action in ["從分組移除", "移動至分組", "移動", "拖曳"] {
        let (mut ui, commits) = drag_ui_with_shared_member(true);
        click_label(&mut ui, "全選");
        assert_eq!(ui.app.selected.len(), 2);
        let second = ui.app.visible_ids()[1];
        let target = if action == "拖曳" {
            begin_drag(&mut ui, Primary, Modifiers::NONE);
            over_target(&mut ui, Target::Group)
        } else {
            if action == "移動" {
                click_label(&mut ui, "移動");
            } else {
                let more = Pos2::new(WINDOW_SIZE.x - 36.0, ui.point("Drag First").y + 29.0);
                click(&mut ui, more);
                if action == "移動至分組" {
                    let menu = ui.point(action);
                    frame(&mut ui, vec![Event::PointerMoved(menu)]);
                    frame(&mut ui, vec![]);
                }
            }
            let pos = ui.point(if action == "從分組移除" {
                action
            } else {
                "Drag Target    0"
            });
            frame(&mut ui, click_events(pos, Primary, true));
            pos
        };
        let release = pointer_button(target, Primary, false, Modifiers::NONE);
        frame(&mut ui, vec![release, delete(true)]);
        wait_runtime(&mut ui);
        frame(&mut ui, vec![delete(false)]);
        assert!(ui.app.dialog.is_none(), "{action}");
        assert_eq!(commits.load(Ordering::Relaxed), 1, "{action}");
        assert_eq!(ui.app.model.group_count(ui.app.model.groups[2].id), 2);
        if action == "從分組移除" {
            assert_eq!(ui.app.selected, BTreeSet::from([second]));
            frame(&mut ui, vec![delete(true)]);
            assert!(
                matches!(&ui.app.dialog, Some(Dialog::Delete(rows)) if rows.as_slice() == [second])
            );
        } else {
            assert!(ui.app.selected.is_empty(), "{action}");
            assert_eq!(
                ui.app.model.group_count(ui.app.model.groups[1].id),
                if action == "移動" { 2 } else { 1 }
            );
        }
    }
}

#[test]
fn size_limit_blocks_drag_to_another_tab_but_keeps_reorder_available() {
    let (mut ui, commits) = drag_ui_with_shared_member(true);
    ui.app.runtime.app.repository_state.growth_limited = true;
    let before = ui.current().clone();
    let token = ui.app.model.change_token();
    reject_tab_drop(&mut ui, "Drag Target");
    assert_no_writes(&mut ui, &commits, &before, token);

    begin_drag(&mut ui, Primary, Modifiers::NONE);
    finish_drag_and_assert_saved_once(&mut ui, &commits, &before, Target::Reorder);
}

#[test]
fn search_disables_drag_reorder_and_tab_drop_for_shared_records() {
    let (mut ui, commits) = drag_ui_with_shared_member(true);
    let before = ui.current().clone();
    let token = ui.app.model.change_token();
    click_label(&mut ui, "根據名稱或別名查找");
    frame(&mut ui, vec![Event::Text("drag".into())]);
    assert_eq!(ui.app.visible_ids().len(), 2);
    for target in [Target::Reorder, Target::Group] {
        begin_drag(&mut ui, Primary, Modifiers::NONE);
        let point = over_target(&mut ui, target);
        assert!(ui.app.drag_origin.is_none());
        assert!(ui.app.dragging.is_none());
        assert!(ui.app.drop.is_none());
        button_frame(&mut ui, point, Primary, false);
        assert_no_writes(&mut ui, &commits, &before, token);
    }
}

#[test]
fn ctrl_click_toggles_selection_and_ctrl_drag_never_saves() {
    let (mut ui, commits) = drag_ui();
    let before = ui.current().clone();
    let token = ui.app.model.change_token();
    let rows = ui.app.model.filtered(ui.app.group, "", false);
    let [first, second] = rows[..] else {
        panic!("expected both drag rows in the source group");
    };
    let ctrl = Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    frame(&mut ui, vec![Event::ModifiersChanged(ctrl)]);
    // Toggle first on, second on, then first off and back on with real Ctrl-clicks.
    for (label, selected) in [
        ("Drag First", BTreeSet::from([first])),
        ("Drag Second", BTreeSet::from([first, second])),
        ("Drag First", BTreeSet::from([second])),
        ("Drag First", BTreeSet::from([first, second])),
    ] {
        let point = ui.point(label);
        for pressed in [true, false] {
            frame(
                &mut ui,
                vec![
                    Event::PointerMoved(point),
                    pointer_button(point, Primary, pressed, ctrl),
                ],
            );
        }
        assert_eq!(ui.app.selected, selected);
    }
    begin_drag(&mut ui, Primary, ctrl);
    let point = over_target(&mut ui, Target::Reorder);
    assert!(ui.app.dragging.is_none());
    frame(&mut ui, vec![pointer_button(point, Primary, false, ctrl)]);
    frame(&mut ui, vec![Event::ModifiersChanged(Modifiers::NONE)]);
    assert_eq!(ui.app.selected, BTreeSet::from([first, second]));
    assert!(ui.app.drag_origin.is_none());
    assert_no_writes(&mut ui, &commits, &before, token);
}

#[test]
fn escape_cancels_primary_drag_and_release_never_saves() {
    for target in [Target::Reorder, Target::Group] {
        let (mut ui, commits) = drag_ui();
        let before = ui.current().clone();
        let token = ui.app.model.change_token();
        click_label(&mut ui, "Drag Second");
        let selected = ui.app.visible_ids()[1];
        begin_drag(&mut ui, Primary, Modifiers::NONE);
        let point = over_target(&mut ui, target);
        assert!(ui.app.dragging.is_some());
        edit_key(&mut ui, Key::Escape, false);
        assert_eq!(ui.app.selected, BTreeSet::from([selected]));
        assert!(ui.app.dragging.is_none());
        assert!(ui.app.drag_origin.is_none());
        assert!(ui.app.drop.is_none());
        button_frame(&mut ui, point, Primary, false);
        assert_no_writes(&mut ui, &commits, &before, token);
    }
}
