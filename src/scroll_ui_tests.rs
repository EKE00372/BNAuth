use super::*;

fn ready_list() -> GroupUi {
    let mut ui = GroupUi::new();
    let vault = list_vault(1_000);
    ui.use_memory_vault(vault);
    ui.app.dialog = None;
    for _ in 0..3 {
        frame(&mut ui, Vec::new());
    }
    ui
}

fn frame(ui: &mut GroupUi, events: Vec<egui::Event>) {
    // Scroll tests advance 100 ms per frame, including the usual 40 ms.
    ui.time += 0.06;
    let mut input = lifecycle_ui_tests::viewport_input(ui, ui.size, false, false, false);
    input.events = events;
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .occluded = None;
    ui.app_frame(input);
}

fn settle(ui: &mut GroupUi) {
    for _ in 0..10 {
        frame(ui, Vec::new());
    }
}

fn scroll_down(ui: &mut GroupUi) {
    frame(ui, wheel_events(Pos2::new(100.0, 230.0), -100_000.0));
    settle(ui);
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

fn replace_query(ui: &mut GroupUi, query: &str) {
    let point = ui.point(&ui.app.query);
    click(ui, point);
    frame(
        ui,
        vec![
            key_event(
                egui::Key::A,
                true,
                egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
            ),
            egui::Event::Text(query.into()),
            key_event(egui::Key::A, false, egui::Modifiers::NONE),
        ],
    );
    assert_eq!(ui.app.query, query);
}

#[test]
fn search_query_history_keeps_scroll_state_bounded_without_saving() {
    let mut ui = ready_list();
    let original = ui.current().clone();
    let token = ui.app.model.change_token();
    ui.app.query = "row".into();
    frame(&mut ui, Vec::new());
    let count = ui.ctx.data(|data| data.count::<egui::scroll_area::State>());
    // Every value is a normal possible query, alternating populated and empty
    // results. No ScrollState or private library internals are manufactured.
    for index in 0..1_000 {
        ui.app.query = if index % 2 == 0 {
            format!("row {index:04}")
        } else {
            format!("not present {index}")
        };
        frame(&mut ui, Vec::new());
        assert_eq!(
            ui.ctx.data(|data| data.count::<egui::scroll_area::State>()),
            count
        );
        assert_eq!(ui.app.model.change_token(), token);
        let app = &ui.app.runtime.app;
        assert_eq!(app.current.as_deref(), Some(&original));
        assert!(!app.saving && !app.cleaning && !app.has_pending());
    }
}

#[test]
fn changed_query_resets_on_first_frame_and_unchanged_query_keeps_scroll() {
    let mut ui = ready_list();
    ui.app.query = "row".into();
    settle(&mut ui);
    scroll_down(&mut ui);
    assert!(!ui.points("Row 0999").is_empty());
    settle(&mut ui);
    assert!(!ui.points("Row 0999").is_empty());
    // Use the actual search TextEdit, including its changed response.
    replace_query(&mut ui, "row 0");
    assert!(!ui.points("Row 0000").is_empty());
    assert!(ui.points("Row 0999").is_empty());
    settle(&mut ui);
    assert!(!ui.points("Row 0000").is_empty());
    scroll_down(&mut ui);
    assert!(!ui.points("Row 0999").is_empty());
    // Editing a visible result that still matches must keep the current scroll.
    let previous_revision = ui.current().revision;
    let more = Pos2::new(ui.size.x - 36.0, ui.point("Row 0998").y + 29.0);
    click(&mut ui, more);
    let edit = ui.point("編輯");
    click(&mut ui, edit);
    let Some(Dialog::Edit {
        fields: EntryFields { name, .. },
        ..
    }) = &mut ui.app.dialog
    else {
        panic!("expected the selected search result's editor");
    };
    assert_eq!(name.as_str(), "Row 0998");
    name.push_str(" renamed");
    settle(&mut ui);
    let apply = ui.point("套用");
    click(&mut ui, apply);
    wait_runtime(&mut ui);
    settle(&mut ui);
    assert_eq!(ui.app.query, "row 0");
    assert!(!ui.points("Row 0998 renamed").is_empty());
    assert!(!ui.points("Row 0999").is_empty());
    assert_eq!(ui.current().revision, previous_revision + 1);
}

#[test]
fn ordinary_group_scroll_positions_survive_switching_and_search() {
    let mut ui = ready_list();
    let original = ui.current().clone();
    let token = ui.app.model.change_token();
    scroll_down(&mut ui);
    assert!(!ui.points("Row 0099").is_empty());
    ui.app.switch_group(original.groups[1].id);
    settle(&mut ui);
    assert!(!ui.points("Row 0100").is_empty());
    scroll_down(&mut ui);
    assert!(!ui.points("Row 0199").is_empty());
    ui.app.switch_group(original.groups[0].id);
    settle(&mut ui);
    assert!(!ui.points("Row 0099").is_empty());
    ui.app.query = "row".into();
    settle(&mut ui);
    scroll_down(&mut ui);
    assert!(!ui.points("Row 0999").is_empty());
    ui.app.switch_group(original.groups[1].id);
    settle(&mut ui);
    assert!(!ui.points("Row 0999").is_empty());
    ui.app.query.clear();
    settle(&mut ui);
    assert!(!ui.points("Row 0199").is_empty());
    ui.app.switch_group(original.groups[0].id);
    settle(&mut ui);
    assert!(!ui.points("Row 0099").is_empty());
    assert_eq!(ui.app.model.change_token(), token);
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
    assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
}
