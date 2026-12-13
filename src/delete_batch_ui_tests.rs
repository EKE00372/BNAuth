use super::*;

fn frame(ui: &mut GroupUi, events: Vec<egui::Event>) {
    // ui.size is physical here, matching egui-winit across GUI zoom changes.
    let pixels_per_point = ui.ctx.zoom_factor();
    let size = ui.size / pixels_per_point;
    let origin = Pos2::new(100.0, 60.0) / pixels_per_point;
    let mut input = lifecycle_ui_tests::viewport_input(ui, size, false, false, false);
    input.events = events;
    let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    viewport.occluded = None;
    viewport.outer_rect = Some(Rect::from_min_size(origin, size));
    viewport.inner_rect = viewport.outer_rect;
    ui.app_frame(input);
}

fn click(ui: &mut GroupUi, label: &str) {
    let point = ui.point(label);
    for pressed in [true, false] {
        frame(
            ui,
            click_events(point, egui::PointerButton::Primary, pressed),
        );
    }
}

fn press_key(ui: &mut GroupUi, key: egui::Key, modifiers: egui::Modifiers) {
    // Hold Escape across the frame that dismisses the menu. egui marks any
    // further press before release as a repeat.
    let held = (key == egui::Key::Escape).then_some(true);
    for pressed in held.into_iter().chain([true, false]) {
        frame(
            ui,
            vec![
                egui::Event::ModifiersChanged(modifiers),
                key_event(key, pressed, modifiers),
            ],
        );
    }
}

#[test]
fn delete_shortcuts_respect_menus_and_each_cancelled_batch_shows_its_group_without_saving() {
    let mut ui = GroupUi::new();
    let vault = list_vault(1_000);
    ui.use_memory_vault(vault.clone());
    ui.app.dialog = None;
    for _ in 0..4 {
        frame(&mut ui, Vec::new());
    }
    let token = ui.app.model.change_token();
    click(&mut ui, "Row 0000");
    click(&mut ui, "移動");
    press_key(&mut ui, egui::Key::A, egui::Modifiers::CTRL);
    assert_eq!(ui.app.selected.len(), 1);
    press_key(&mut ui, egui::Key::Delete, egui::Modifiers::NONE);
    assert!(ui.app.dialog.is_none());
    assert!(egui::Popup::is_any_open(&ui.ctx));
    press_key(&mut ui, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!egui::Popup::is_any_open(&ui.ctx));
    assert_eq!(ui.app.selected.len(), 1);
    press_key(&mut ui, egui::Key::A, egui::Modifiers::CTRL);
    press_key(&mut ui, egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(ui.app.selected.len(), 100);
    assert_eq!(ui.points("刪除「預設」分組內的 100 個驗證器。").len(), 1);
    assert!(
        ui.points("刪除後，這些驗證器會從所有分組中移除。")
            .is_empty()
    );
    click(&mut ui, "×");
    assert!(ui.app.dialog.is_none());
    frame(&mut ui, Vec::new());
    click(&mut ui, "Group 1");
    assert_eq!(ui.app.group, vault.groups[1].id);
    click(&mut ui, "全選");
    assert_eq!(ui.app.selected.len(), 100);
    click(&mut ui, "刪除");
    assert_eq!(ui.points("刪除「Group 1」分組內的 100 個驗證器。").len(), 1);
    click(&mut ui, "×");
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.selected.len(), 100);
    assert_eq!(ui.app.model.snapshot(), vault);
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&vault));
    assert_eq!(ui.app.model.change_token(), token);
    assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
}

#[test]
fn shared_records_are_counted_once_and_search_deletion_removes_all_memberships() {
    let mut ui = GroupUi::new();
    ui.size = MINIMUM_SIZE;
    let mut vault = list_vault(1_000);
    vault.authenticators[0].alias = "SharedA".into();
    vault.authenticators[101].name = "SharedB".into();
    let deleted = [vault.authenticators[0].id, vault.authenticators[101].id];
    vault.group_memberships.push(bnauth_core::GroupMembership {
        group_id: vault.groups[1].id,
        authenticator_id: deleted[0],
        sort_order: 100,
    });
    ui.use_memory_vault(vault.clone());
    ui.app.dialog = None;
    for _ in 0..4 {
        frame(&mut ui, Vec::new());
    }
    let survivors = [2, 4, 995].map(|row| vault.authenticators[row].id);
    click(&mut ui, "Row 0000");
    frame(&mut ui, Vec::new());
    click(&mut ui, "刪除");
    assert_eq!(ui.points("刪除後，此驗證器會從所有分組中移除。").len(), 1);
    assert_eq!(ui.points("Row 0000 · 預設／Group 1").len(), 1);
    click(&mut ui, "×");
    assert_eq!(ui.app.selected, BTreeSet::from([deleted[0]]));
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&vault));
    frame(&mut ui, Vec::new());
    click(&mut ui, "根據名稱或別名查找");
    frame(&mut ui, vec![egui::Event::Text("sHaReD".into())]);
    assert!(ui.app.selected.is_empty());
    assert_eq!(ui.app.visible_ids(), deleted);
    click(&mut ui, "Row 0000");
    press_key(&mut ui, egui::Key::A, egui::Modifiers::CTRL);
    assert_eq!(ui.app.selected, BTreeSet::from(deleted));
    assert_eq!(ui.points("已選 2").len(), 1);
    assert_eq!(ui.points("取消全選").len(), 1);
    assert!(ui.points("移動").is_empty());
    press_key(&mut ui, egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(ui.points("刪除搜尋結果中選取的 2 個驗證器。").len(), 1);
    assert_eq!(ui.points("刪除後，這些驗證器會從所有分組中移除。").len(), 1);
    click(&mut ui, "確認");
    wait_runtime(&mut ui);
    frame(&mut ui, Vec::new());
    assert!(ui.app.selected.is_empty());
    assert_eq!(ui.app.query, "sHaReD");
    assert!(ui.app.visible_ids().is_empty());
    assert_eq!(ui.app.model.group_count(vault.groups[0].id), 99);
    assert_eq!(ui.app.model.group_count(vault.groups[1].id), 99);
    assert_eq!(ui.app.model.group_count(vault.groups[2].id), 100);
    let saved = ui.current();
    saved.validate().unwrap();
    assert_eq!(saved.revision, vault.revision + 1);
    assert_eq!(saved.authenticators.len(), vault.authenticators.len() - 2);
    assert_eq!(
        saved.group_memberships.len(),
        vault.group_memberships.len() - 3
    );
    assert!(
        saved
            .authenticators
            .iter()
            .all(|record| !deleted.contains(&record.id))
    );
    assert!(
        saved
            .group_memberships
            .iter()
            .all(|link| !deleted.contains(&link.authenticator_id))
    );
    assert_eq!(&ui.app.model.snapshot(), saved);

    // Select all remaining search results, keep three nonadjacent rows, then
    // delete the rest of the vault. The second pass uses the updated projection.
    ui.app.query = "row".into();
    for keep in [survivors.as_slice(), &[]] {
        frame(&mut ui, Vec::new());
        click(&mut ui, "全選");
        for id in keep {
            assert!(ui.app.selected.remove(id));
        }
        frame(&mut ui, Vec::new());
        click(&mut ui, "刪除");
        frame(&mut ui, Vec::new());
        let count = ui.app.visible_ids().len() - keep.len();
        assert_eq!(
            ui.points(&format!("刪除搜尋結果中選取的 {count} 個驗證器。"))
                .len(),
            1
        );
        click(&mut ui, "確認");
        wait_runtime(&mut ui);
        frame(&mut ui, Vec::new());
        assert!(ui.app.selected.is_empty());
        assert_eq!(ui.app.visible_ids(), keep);
        let saved = ui.current();
        saved.validate().unwrap();
        assert_eq!(saved.groups, vault.groups);
        assert_eq!(saved.authenticators.len(), keep.len());
        assert_eq!(saved.group_memberships.len(), keep.len());
        assert_eq!(&ui.app.model.snapshot(), saved);
    }
}
