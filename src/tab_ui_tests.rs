use super::group_ui_tests::{test_app, test_context, text_points};
use super::*;
use crate::test_support::{click_events, key_event, wheel_events};

struct TabUi {
    app: BnAuthApp,
    ctx: egui::Context,
    width: f32,
    time: f64,
    shapes: Vec<egui::epaint::ClippedShape>,
    header_rect: Rect,
}

impl TabUi {
    fn new(width: f32, group_count: usize) -> Self {
        let ctx = test_context();
        ctx.global_style_mut(|style| style.scroll_animation = egui::style::ScrollAnimation::none());
        let mut model = VaultModel::test_fixture();
        if group_count < model.groups.len() {
            while model.groups.len() > group_count {
                let group = model.groups.last().unwrap().id;
                let removed = model.filtered(group, "", false);
                model.delete_entries(&removed);
                model.delete_group(group).unwrap();
            }
        } else {
            while model.groups.len() < group_count {
                model
                    .add_group(&format!("測試{:02}", model.groups.len()))
                    .unwrap();
            }
        }
        let mut vault = model.snapshot();
        if group_count > 1 {
            vault.groups[1].name = "魔獸世界台服正式服公會團".into();
        }
        let model = VaultModel::from_snapshot(&vault);
        let mut ui = Self {
            app: test_app(model, 1_700_000_000_000),
            ctx,
            width,
            time: 0.0,
            shapes: Vec::new(),
            header_rect: Rect::NOTHING,
        };
        ui.settle(4);
        ui
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.04;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(self.width, 572.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let mut output = ctx.run_ui(input, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
            self.app.search(ui);
            self.header_rect = egui::Frame::NONE
                .show(ui, |ui| self.app.tabs(ui))
                .response
                .rect;
            self.app.footer(ui);
        });
        // This harness inspects paint shapes without a GPU texture consumer.
        output.textures_delta.clear();
        self.shapes = output.shapes;
    }

    fn settle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.frame(Vec::new());
        }
    }

    fn point(&self, label: &str) -> Option<Pos2> {
        text_points(&self.shapes, label).into_iter().next()
    }

    fn click(&mut self, point: Pos2) {
        for pressed in [true, false] {
            self.frame(click_events(point, egui::PointerButton::Primary, pressed));
        }
        self.settle(3);
    }

    fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::ModifiersChanged(modifiers),
                key_event(key, pressed, modifiers),
            ]);
        }
        self.frame(vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    }

    fn focus_tab(&mut self, point: Pos2) -> egui::Id {
        (0..16)
            .find_map(|_| {
                self.key(egui::Key::Tab, egui::Modifiers::NONE);
                let id = self.ctx.memory(|memory| memory.focused())?;
                self.ctx
                    .read_response(id)?
                    .rect
                    .contains(point)
                    .then_some(id)
            })
            .expect("tab must be reachable by keyboard")
    }

    fn context_menu(&mut self, group: &str, keyboard: Option<egui::Key>) {
        let point = self.point(group).unwrap();
        if let Some(key) = keyboard {
            let tab = self.focus_tab(point);
            self.key(
                key,
                if key == egui::Key::F10 {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                },
            );
            assert!(self.ctx.read_response(tab).unwrap().context_menu_opened());
        } else {
            for pressed in [true, false] {
                self.frame(click_events(point, egui::PointerButton::Secondary, pressed));
            }
        }
        self.settle(3);
        assert!(self.point("管理分組").is_some());
    }

    fn wheel(&mut self, vertical_delta: f32) {
        let point = Pos2::new(60.0, self.header_rect.center().y);
        self.frame(wheel_events(point, vertical_delta));
        self.settle(8);
    }
}

#[test]
fn tab_context_menu_supports_pointer_and_keyboard_without_changing_selection() {
    let mut ui = TabUi::new(600.0, 5);
    ui.context_menu("待整理", None);
    ui.click(ui.point("匯出別名資料表").unwrap());
    assert!(ui.app.dialog.is_none());
    ui.key(egui::Key::Escape, egui::Modifiers::NONE);
    let mut vault = ui.app.model.snapshot();
    vault.authenticators[1].alias = "另一筆".into();
    ui.app.model = VaultModel::from_snapshot(&vault);
    ui.app.runtime = crate::test_support::runtime(vault, 1_700_000_000_000);
    let selected = ui.app.model.entries[0].record.id;
    ui.app.selected.insert(selected);
    ui.app.query = "星港".into();
    let before = ui.app.runtime.app.current.clone();
    ui.context_menu("待整理", None);
    ui.click(ui.point("匯出別名資料表").unwrap());
    let Some(Dialog::Export(form)) = ui.app.dialog.take() else {
        panic!("Expected vault-wide alias export from an empty tab")
    };
    assert_eq!(
        form.format(),
        bnauth_adapters::export_file::Format::AliasJson
    );
    assert_eq!(ui.app.selected, BTreeSet::from([selected]));
    for group in ["待整理", "遊戲帳號"] {
        ui.context_menu(group, None);
        ui.click(ui.point("匯出此分組").unwrap());
        if group == "待整理" {
            assert!(ui.app.dialog.is_none());
            ui.key(egui::Key::Escape, egui::Modifiers::NONE);
        }
    }
    let Some(Dialog::Export(form)) = &ui.app.dialog else {
        panic!("Expected group export preview")
    };
    assert_eq!(form.format(), bnauth_adapters::export_file::Format::Group);
    assert_eq!(form.name(&ui.app.model), "遊戲帳號");
    assert_eq!(ui.app.group, ui.app.model.default_group());
    assert_eq!(ui.app.query, "星港");
    assert_eq!(ui.app.selected, BTreeSet::from([selected]));
    assert_eq!(ui.app.runtime.app.current, before);
    assert!(ui.app.runtime.export_job.is_none());
    assert_eq!(ui.app.runtime.sync_requests, 0);

    let mut ui = TabUi::new(600.0, 5);
    let selected = ui.app.model.entries[0].record.id;
    ui.app.selected.insert(selected);
    ui.app.query = "  ".into();
    let point = ui.point("遊戲帳號").unwrap();
    let tab = ui.focus_tab(point);

    ui.key(egui::Key::F10, egui::Modifiers::SHIFT);
    assert!(ui.ctx.read_response(tab).unwrap().context_menu_opened());
    assert!(ui.point("管理分組").is_some());
    ui.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(ui.point("管理分組").is_none());
    assert!(ui.ctx.memory(|memory| memory.has_focus(tab)));

    ui.key(egui::Key::Menu, egui::Modifiers::NONE);
    assert!(ui.point("管理分組").is_some());
    ui.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(matches!(ui.app.dialog, Some(Dialog::Groups { .. })));
    assert_eq!(ui.app.group, ui.app.model.default_group());
    assert_eq!(ui.app.query, "  ");
    assert_eq!(ui.app.selected, BTreeSet::from([selected]));
}

#[test]
fn search_disables_group_management_from_the_pointer_and_keyboard_until_cleared() {
    for keyboard in [None, Some(egui::Key::F10), Some(egui::Key::Menu)] {
        for (query, has_results) in [(" 星港 ", true), ("查無資料", false)] {
            let mut ui = TabUi::new(400.0, 35);
            if !has_results {
                ui.app.switch_group(ui.app.model.groups[1].id);
            }
            ui.app.query = query.into();
            ui.settle(2);
            assert_eq!(!ui.app.visible_ids().is_empty(), has_results);
            ui.context_menu("預設", keyboard);
            if keyboard.is_some() {
                let focused = ui.ctx.memory(|memory| memory.focused()).unwrap();
                let export = ui.point("匯出此分組").unwrap();
                assert!(ui.ctx.read_response(focused).unwrap().rect.contains(export));
            }
            ui.click(ui.point("管理分組").unwrap());
            assert!(ui.app.dialog.is_none());
            ui.key(egui::Key::Escape, egui::Modifiers::NONE);
            ui.click(ui.point("×").unwrap());
            assert!(ui.app.query.is_empty());
            ui.context_menu("預設", keyboard);
            ui.click(ui.point("管理分組").unwrap());
            assert!(matches!(ui.app.dialog, Some(Dialog::Groups { .. })));
        }
        let mut ui = TabUi::new(400.0, 35);
        ui.app.runtime.app.repository_state.read_only = true;
        ui.context_menu("預設", keyboard);
        ui.click(ui.point("管理分組").unwrap());
        assert!(ui.app.dialog.is_none());
    }
}

#[test]
fn long_names_and_many_groups_keep_the_header_inside_narrow_windows() {
    for width in [320.0, crate::runtime::MIN_WINDOW_WIDTH as f32] {
        let mut ui = TabUi::new(width, 35);
        assert!(
            ui.header_rect.right() <= width + 0.5,
            "{:?}",
            ui.header_rect
        );
        assert!(ui.header_rect.height() <= 44.0, "{:?}", ui.header_rect);
        assert!(ui.point("←").is_some());
        assert!(ui.point("→").is_some());
        ui.click(Pos2::new(width - 18.0, ui.header_rect.center().y));
        assert_eq!(ui.app.runtime.sync_requests, 1);
    }
}

#[test]
fn arrows_reveal_the_last_tab_and_allow_switching_to_it() {
    let mut ui = TabUi::new(320.0, 20);
    assert!(ui.point("測試19").is_none());
    for _ in 0..25 {
        if ui.point("測試19").is_some() {
            break;
        }
        ui.click(ui.point("→").expect("Overflow must show a right arrow"));
    }
    assert_eq!(
        ui.app.group,
        ui.app.model.default_group(),
        "Scrolling alone must not switch groups"
    );
    ui.click(
        ui.point("測試19")
            .expect("The last group must be reachable"),
    );
    assert_eq!(ui.app.group, ui.app.model.groups[19].id);
    assert!(ui.point("總共 29 個，本組 0 個").is_some());
}

#[test]
fn vertical_wheel_over_tabs_scrolls_horizontally() {
    let mut ui = TabUi::new(400.0, 35);
    assert!(ui.point("測試34").is_none());
    for _ in 0..15 {
        if ui.point("測試34").is_some() {
            break;
        }
        ui.wheel(-400.0);
    }
    assert!(
        ui.point("測試34").is_some(),
        "Vertical wheel must reach the last group"
    );
    assert_eq!(ui.app.group, ui.app.model.default_group());
}

#[test]
fn selecting_a_hidden_group_reveals_it_without_overriding_later_user_scroll() {
    let mut ui = TabUi::new(320.0, 20);
    ui.app.switch_group(ui.app.model.groups[19].id);
    ui.settle(5);
    assert!(ui.point("測試19").is_some());
    for _ in 0..15 {
        if ui.point("預設").is_some() {
            break;
        }
        ui.wheel(400.0);
    }
    ui.settle(12);
    assert_eq!(ui.app.group, ui.app.model.groups[19].id);
    assert!(ui.point("總共 29 個，本組 0 個").is_some());
    assert!(
        ui.point("預設").is_some(),
        "User scrolling must not snap back to the active tab"
    );
    assert!(ui.point("測試19").is_none());
}

#[test]
fn arrows_disappear_when_all_tabs_fit() {
    let mut ui = TabUi::new(400.0, 1);
    assert!(ui.point("預設").is_some());
    assert!(ui.point("←").is_none());
    assert!(ui.point("→").is_none());
    ui.wheel(-400.0);
    assert!(ui.point("預設").is_some());
    assert_eq!(ui.app.group, ui.app.model.default_group());
}

#[test]
fn tab_labels_align_with_controls_below_search() {
    for width in [320.0, crate::runtime::MIN_WINDOW_WIDTH as f32] {
        let mut ui = TabUi::new(width, 20);
        assert!(ui.point("8").is_none(), "Tabs must not show counts");
        assert!(ui.point("12").is_none(), "Tabs must not show counts");
        assert!(ui.point("總共 29 個，本組 8 個").is_some());
        let label = ui.point("預設").unwrap();
        assert!(ui.point("根據名稱或別名查找").unwrap().y < ui.header_rect.top());
        let left = ui.point("←").unwrap();
        let right = ui.point("→").unwrap();
        assert!((left.x - right.x).abs() < 0.1);
        assert!(left.y < right.y);
        let arrow = Pos2::new(left.x, (left.y + right.y) / 2.0);
        assert!(
            (label.y - arrow.y).abs() <= 3.1,
            "Tab and controls are misaligned: {label:?}, {arrow:?}"
        );
        let mut underlines = 0;
        for shape in &ui.shapes {
            if let egui::Shape::LineSegment { points, stroke } = &shape.shape
                && stroke.color == ACCENT
                && (points[0].y - points[1].y).abs() < 0.1
            {
                underlines += 1;
                assert!(
                    points.iter().all(|point| ui.header_rect.contains(*point)),
                    "Underline extends beyond the header: {points:?} vs {:?}",
                    ui.header_rect
                );
            }
        }
        assert_eq!(underlines, 1);

        let before = ui.point("遊戲帳號").unwrap();
        let group = ui.app.model.groups[2].id;
        ui.app.model.move_group(group, -1).unwrap();
        ui.settle(1);
        assert!(ui.point("遊戲帳號").unwrap().x < before.x);
        ui.app.model.rename_group(group, "已改組名").unwrap();
        ui.settle(1);
        assert!(ui.point("已改組名").is_some());
    }
}
