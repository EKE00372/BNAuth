use super::*;
use crate::test_support::{click_events, drain_memory_app, key_event, wheel_events};

#[path = "add_ui_test_support.rs"]
mod add_ui_test_support;

#[path = "lifecycle_ui_tests.rs"]
mod lifecycle_ui_tests;

#[path = "scroll_ui_tests.rs"]
mod scroll_ui_tests;

#[path = "delete_batch_ui_tests.rs"]
mod delete_batch_ui_tests;

#[path = "editor_state_tests.rs"]
mod editor_state_tests;

#[path = "input_limit_tests.rs"]
mod input_limit_tests;

#[path = "material_input_tests.rs"]
mod material_input_tests;

#[path = "email_recovery_tests.rs"]
mod email_recovery_tests;

#[path = "create_bind_ui_tests.rs"]
mod create_bind_ui_tests;

#[path = "xml_export_ui_tests.rs"]
mod xml_export_ui_tests;

#[path = "group_import_ui_tests.rs"]
mod group_import_ui_tests;

#[path = "full_restore_ui_tests.rs"]
mod full_restore_ui_tests;

#[path = "shared_clock_ui_tests.rs"]
mod shared_clock_ui_tests;

struct GroupUi {
    app: BnAuthApp,
    ctx: egui::Context,
    time: f64,
    size: Vec2,
    shapes: Vec<egui::epaint::ClippedShape>,
    passes: usize,
    view: TestView,
}

enum TestView {
    Dialog,
    List,
    Saving,
}

const IMPORT_TEST_TIME: i64 = 1_800_000_000_000;
const MINIMUM_SIZE: Vec2 = Vec2::new(
    crate::runtime::MIN_WINDOW_WIDTH as f32,
    crate::runtime::MIN_WINDOW_HEIGHT as f32,
);

fn import_draft(group: uuid::Uuid) -> crate::runtime::ImportForm {
    let mut form = crate::runtime::ImportForm::new(group);
    form.fields.name = "人工匯入草稿".into();
    form.fields.description = "外點及Escape後仍須保留".into();
    form.secret = "3132333435363738393031323334353637383930".into();
    form.serial = "US-1234-5678-9012".into();
    form.restore = "AB12CD34EF".into();
    form
}

fn list_vault(count: usize) -> bnauth_core::VaultSnapshot {
    let mut vault = bnauth_core::VaultSnapshot::new_empty();
    for group in 1..count.div_ceil(100) as u32 {
        crate::test_support::add_group(&mut vault, &format!("Group {group}"));
    }
    let mut record =
        crate::test_support::record("Row", "", "3132333435363738393031323334353637383930");
    for index in 0..count {
        let mut secret = [0; 20];
        secret[..8].copy_from_slice(&(index as u64 + 1).to_le_bytes());
        record.id = uuid::Uuid::new_v4();
        record.name = format!("Row {index:04}");
        record.secret = bnauth_core::Secret::from_bytes(secret);
        vault.append_authenticator(
            record.clone(),
            vault.groups[index / 100].id,
            (index % 100) as u32,
        );
    }
    vault.validate().unwrap();
    vault
}

fn wait_runtime(ui: &mut GroupUi) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.app.poll_runtime(&ui.ctx);
        let app = &ui.app.runtime.app;
        if app.phase != bnauth_app::Phase::Loading && !app.saving && !app.cleaning {
            break;
        }
        assert!(Instant::now() < deadline, "worker did not finish");
        std::thread::yield_now();
    }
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

#[cfg(windows)]
struct DiskVault {
    path: std::path::PathBuf,
    permissions: std::fs::Permissions,
    original: bnauth_core::VaultSnapshot,
}

#[cfg(windows)]
impl DiskVault {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("BNAuth-add-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("BNAuth.bnauth");
        let (mut repo, _) = bnauth_adapters::storage::Repository::open(path.clone()).unwrap();
        let original = repo
            .commit(&bnauth_core::VaultSnapshot::new_empty())
            .unwrap()
            .snapshot;
        let permissions = std::fs::metadata(&path).unwrap().permissions();
        assert!(!permissions.readonly());
        Self {
            path,
            permissions,
            original,
        }
    }

    fn open(&self, draw: fn(&mut GroupUi)) -> GroupUi {
        let mut ui = GroupUi::new();
        ui.app.dialog = None;
        let path = self.path.clone();
        ui.app.runtime.path = path.clone();
        ui.app.runtime.app = bnauth_app::Application::start(Box::new(move || {
            let (repo, snapshot) = bnauth_adapters::storage::Repository::open(path.clone())?;
            Ok((Box::new(crate::runtime::DiskRepository(repo)), snapshot))
        }));
        wait_runtime(&mut ui);
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&self.original));
        assert!(ui.app.runtime.app.repository_state.allows_growth());
        for _ in 0..3 {
            draw(&mut ui);
        }
        ui
    }

    fn set_read_only(&self, read_only: bool) {
        let mut permissions = self.permissions.clone();
        if read_only {
            permissions.set_readonly(true);
        }
        std::fs::set_permissions(&self.path, permissions).unwrap();
        assert_eq!(
            std::fs::metadata(&self.path)
                .unwrap()
                .permissions()
                .readonly(),
            read_only
        );
    }

    fn assert_add_blocked(&self, ui: &GroupUi) {
        let runtime = &ui.app.runtime;
        assert!(runtime.app.repository_state.read_only);
        assert!(!runtime.app.repository_state.growth_limited);
        assert!(runtime.add_check.is_none());
        assert!(!runtime.app.has_pending() && !runtime.app.saving);
        assert!(ui.app.dialog.is_none());
        for label in ["從密鑰恢復", "從 Email 恢復", "建立並綁定"] {
            assert!(ui.points(label).is_empty(), "{label}");
        }
        assert_eq!(ui.points(READ_ONLY_UPDATE_NOTICE).len(), 1);
        assert!(text_is_red(ui, READ_ONLY_UPDATE_NOTICE));
        assert_eq!(ui.points("重新讀取").len(), 1);
        assert_eq!(runtime.app.current.as_deref(), Some(&self.original));
        assert_eq!(
            std::fs::read(&self.path).unwrap(),
            *bnauth_adapters::native::encode(&self.original).unwrap()
        );
    }
}

#[cfg(windows)]
impl Drop for DiskVault {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.path, self.permissions.clone());
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(self.path.parent().unwrap());
    }
}

#[test]
fn large_search_renders_visible_rows_and_reuses_codes_until_scrolling_or_time_step_changes() {
    let mut ui = GroupUi::new();
    ui.use_memory_vault(list_vault(1_000));
    ui.view = TestView::List;
    ui.app.dialog = None;
    ui.app.query = "row".into();
    ui.advance(4);
    assert_eq!(ui.app.visible_ids().len(), 1000);
    assert!(!ui.points("Row 0000").is_empty());
    assert!(ui.points("Row 0999").is_empty());
    let calculations = ui.app.otp_cache.calculations;
    assert!(
        calculations > 0 && calculations < 20,
        "calculated {calculations} rows"
    );
    ui.advance(10);
    assert_eq!(ui.app.otp_cache.calculations, calculations);
    ui.frame(wheel_events(Pos2::new(100.0, 200.0), -100_000.0));
    ui.advance(30);
    assert!(ui.points("Row 0000").is_empty());
    assert!(!ui.points("Row 0999").is_empty());
    let scrolled = ui.app.otp_cache.calculations;
    assert!(
        scrolled > calculations && scrolled < 100,
        "calculated {scrolled} rows while scrolling"
    );
    ui.app.runtime.frame_time += 30_000;
    ui.frame(Vec::new());
    assert!(ui.app.otp_cache.calculations > scrolled);
    ui.app.query = "row 0000".into();
    ui.advance(4);
    let matching = ui.app.visible_ids();
    assert_eq!(matching.len(), 1);
    assert!(!ui.points("Row 0000").is_empty());
    ui.view = TestView::Dialog;
    ui.app.edit(&ui.ctx, Some(matching[0]));
    let Some(Dialog::Edit {
        fields: EntryFields { name, .. },
        ..
    }) = &mut ui.app.dialog
    else {
        panic!("expected the search result's editor");
    };
    *name = "Changed name".into();
    ui.advance(3);
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    ui.view = TestView::List;
    ui.advance(4);
    assert!(ui.app.visible_ids().is_empty());
    assert!(!ui.points("沒有符合的驗證器").is_empty());
    ui.app.query.clear();
    ui.app.group = ui.app.model.default_group();
    ui.frame(Vec::new());
    assert_eq!(ui.app.visible_ids().len(), 100);
}

#[test]
fn search_group_labels_reflow_and_follow_moves_renames_and_reload() {
    let mut ui = GroupUi::new();
    let mut model = VaultModel::from_snapshot(&bnauth_core::VaultSnapshot::new_empty());
    // The full group list must wrap inside the tooltip at the minimum window size.
    let name = "國際戰網遊戲角色帳號";
    let source = model.add_group(name).unwrap();
    let target = model.add_group("常用").unwrap();
    let id = model.add_test_entry("Only", "", model.default_group());
    model.copy_entry_at(0, source).unwrap();
    let other_groups = ["亞洲伺服器角色分組", "歐洲伺服器角色分組"];
    for group in other_groups {
        let group = model.add_group(group).unwrap();
        model.copy_entry_at(0, group).unwrap();
    }
    let suffix = other_groups.join("／");
    ui.use_memory_vault(model.snapshot());
    ui.app.dialog = None;
    ui.view = TestView::List;
    ui.app.query = "Only".into();
    ui.size = MINIMUM_SIZE * 2.0;
    let label = format!("預設／{name}／{suffix}");
    for scale in [1.0, 2.0] {
        ui.frame_scaled(Vec::new(), scale);
        assert!(ui.shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Text(t) if t.galley.text() == label && t.galley.elided == (scale == 2.0)
        )));
    }
    let point = ui.point("Only");
    ui.frame_scaled(vec![egui::Event::PointerMoved(point)], 2.0);
    for _ in 0..25 {
        ui.frame_scaled(Vec::new(), 2.0);
    }
    let hint = format!("Only\n分組：{label}");
    let screen = Rect::from_min_size(Pos2::ZERO, MINIMUM_SIZE);
    assert_eq!(ui.ctx.global_style().spacing.tooltip_width, 380.0);
    assert!(ui.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(t) if t.galley.text() == hint
            && !t.galley.elided
            && t.galley.rect.width() <= 380.0
            && screen.intersect(shape.clip_rect).contains_rect(t.galley.rect.translate(t.pos.to_vec2()))
    )));

    ui.app.query.clear();
    ui.app.switch_group(source);
    ui.frame(Vec::new());
    ui.app
        .transfer_to_group(GroupTransfer::Move(0), target)
        .unwrap();
    wait_runtime(&mut ui);
    ui.app.query = "Only".into();
    ui.frame(Vec::new());
    assert!(!ui.points(&format!("預設／常用／{suffix}")).is_empty());

    // The memory repository reopens the original memberships with the same IDs.
    ui.app.reload_with_clock_cancel().unwrap();
    wait_runtime(&mut ui);
    ui.frame(Vec::new());
    assert_eq!(ui.app.visible_ids(), [id]);
    assert!(!ui.points(&label).is_empty());
    ui.app.query.clear();
    ui.frame(Vec::new());
    ui.view = TestView::Dialog;
    ui.open(Dialog::groups(&ui.app.model));
    ui.edit_group(source);
    ui.type_text("新名稱");
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    ui.view = TestView::List;
    ui.app.query = "Only".into();
    ui.frame(Vec::new());
    assert!(!ui.points(&format!("預設／新名稱／{suffix}")).is_empty());
}

impl GroupUi {
    fn current(&self) -> &bnauth_core::VaultSnapshot {
        self.app.runtime.app.current.as_deref().unwrap()
    }

    fn saved_vault(&self) -> &bnauth_core::VaultSnapshot {
        let saved = self.current();
        assert_eq!(&self.app.model.snapshot(), saved);
        saved
    }

    fn first_code(&mut self) -> (String, usize) {
        let code = self
            .app
            .otp_cache
            .code(&self.app.model.entries[0].record, IMPORT_TEST_TIME);
        (code, self.app.otp_cache.calculations)
    }

    fn discard_unchanged(&mut self, original: &bnauth_core::VaultSnapshot) {
        let token = self.app.model.change_token();
        let cached = self.first_code();
        self.click(self.point("放棄"));
        assert!(self.app.runtime.pending_save.is_none());
        self.app.poll_runtime(&self.ctx);
        let app = &self.app.runtime.app;
        assert!(!app.has_pending() && !app.saving);
        assert_eq!(app.current.as_deref(), Some(original));
        assert_eq!(self.app.model.change_token(), token);
        assert_eq!(self.first_code(), cached);
    }
}

#[test]
fn discarding_failed_group_changes_keeps_original_rows_and_allows_close() {
    let mut ui = GroupUi::new();
    let mut vault = bnauth_core::VaultSnapshot::new_empty();
    crate::test_support::add_sample(&mut vault, 0, "既有驗證器", "");
    ui.use_memory_vault(vault);
    let _gate =
        lifecycle_ui_tests::repository_mode(&mut ui, lifecycle_ui_tests::SaveMode::DiscardResidue);
    let cached = ui.first_code();
    let token = ui.app.model.change_token();
    ui.open(Dialog::groups(&ui.app.model));
    ui.click(ui.point("輸入名稱後按 Enter 新增"));
    ui.type_text("不能保存的分組");
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    assert!(ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.model.change_token(), token);
    ui.view = TestView::Saving;
    ui.advance(3);
    assert!(!ui.points(bnauth_core::WRITE_FAILED_NOTICE).is_empty());
    ui.click(ui.point("放棄"));
    assert_eq!(ui.app.model.groups.len(), 1);
    assert_eq!(ui.app.model.change_token(), token);
    assert_eq!(ui.first_code(), cached);
    let app = &ui.app.runtime.app;
    assert_eq!(&ui.app.model.snapshot(), app.current.as_deref().unwrap());
    assert!(!app.has_pending());
    assert!(!app.repository_state.needs_attention());
    assert!(app.error.is_none());
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let mut frame = eframe::Frame::_new_kittest();
    let output = ui.ctx.run_ui(input, |root| {
        eframe::App::logic(&mut ui.app, root.ctx(), &mut frame);
    });
    assert!(
        !output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::CancelClose)
    );
    assert!(ui.app.runtime.close_requested);
}

pub(super) fn test_context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_fonts(APP_FONTS.clone());
    let mut style = egui::Style {
        animation_time: 0.0,
        ..Default::default()
    };
    configure_spacing(&mut style);
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(13.0));
    ctx.set_global_style(style);
    ctx
}

pub(super) fn test_app(model: VaultModel, time: i64) -> BnAuthApp {
    let group = model.default_group();
    let runtime = crate::test_support::runtime(model.snapshot(), time);
    BnAuthApp {
        window_chrome: crate::window_chrome::WindowChrome::default(),
        otp_cache: crate::otp_cache::OtpCache::default(),
        projection: EntryProjection::default(),
        model,
        group,
        query: String::new(),
        selected: BTreeSet::new(),
        dialog: None,
        notifications: crate::notifications::Notifications::default(),
        runtime,
        drag_origin: None,
        dragging: None,
        drop: None,
        tab_reveal: Some(group),
        tab_scroll: None,
    }
}

pub(super) fn text_points(shapes: &[egui::epaint::ClippedShape], label: &str) -> Vec<Pos2> {
    fn visit(shape: &egui::Shape, clip: Rect, label: &str, out: &mut Vec<Pos2>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                let center = text.pos + text.galley.rect.center().to_vec2();
                if clip.contains(center) {
                    out.push(center);
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, clip, label, out);
                }
            }
            _ => {}
        }
    }
    let mut points = Vec::new();
    for shape in shapes {
        visit(&shape.shape, shape.clip_rect, label, &mut points);
    }
    points
}

impl GroupUi {
    fn recovery_in_progress(&self) -> bool {
        matches!(&self.app.dialog, Some(Dialog::EmailRecovery(form)) if form.in_progress())
    }

    fn bind_in_progress(&self) -> bool {
        matches!(&self.app.dialog, Some(Dialog::CreateBind(form)) if form.in_progress())
    }

    fn submit_group(&mut self, name: &str) -> uuid::Uuid {
        let mut draft = self.app.model.group_draft();
        let id = draft.add_group(name).unwrap();
        self.app.save_groups(&draft).unwrap();
        id
    }

    fn new() -> Self {
        let ctx = test_context();
        let model = VaultModel::test_fixture();
        let mut groups = Dialog::groups(&model);
        if let Dialog::Groups { name, .. } = &mut groups {
            *name = "新增草稿".into();
        }
        let mut app = test_app(model, IMPORT_TEST_TIME);
        app.dialog = Some(groups);
        let mut ui = Self {
            app,
            ctx,
            time: 0.0,
            size: Vec2::new(400.0, 860.0),
            shapes: Vec::new(),
            passes: 0,
            view: TestView::Dialog,
        };
        ui.advance(4);
        ui
    }

    fn input(&mut self, size: Vec2, events: Vec<egui::Event>) -> egui::RawInput {
        self.time += 0.04;
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(self.time),
            events,
            ..Default::default()
        }
    }

    fn app_frame(&mut self, input: egui::RawInput) -> egui::FullOutput {
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = self.ctx.run_ui(input, |root| {
            eframe::App::logic(&mut self.app, root.ctx(), &mut frame);
            eframe::App::ui(&mut self.app, root, &mut frame);
        });
        output.textures_delta.clear();
        self.shapes = std::mem::take(&mut output.shapes);
        output
    }

    fn advance(&mut self, frames: usize) {
        for _ in 0..frames {
            self.frame(Vec::new());
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.frame_scaled(events, 1.0);
    }

    fn frame_scaled(
        &mut self,
        events: Vec<egui::Event>,
        native_scale: f32,
    ) -> egui::PlatformOutput {
        let mut input = self.input(self.size / native_scale, events);
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(native_scale);
        let ctx = self.ctx.clone();
        let mut output = ctx.run_ui(input, |ui| match self.view {
            TestView::Dialog => self.app.show_dialog(ui.ctx()),
            TestView::List => {
                self.app.entry_list(ui);
            }
            TestView::Saving => self.app.saving_ui(ui),
        });
        // This harness inspects paint shapes without a GPU texture consumer.
        output.textures_delta.clear();
        self.passes = output.platform_output.num_completed_passes;
        self.shapes = output.shapes;
        output.platform_output
    }

    fn open(&mut self, dialog: Dialog) {
        self.app.open_dialog(&self.ctx, dialog);
        self.advance(4);
    }

    fn many_groups() -> Self {
        let mut ui = Self::new();
        while ui.app.model.groups.len() < 35 {
            let name = format!("填充分組{}", ui.app.model.groups.len());
            ui.app.model.add_group(&name).unwrap();
        }
        ui.use_memory_vault(ui.app.model.snapshot());
        ui.size = MINIMUM_SIZE;
        ui.open(Dialog::groups(&ui.app.model));
        ui
    }

    fn scroll_dialog(&mut self, body: Pos2, delta: f32) {
        self.frame(wheel_events(body, delta));
        self.settle_scroll();
    }

    fn settle_scroll(&mut self) {
        self.advance(24);
    }

    fn use_memory_vault(
        &mut self,
        vault: bnauth_core::VaultSnapshot,
    ) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
        self.app.model = VaultModel::from_snapshot(&vault);
        self.app.group = self.app.model.default_group();
        self.app.tab_reveal = Some(self.app.group);
        // Fixture replacement starts a fresh model whose token may match the
        // previous one; unlike a production reload it does not apply_snapshot.
        self.app.projection = EntryProjection::default();
        let (runtime, commits) = crate::test_support::counted_runtime(vault, IMPORT_TEST_TIME);
        self.app.runtime = runtime;
        commits
    }

    fn import(&self) -> &crate::runtime::ImportForm {
        match self.app.dialog.as_ref() {
            Some(Dialog::Import(form)) => form,
            _ => panic!("Expected import input or preview"),
        }
    }

    fn assert_preview_code(&self, secret: &bnauth_core::Secret) {
        let code = bnauth_core::totp(secret, self.app.runtime.frame_time).unwrap();
        assert_eq!(
            self.points(&format!("{} {}", &code[..4], &code[4..])).len(),
            1
        );
    }

    fn points(&self, label: &str) -> Vec<Pos2> {
        text_points(&self.shapes, label)
    }

    fn point(&self, label: &str) -> Pos2 {
        *self
            .points(label)
            .first()
            .unwrap_or_else(|| panic!("No visible text: {label}"))
    }

    fn text_bottom_relative_to_clip(&self, label: &str) -> f32 {
        fn find(shape: &egui::Shape, clip: Rect, label: &str) -> Option<f32> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    clip.intersects(rect)
                        .then_some(rect.bottom() - clip.bottom())
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().find_map(|shape| find(shape, clip, label))
                }
                _ => None,
            }
        }
        self.shapes
            .iter()
            .find_map(|shape| find(&shape.shape, shape.clip_rect, label))
            .unwrap_or_else(|| panic!("Expected a painted, visible label: {label}"))
    }

    fn dialog_content_rect(&self) -> Rect {
        let dialog = self.app.dialog.as_ref().expect("Expected an open dialog");
        let id = egui::Id::unique(("dialog", std::mem::discriminant(dialog)));
        let outer = self
            .ctx
            .memory(|memory| memory.area_rect(id))
            .expect("Expected the modal's actual area bounds");
        // Modal uses Frame::popup by default. Its area includes the frame's
        // margin/stroke; the header must align with the inner content bounds.
        outer - egui::Frame::popup(&self.ctx.global_style()).total_margin()
    }

    fn group_point(&self, id: uuid::Uuid) -> Pos2 {
        if matches!(&self.app.dialog, Some(Dialog::Groups { rename: Some(edit), .. }) if edit.id == id)
        {
            return self
                .ctx
                .read_response(DialogEditor::GroupRename.id())
                .unwrap()
                .rect
                .center();
        }
        self.point(&format!(
            "{}  ({})",
            self.group_draft().group_name(id).unwrap(),
            self.app.model.group_count(id)
        ))
    }

    fn find_action_point(&self, id: uuid::Uuid, label: &str) -> Option<Pos2> {
        let row_y = self.group_point(id).y;
        self.points(label)
            .into_iter()
            .min_by(|a, b| (a.y - row_y).abs().total_cmp(&(b.y - row_y).abs()))
            .filter(|p| (p.y - row_y).abs() < 10.0)
    }

    fn action_point(&self, id: uuid::Uuid, label: &str) -> Pos2 {
        self.find_action_point(id, label)
            .unwrap_or_else(|| panic!("No {label} button for group {id}"))
    }

    fn click(&mut self, point: Pos2) {
        for pressed in [true, false] {
            self.frame(click_events(point, egui::PointerButton::Primary, pressed));
        }
        self.frame(Vec::new());
    }

    fn edit_group(&mut self, id: uuid::Uuid) {
        // Separate this gesture from any earlier single/double click.
        self.time += 0.5;
        self.frame(Vec::new());
        let point = self.group_point(id);
        self.click(point);
        self.click(point);
        self.frame(Vec::new());
        assert_eq!(self.rename().id, id);
        assert!(self.ctx.memory(|memory| memory.focused()).is_some());
    }

    fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.frame(vec![key_event(key, pressed, egui::Modifiers::NONE)]);
        }
        self.frame(Vec::new());
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.into())]);
    }

    fn has_invalid_border(&self, editor: DialogEditor) -> bool {
        let field = self.ctx.read_response(editor.id()).unwrap().rect;
        self.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Rect(rect) if rect.rect == field && rect.stroke.color == RED
        ))
    }

    fn rename(&self) -> &GroupRename {
        match self.app.dialog.as_ref() {
            Some(Dialog::Groups {
                rename: Some(edit), ..
            }) => edit,
            _ => panic!("Expected an active inline rename in Groups"),
        }
    }

    fn assert_idle_groups(&self) {
        assert!(matches!(
            self.app.dialog,
            Some(Dialog::Groups { rename: None, .. })
        ));
    }

    fn group_draft(&self) -> &GroupDraft {
        match &self.app.dialog {
            Some(Dialog::Groups { draft, .. }) => draft,
            _ => panic!("Expected open group management"),
        }
    }

    fn order(&self) -> Vec<uuid::Uuid> {
        self.group_draft()
            .groups
            .iter()
            .map(|group| group.id)
            .collect()
    }
}

#[test]
fn about_github_click_requests_native_open_without_changing_data() {
    let mut ui = GroupUi::new();
    let original = ui.app.model.snapshot();
    let token = ui.app.model.change_token();
    ui.open(Dialog::Info);
    let url = "https://github.com/EKE00372/BNAuth";
    let point = ui.point(url);
    let mut requests = Vec::new();
    for pressed in [true, false] {
        let output = ui.frame_scaled(
            click_events(point, egui::PointerButton::Primary, pressed),
            1.0,
        );
        requests.extend(
            output
                .commands
                .into_iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::OpenUrl(request) => Some(request.url),
                    _ => None,
                }),
        );
    }
    assert_eq!(requests, vec![url]);
    assert!(matches!(ui.app.dialog, Some(Dialog::Info)));
    assert_eq!(ui.app.model.change_token(), token);
    assert_eq!(ui.app.model.snapshot(), original);
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
    assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
}

#[test]
fn single_click_stays_put_double_click_selects_inline_name_and_enter_stages_rename() {
    let mut ui = GroupUi::new();
    let main = ui.app.model.groups[1].id;
    ui.click(ui.group_point(main));
    ui.assert_idle_groups();
    assert_eq!(ui.app.group, ui.app.model.default_group());
    ui.edit_group(main);
    ui.type_text("改名主帳號");
    // Text input replaces the whole original name, proving focus and select-all.
    assert_eq!(ui.rename().name, "改名主帳號");
    assert_eq!(ui.app.model.group_name(main), Some("主帳號"));
    if let Some(Dialog::Groups { name, .. }) = &ui.app.dialog {
        assert_eq!(name, "新增草稿");
    }
    ui.key(egui::Key::Enter);
    ui.assert_idle_groups();
    assert_eq!(ui.group_draft().group_name(main), Some("改名主帳號"));
    assert_eq!(ui.app.model.group_name(main), Some("主帳號"));
    assert_eq!(ui.app.group, ui.app.model.default_group());
    assert_eq!(ui.app.model.groups.len(), 5);
}

#[test]
fn escape_discards_inline_draft_without_closing_management() {
    let mut ui = GroupUi::new();
    let spare = ui.app.model.groups[3].id;
    ui.edit_group(spare);
    ui.type_text("不應保存");
    ui.key(egui::Key::Escape);
    ui.assert_idle_groups();
    assert_eq!(ui.app.model.group_name(spare), Some("備用"));
    ui.key(egui::Key::Escape);
    ui.assert_idle_groups();
}

#[test]
fn backdrop_keeps_invalid_inline_draft_and_sorting_still_validates_it() {
    let mut ui = GroupUi::new();
    let order = ui.order();
    ui.edit_group(order[2]);
    ui.type_text("主帳號");
    ui.click(Pos2::new(5.0, 5.0));
    assert_eq!(ui.rename().id, order[2]);
    assert!(ui.rename().error.duplicate && ui.rename().error.message.is_none());
    ui.click(ui.action_point(order[1], "↓"));
    assert_eq!(ui.order(), order);
    assert_eq!(ui.group_draft().group_name(order[2]), Some("遊戲帳號"));
    assert_eq!(ui.app.model.group_name(order[2]), Some("遊戲帳號"));
    assert!(ui.rename().error.duplicate && ui.rename().error.message.is_none());
}

#[test]
fn empty_name_blocks_deleting_another_group_and_adding_a_group() {
    let mut ui = GroupUi::new();
    let groups = ui.app.model.groups.clone();
    ui.edit_group(groups[3].id);
    ui.key(egui::Key::Backspace);
    assert!(ui.rename().name.is_empty());
    ui.click(ui.action_point(groups[4].id, "刪除"));
    assert!(ui.rename().error.message.is_some());
    assert_eq!(ui.group_draft().groups, groups);
    assert_eq!(ui.app.model.groups, groups);
    ui.click(ui.point("新增草稿"));
    ui.key(egui::Key::Enter);
    assert!(ui.rename().error.message.is_some());
    assert_eq!(ui.app.model.groups, groups);
}

#[test]
fn sorting_above_and_below_editor_commits_the_correct_group_first() {
    for (editing, moving, arrow, positions) in
        [(3, 1, "↓", [0, 2, 1, 3, 4]), (1, 3, "↑", [0, 1, 3, 2, 4])]
    {
        let mut ui = GroupUi::new();
        let order = ui.order();
        let expected_order = positions.map(|index| order[index]);
        let name = format!("已改名{editing}");
        let editing = order[editing];
        ui.edit_group(editing);
        ui.type_text(&name);
        ui.click(ui.action_point(order[moving], arrow));
        ui.assert_idle_groups();
        assert_eq!(ui.group_draft().group_name(editing), Some(name.as_str()));
        assert_ne!(ui.app.model.group_name(editing), Some(name.as_str()));
        assert_eq!(ui.order(), expected_order);
        let at_edge = if arrow == "↑" {
            expected_order[1]
        } else {
            *expected_order.last().unwrap()
        };
        ui.click(ui.action_point(at_edge, arrow));
        assert_eq!(ui.order(), expected_order);
        assert!(
            matches!(&ui.app.dialog, Some(Dialog::Groups { error, .. }) if error.message.is_none())
        );
    }
}

#[test]
fn enter_adds_group_clears_draft_and_keeps_focus_for_the_next_group() {
    let mut ui = GroupUi::many_groups();
    let body = ui.group_point(ui.app.model.default_group());
    ui.scroll_dialog(body, -1800.0);
    assert!(ui.points("新增").is_empty());
    assert!(ui.points("返回").is_empty());
    ui.click(ui.point("輸入名稱後按 Enter 新增"));
    ui.type_text("新增草稿");
    ui.key(egui::Key::Enter);
    ui.settle_scroll();
    ui.assert_idle_groups();
    assert_eq!(ui.group_draft().groups.len(), 36);
    assert_eq!(ui.group_draft().groups.last().unwrap().name, "新增草稿");
    assert!(
        matches!(ui.app.dialog, Some(Dialog::Groups { ref name, ref error, .. }) if name.is_empty() && !error.duplicate && error.message.is_none())
    );
    let assert_visible_input = |ui: &GroupUi| {
        let field = ui
            .ctx
            .read_response(DialogEditor::NewGroupName.id())
            .unwrap();
        assert!(field.has_focus());
        assert!(field.interact_rect.contains_rect(field.rect.shrink(1.0)));
    };
    assert_visible_input(&ui);

    // No second click. Apply must bring the duplicate back into view after a manual scroll.
    ui.type_text("新增草稿");
    ui.scroll_dialog(body, 1800.0);
    assert!(ui.points("新增草稿").is_empty());
    ui.click(ui.point("套用"));
    ui.settle_scroll();
    assert_visible_input(&ui);
    assert_eq!(ui.points("新增草稿").len(), 1);
    assert!(ui.has_invalid_border(DialogEditor::NewGroupName));
    assert_eq!(ui.group_draft().groups.len(), 36);
    assert_eq!(ui.app.model.groups.len(), 35);
    assert!(!ui.app.runtime.app.has_pending());

    ui.key(egui::Key::End);
    ui.type_text("2");
    assert!(!ui.has_invalid_border(DialogEditor::NewGroupName));
    ui.key(egui::Key::Enter);
    assert_eq!(ui.group_draft().groups.len(), 37);
    let added = ui.group_draft().groups.last().unwrap().id;
    assert_eq!(ui.group_draft().groups.last().unwrap().name, "新增草稿2");
    assert_eq!(ui.app.model.groups.len(), 35);
    assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
    assert_eq!(ui.current().revision, 0);
    assert_eq!(ui.app.group, ui.app.model.default_group());
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.model.groups.len(), 37);
    assert_eq!(ui.app.model.groups.last().unwrap().id, added);
    assert_eq!(ui.app.model.group_name(added), Some("新增草稿2"));
    lifecycle_ui_tests::interactive_frame(&mut ui, vec![]);
    assert!(!ui.app.runtime.app.saving && !ui.app.runtime.app.has_pending());
    assert_eq!(ui.current().revision, 1);
}

#[test]
fn enter_add_rejects_blank_and_duplicate_names_without_losing_draft() {
    for draft in ["", "主帳號"] {
        let mut ui = GroupUi::new();
        ui.open(Dialog::groups(&ui.app.model));
        ui.click(ui.point("輸入名稱後按 Enter 新增"));
        if !draft.is_empty() {
            ui.type_text(draft);
        }
        let groups = ui.app.model.groups.clone();
        ui.key(egui::Key::Enter);
        ui.assert_idle_groups();
        assert_eq!(ui.app.model.groups, groups);
        assert!(
            matches!(ui.app.dialog, Some(Dialog::Groups { ref name, ref error, .. }) if name == draft && (error.duplicate || error.message.is_some()))
        );
        // A keystroke after rejection still edits the input, rather than being dropped.
        ui.type_text("x");
        assert!(
            matches!(ui.app.dialog, Some(Dialog::Groups { ref name, .. }) if name.len() == draft.len() + 1)
        );
    }
}

#[test]
fn new_group_counts_spaces_and_stops_typing_at_the_width_limit() {
    let mut ui = GroupUi::new();
    ui.size = MINIMUM_SIZE;
    ui.open(Dialog::groups(&ui.app.model));
    ui.click(ui.point("輸入名稱後按 Enter 新增"));
    let prefix = format!("{} ", "組".repeat(11));
    ui.type_text(&prefix);
    ui.type_text("新");
    assert!(matches!(&ui.app.dialog, Some(Dialog::Groups { name, .. }) if name == &prefix));
    let exact = format!("{prefix}A");
    ui.type_text("A");
    ui.type_text("B");
    assert!(matches!(&ui.app.dialog, Some(Dialog::Groups { name, .. }) if name == &exact));
    assert!(!ui.has_invalid_border(DialogEditor::NewGroupName));
    ui.key(egui::Key::Enter);
    assert_eq!(ui.group_draft().groups.last().unwrap().name, exact);
    assert!(!ui.app.runtime.app.has_pending());
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    assert_eq!(ui.app.model.groups.last().unwrap().name, exact);
    assert!(ui.app.model.group_draft().group_name_in_use(&exact, None));
}

#[test]
fn renaming_replaces_the_selection_and_truncates_paste_to_the_remaining_width() {
    let mut ui = GroupUi::new();
    ui.size = MINIMUM_SIZE;
    ui.open(Dialog::groups(&ui.app.model));
    let main = ui.app.model.groups[1].id;
    ui.edit_group(main);
    ui.frame(vec![egui::Event::Paste("Ａ".repeat(129))]);
    assert_eq!(ui.rename().name, "Ａ".repeat(12));
    ui.key(egui::Key::Backspace);
    ui.frame(vec![egui::Event::Paste("AB超出".into())]);
    let exact = format!("{}AB", "Ａ".repeat(11));
    assert_eq!(ui.rename().name, exact);
    assert!(!ui.has_invalid_border(DialogEditor::GroupRename));
    assert_eq!(
        ui.group_draft().group_name(main),
        ui.app.model.group_name(main)
    );
    assert!(!ui.app.runtime.app.has_pending());
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    assert_eq!(ui.app.model.group_name(main), Some(exact.as_str()));
}

#[test]
fn size_limited_vault_keeps_group_order_and_empty_deletion_available() {
    let mut ui = GroupUi::new();
    ui.app.runtime.app.repository_state.growth_limited = true;
    ui.open(Dialog::groups(&ui.app.model));
    let new_group = ui
        .ctx
        .read_response(DialogEditor::NewGroupName.id())
        .unwrap();
    assert!(!new_group.enabled());
    ui.click(new_group.rect.center());
    ui.type_text("不能新增");
    ui.key(egui::Key::Enter);
    assert_eq!(ui.group_draft().groups.len(), 5);
    let order = ui.order();
    let name = ui.group_point(order[1]);
    ui.click(name);
    ui.click(name);
    assert!(matches!(
        &ui.app.dialog,
        Some(Dialog::Groups { rename: None, .. })
    ));
    ui.click(ui.action_point(order[1], "↓"));
    ui.click(ui.action_point(order[4], "刪除"));
    assert_eq!(ui.order(), [order[0], order[2], order[1], order[3]]);
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    assert_eq!(ui.app.model.groups.len(), 4);
    assert_eq!(ui.app.model.groups[1].id, order[2]);
}

#[test]
fn close_discards_staged_order_and_valid_or_invalid_inline_name() {
    for (name, close) in [("關閉時放棄", "取消"), ("遊戲帳號", "×")] {
        let mut ui = GroupUi::new();
        let original = ui.app.model.snapshot();
        let main = original.groups[1].id;
        ui.click(ui.action_point(main, "↓"));
        ui.edit_group(main);
        ui.type_text(name);
        ui.click(ui.point(close));
        assert!(ui.app.dialog.is_none());
        assert_eq!(ui.app.model.snapshot(), original);
        assert!(!ui.app.runtime.app.has_pending());
    }
}

#[test]
fn many_groups_scroll_under_a_fixed_header_and_close_button() {
    let mut ui = GroupUi::many_groups();
    let close = ui.point("×");
    let heading = ui.point("分組管理");
    let apply = ui.point("套用");
    ui.scroll_dialog(ui.group_point(ui.app.model.default_group()), -1800.0);
    assert!(ui.points("預設  (8)").is_empty());
    ui.click(ui.point("輸入名稱後按 Enter 新增"));
    ui.key(egui::Key::Enter);
    ui.settle_scroll();
    assert_eq!(ui.points("請輸入分組名稱。").len(), 1);
    assert!((ui.point("×") - close).length() < 1.0);
    assert!((ui.point("套用") - apply).length() < 1.0);
    assert!((ui.point("分組管理") - heading).length() < 1.0);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());
}

#[test]
fn authenticator_details_scroll_under_a_fixed_header_and_close_button() {
    let mut ui = GroupUi::new();
    let entry = &mut ui.app.model.entries[0];
    entry.record.description = "分行備註\n".repeat(25);
    let id = entry.record.id;
    let name = entry.record.name.clone();
    let secret = entry.record.secret.hex().to_ascii_uppercase();
    ui.app.dialog = Some(Dialog::details(&ui.app.model, &ui.app.model.entries[0]));
    ui.size = Vec2::new(320.0, 420.0);
    ui.advance(4);
    let close = ui.point("×");
    let heading = ui.point("驗證器資料");
    ui.scroll_dialog(ui.point(&name), -4000.0);
    assert!(ui.points(&name).is_empty());
    assert_eq!(ui.points(&secret).len(), 1);
    assert!(ui.points("上次校時").is_empty());
    assert!(ui.points("返回").is_empty());
    assert!((ui.point("×") - close).length() < 1.0);
    assert!((ui.point("驗證器資料") - heading).length() < 1.0);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());
    assert!(ui.app.model.entry(id).is_some());
}

#[test]
fn abrupt_dialog_resizes_recenter_in_the_same_frame_without_repeating_stable_passes() {
    for kind in 0..3 {
        let mut ui = GroupUi::new();
        let (dialog, title) = match kind {
            0 => {
                ui.app.model.entries[0].record.description = "分行備註\n".repeat(25);
                (
                    Dialog::details(&ui.app.model, &ui.app.model.entries[0]),
                    "驗證器資料",
                )
            }
            1 => {
                while ui.app.model.groups.len() < 20 {
                    ui.app
                        .model
                        .add_group(&format!("填充分組{}", ui.app.model.groups.len()))
                        .unwrap();
                }
                (Dialog::groups(&ui.app.model), "分組管理")
            }
            _ => {
                // Exercise both one-line and wrapped headings as the width changes.
                ui.ctx.global_style_mut(|style| {
                    style
                        .text_styles
                        .insert(egui::TextStyle::Heading, FontId::proportional(28.0));
                });
                (
                    Dialog::Delete(vec![ui.app.model.entries[0].record.id]),
                    "確定要刪除下列驗證器？",
                )
            }
        };
        ui.size = Vec2::new(400.0, 892.0);
        ui.open(dialog);
        let model = ui.app.model.clone();
        for size in [
            Vec2::new(320.0, 452.0),
            Vec2::new(640.0, 892.0),
            Vec2::new(320.0, 452.0),
            Vec2::new(400.0, 892.0),
        ] {
            ui.size = size;
            ui.frame(Vec::new());
            assert_eq!(ui.passes, 2, "{title}: resize needs one layout correction");
            let close = ui.point("×");
            let content = ui.dialog_content_rect();
            assert!(Rect::from_min_size(Pos2::ZERO, size).contains(close));
            assert!(
                (close - Pos2::new(content.right() - 14.0, content.top() + 15.5)).length() < 1.1
            );
            assert_eq!(ui.points(title).len(), 1);
            if kind == 2 && size.x == 320.0 {
                assert!(
                    ui.point(title).y - close.y > 10.0,
                    "the narrow heading must wrap"
                );
            }
            for _ in 0..3 {
                ui.frame(Vec::new());
                assert_eq!(ui.passes, 1, "{title}: stable layouts must not repeat");
                assert!((ui.point("×") - close).length() < 1.0);
            }
        }
        assert_eq!(ui.app.model, model);
        ui.click(ui.point("×"));
        assert!(ui.app.dialog.is_none());
        assert_eq!(ui.app.model, model);
    }
}

#[test]
fn every_dialog_ignores_backdrop_and_escape_and_has_a_visible_close_button() {
    for width in [320.0, 400.0] {
        let model = VaultModel::test_fixture();
        let vault = model.snapshot();
        let first = model.entries[0].record.id;
        let mut preview = import_draft(model.default_group());
        preview.prepare_preview(&vault, &model).unwrap();
        let dialogs = [
            (
                Dialog::Import(Box::new(import_draft(model.default_group()))),
                "匯入驗證器",
            ),
            (Dialog::Import(Box::new(preview)), "匯入驗證器"),
            (
                Dialog::Edit {
                    id: first,
                    fields: EntryFields {
                        name: "編輯草稿".into(),
                        description: "保留備註".into(),
                        alias: "草稿".into(),
                        ..Default::default()
                    },
                    error: String::new(),
                },
                "編輯",
            ),
            (Dialog::details(&model, &model.entries[0]), "驗證器資料"),
            (Dialog::Delete(vec![first]), "確定要刪除下列驗證器？"),
            (Dialog::groups(&model), "分組管理"),
            (Dialog::Info, "BNAuth"),
        ];
        for (dialog, title) in dialogs {
            let mut ui = GroupUi::new();
            ui.use_memory_vault(vault.clone());
            ui.size = Vec2::new(width, 420.0);
            let kind = std::mem::discriminant(&dialog);
            let model = ui.app.model.clone();
            ui.open(dialog);
            assert_eq!(ui.points(title).len(), 1, "{title} at width {width}");
            assert!(Rect::from_min_size(Pos2::ZERO, ui.size).contains(ui.point("×")));
            let content = ui.dialog_content_rect();
            let close = ui.point("×");
            let expected = Pos2::new(content.right() - 14.0, content.top() + 14.0);
            assert!(
                (close - expected).length() <= 1.5,
                "{title} at width {width}: close center {close:?} must be at the content's top-right {expected:?}, content={content:?}"
            );
            let cancel_visible = match ui.app.dialog.as_ref() {
                Some(Dialog::Groups { .. }) => true,
                Some(Dialog::Import(form)) if form.preview.is_some() => {
                    !ui.points("確認").is_empty()
                }
                _ => false,
            };
            assert_eq!(
                !ui.points("取消").is_empty(),
                cancel_visible,
                "{title} at width {width}"
            );
            assert!(ui.points("返回").is_empty());
            ui.click(Pos2::new(5.0, 5.0));
            assert_eq!(
                std::mem::discriminant(ui.app.dialog.as_ref().unwrap()),
                kind
            );
            ui.key(egui::Key::Escape);
            ui.key(egui::Key::Escape);
            assert_eq!(
                std::mem::discriminant(ui.app.dialog.as_ref().unwrap()),
                kind
            );
            assert_eq!(ui.app.model, model);
            ui.size = Vec2::new(if width == 320.0 { 400.0 } else { 320.0 }, 452.0);
            ui.frame(Vec::new());
            assert_eq!(
                ui.passes, 2,
                "{title}: resize must finish in the same frame"
            );
            let content = ui.dialog_content_rect();
            let close = ui.point("×");
            assert!(Rect::from_min_size(Pos2::ZERO, ui.size).contains(close));
            assert!(
                (close - Pos2::new(content.right() - 14.0, content.top() + 15.5)).length() < 1.1
            );
            assert_eq!(ui.points(title).len(), 1);
            ui.click(ui.point("×"));
            assert!(ui.app.dialog.is_none(), "{title} at width {width}");
            assert_eq!(ui.app.model, model);
        }
    }
}

#[test]
fn import_draft_and_preview_survive_outside_input_and_require_confirmation_to_save() {
    let mut ui = GroupUi::new();
    let mut original = bnauth_core::VaultSnapshot::new_empty();
    crate::test_support::add_group(&mut original, "PTR");
    ui.use_memory_vault(original.clone());
    ui.app.runtime.frame_time = 59_000;
    ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
    let expected = import_draft(ui.app.group);
    for previewing in [false, true] {
        if previewing {
            ui.click(ui.point("預覽匯入"));
            assert_eq!(ui.points("匯入驗證器").len(), 1);
            assert_eq!(ui.points("名稱 *").len(), 1);
        }
        let preview = ui.import().preview.clone();
        assert_eq!(preview.is_some(), previewing);
        ui.click(Pos2::new(5.0, 5.0));
        ui.key(egui::Key::Escape);
        let actual = ui.import();
        assert_eq!(actual.fields.name, expected.fields.name);
        assert_eq!(actual.fields.description, expected.fields.description);
        assert_eq!(actual.secret, expected.secret);
        assert_eq!(actual.serial, expected.serial);
        assert_eq!(actual.restore, expected.restore);
        assert_eq!(actual.group, expected.group);
        assert!(actual.preview == preview);
    }
    assert_import_preview_is_read_only(&ui, &original, 0);
    ui.click(ui.point("確認"));
    assert!(ui.app.dialog.is_none());
    wait_runtime(&mut ui);
    assert_eq!(ui.app.runtime.sync_requests, 1);
    let saved = ui.current().clone();
    assert_eq!(saved.authenticators.len(), 1);
    assert_eq!(saved.group_memberships[0].group_id, original.groups[0].id);

    // The saved key must immediately be blocked in both the original and another group.
    ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
    ui.click(ui.point("預覽匯入"));
    let hint = "此密鑰已存在於「預設」分組，無法重複新增。請改用「複製到分組」或「移動至分組」。";
    assert_eq!(ui.import().error, hint);
    assert!(ui.import().preview.is_none());
    ui.click(ui.point("預設"));
    ui.click(ui.point("PTR"));
    ui.click(ui.point("預覽匯入"));
    assert_eq!(ui.import().error, hint);
    assert!(ui.points("確認").is_empty());
    assert_import_preview_is_read_only(&ui, &saved, 1);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());
    assert_import_preview_is_read_only(&ui, &saved, 1);
}

#[test]
fn manual_import_keeps_selected_group_and_allows_another_group_after_preview() {
    let mut original = list_vault(300);
    original.authenticators[0].alias = "共用A".into();
    let target = original.groups[2].id;
    // Give the initial, preview and final groups different append positions.
    original.group_memberships[199].group_id = target;
    original.group_memberships[199].sort_order = 100;
    let expected = import_draft(original.groups[0].id);
    let mut ui = GroupUi::new();
    ui.use_memory_vault(original.clone());
    ui.app.runtime.frame_time = 59_000;
    ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
    assert_eq!(ui.import().group, ui.app.model.groups[0].id);
    assert!(!ui.app.runtime.app.has_pending());

    ui.click(ui.point("預設"));
    ui.click(ui.point("Group 1"));
    assert_eq!(ui.import().group, ui.app.model.groups[1].id);
    ui.click(ui.point("預覽匯入"));
    let preview = ui.import().preview.clone();
    assert!(preview.is_some());

    ui.click(ui.point("Group 1"));
    ui.click(ui.point("Group 2"));
    assert_eq!(ui.import().group, ui.app.model.groups[2].id);
    assert!(ui.import().preview == preview);
    assert_eq!(ui.points("9428 7082").len(), 1);
    ui.click(ui.point("別名") + Vec2::new(0.0, 24.0));
    ui.type_text("共用A");
    ui.click(ui.point("確認"));
    assert!(ui.has_invalid_border(DialogEditor::Alias));
    assert!(ui.import().preview == preview);
    assert_import_preview_is_read_only(&ui, &original, 0);
    ui.click(ui.point("別名") + Vec2::new(0.0, 24.0));
    ui.key(egui::Key::End);
    ui.key(egui::Key::Backspace);
    ui.type_text("a");
    ui.click(ui.point("名稱 *") + Vec2::new(0.0, 24.0));
    ui.key(egui::Key::End);
    ui.type_text("!");
    ui.click(ui.point("備註") + Vec2::new(0.0, 24.0));
    ui.key(egui::Key::End);
    ui.type_text("!");
    assert!(ui.import().preview == preview);
    assert_eq!(ui.import().secret, expected.secret);
    assert_eq!(ui.import().restore, expected.restore);
    assert_eq!(ui.points("9428 7082").len(), 1);
    assert_import_preview_is_read_only(&ui, &original, 0);

    ui.click(ui.point("確認"));
    assert!(ui.app.dialog.is_none());
    wait_runtime(&mut ui);
    let saved = ui.saved_vault();
    assert_eq!(
        saved.authenticators.len(),
        original.authenticators.len() + 1
    );
    let added = saved.authenticators.last().unwrap();
    let membership = saved.group_memberships.last().unwrap();
    assert_eq!(membership.authenticator_id, added.id);
    assert_eq!(membership.group_id, target);
    assert_eq!(membership.sort_order, 101);
    assert_eq!(added.alias, "共用a");
    assert_eq!(added.name, format!("{}!", expected.fields.name));
    assert_eq!(
        added.description,
        format!("{}!", expected.fields.description)
    );
    assert_eq!(
        added.restore_code.as_deref(),
        Some(expected.restore.as_str())
    );
    saved.validate().unwrap();
}

fn assert_import_preview_is_read_only(
    ui: &GroupUi,
    saved: &bnauth_core::VaultSnapshot,
    expected_sync_requests: usize,
) {
    let runtime = &ui.app.runtime;
    assert_eq!(runtime.app.current.as_deref(), Some(saved));
    assert_eq!(runtime.app.phase, bnauth_app::Phase::Ready);
    assert!(!runtime.app.has_pending());
    assert!(!runtime.app.saving);
    assert!(!runtime.app.cleaning);
    assert_eq!(runtime.sync_requests, expected_sync_requests);
    assert_eq!(ui.app.model.snapshot(), *saved);
}

#[test]
fn import_preview_code_uses_shared_time_across_forward_and_backward_steps_without_saving() {
    let mut ui = GroupUi::new();
    let saved = bnauth_core::VaultSnapshot::new_empty();
    ui.use_memory_vault(saved.clone());
    ui.app.runtime.frame_time = 59_000;
    ui.size = MINIMUM_SIZE;
    ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
    assert!(ui.points("9428 7082").is_empty());
    ui.click(ui.point("預覽匯入"));
    let destination_label = ui.point("匯入至");
    let dropdown = ui.point("預設");
    let cancel = ui.point("取消");
    let confirm = ui.point("確認");
    assert!(
        (destination_label.y - dropdown.y).abs() < 2.0,
        "{destination_label:?} {dropdown:?}"
    );
    assert!(
        (dropdown.y - confirm.y).abs() < 2.0,
        "{dropdown:?} {confirm:?}"
    );
    assert!(destination_label.x < dropdown.x && dropdown.x < cancel.x);
    assert!(cancel.x < confirm.x && confirm.x - cancel.x < 64.0);
    assert!((cancel.y - confirm.y).abs() < 2.0);

    // RFC6238's public SHA1 seed at 59 seconds; the harness/UI time and the
    // system clock deliberately do not match this shared application time.
    for (time, code, filled) in [
        (59_000, "9428 7082", true),
        (59_999, "9428 7082", true),
        (60_000, "3735 9152", false),
        (59_000, "9428 7082", true),
    ] {
        ui.app.runtime.frame_time = time;
        ui.frame(Vec::new());
        assert_eq!(ui.points(code).len(), 1, "preview code at {time} ms");
        let bar = ui
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == ACCENT && rect.rect.height() == 4.0 => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("preview progress bar");
        assert!(bar.top() > ui.point(code).y);
        assert!(bar.bottom() < ui.point("確認").y);
        assert_eq!(bar.width() > 100.0, filled);
        assert_import_preview_is_read_only(&ui, &saved, 0);
    }
    ui.app.runtime.frame_time = -1;
    ui.frame(Vec::new());
    assert_eq!(
        ui.points("E13：時間異常\n時間偏差過大，無法產生正確驗證碼。")
            .len(),
        1
    );
    assert!(ui.points("9428 7082").is_empty());
    assert!(ui.points("3735 9152").is_empty());
    assert_import_preview_is_read_only(&ui, &saved, 0);
}

#[test]
fn import_preview_code_recomputes_after_editing_the_secret_in_place() {
    let mut ui = GroupUi::new();
    let saved = bnauth_core::VaultSnapshot::new_empty();
    ui.use_memory_vault(saved.clone());
    ui.app.runtime.frame_time = 59_000;
    ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
    ui.click(ui.point("預覽匯入"));
    assert_eq!(ui.points("9428 7082").len(), 1);
    let first_key = ui.import().preview.as_ref().unwrap().secret.clone();

    let replacement = "11".repeat(20);
    let expected = bnauth_core::totp(
        &bnauth_core::Secret::from_hex(&replacement).unwrap(),
        59_000,
    )
    .unwrap();
    assert_ne!(expected, "94287082");
    ui.click(ui.point("密鑰 *") + Vec2::new(0.0, 24.0));
    ui.frame(vec![key_event(
        egui::Key::A,
        true,
        egui::Modifiers::COMMAND,
    )]);
    ui.type_text(&replacement);
    assert!(ui.import().preview.is_none());
    assert!(ui.points("9428 7082").is_empty());
    assert!(ui.points("確認").is_empty());
    ui.click(ui.point("預覽匯入"));
    assert_ne!(ui.import().preview.as_ref().unwrap().secret, first_key);
    assert_eq!(
        ui.points(&format!("{} {}", &expected[..4], &expected[4..]))
            .len(),
        1
    );
    assert!(ui.points("9428 7082").is_empty());
    assert_import_preview_is_read_only(&ui, &saved, 0);
}

#[test]
fn manual_import_blocks_existing_keys_and_lists_every_group() {
    let mut saved = bnauth_core::VaultSnapshot::new_empty();
    let draft = import_draft(saved.groups[0].id);
    let existing = crate::test_support::credential_record(
        "既有RFC驗證器",
        &draft.fields.description,
        &draft.secret,
        &draft.serial,
        &draft.restore,
    );
    saved.append_authenticator(existing, draft.group, 0);
    for index in 1..=5 {
        let group_id = crate::test_support::add_group(&mut saved, &format!("其他{index}"));
        saved.group_memberships.push(bnauth_core::GroupMembership {
            group_id,
            authenticator_id: saved.authenticators[0].id,
            sort_order: 0,
        });
    }
    saved.validate().unwrap();
    let mut ui = GroupUi::new();
    ui.use_memory_vault(saved.clone());
    ui.open(Dialog::Import(Box::new(draft)));
    ui.click(ui.point("預覽匯入"));
    assert_eq!(
        ui.import().error,
        "此密鑰已存在於「預設」／「其他1」／「其他2」／「其他3」／「其他4」／「其他5」分組，無法重複新增。請改用「複製到分組」或「移動至分組」。"
    );
    assert!(ui.import().preview.is_none());
    assert!(ui.points("確認").is_empty());
    assert_import_preview_is_read_only(&ui, &saved, 0);
}

#[test]
fn successful_edit_and_delete_actions_still_finish_their_dialogs() {
    let mut ui = GroupUi::new();
    let id = ui.app.model.entries[0].record.id;
    ui.open(Dialog::Edit {
        id,
        fields: EntryFields {
            name: "套用後名稱".into(),
            description: "套用後備註".into(),
            alias: "新別名-A".into(),
            ..Default::default()
        },
        error: String::new(),
    });
    ui.click(ui.point("套用"));
    assert!(ui.app.dialog.is_none());
    wait_runtime(&mut ui);
    let entry = ui.app.model.entry(id).unwrap();
    assert_eq!(entry.record.name, "套用後名稱");
    assert_eq!(entry.record.description, "套用後備註");
    assert_eq!(entry.record.alias, "新別名-A");
    ui.open(Dialog::Delete(vec![id]));
    ui.click(ui.point("確認"));
    assert!(ui.app.dialog.is_none());
    wait_runtime(&mut ui);
    assert!(ui.app.model.entry(id).is_none());
    // Start the group workflow with the previous record edit and deletion saved.
    let vault = ui.app.model.snapshot();
    ui.use_memory_vault(vault);
    let entries = ui.app.model.entries.clone();
    let nonempty = ui.app.model.groups[1].id;
    let empty = ui.app.model.groups[4].id;
    ui.app.switch_group(empty);
    ui.open(Dialog::groups(&ui.app.model));
    let default_group = ui.app.model.default_group();
    for action in ["↑", "↓", "刪除"] {
        assert!(ui.find_action_point(default_group, action).is_none());
    }
    let system = ui.group_point(default_group);
    ui.click(system);
    ui.click(system);
    ui.assert_idle_groups();
    ui.click(ui.action_point(nonempty, "刪除"));
    ui.assert_idle_groups();
    assert!(
        matches!(&ui.app.dialog, Some(Dialog::Groups { error, .. }) if error.message.is_none())
    );
    assert!(ui.group_draft().group_name(nonempty).is_some());
    ui.edit_group(empty);
    ui.key(egui::Key::Backspace);
    assert!(ui.rename().name.is_empty());
    ui.click(ui.action_point(empty, "刪除"));
    ui.assert_idle_groups();
    assert!(ui.group_draft().group_name(empty).is_none());
    assert!(ui.app.model.group_name(empty).is_some());
    assert_eq!(ui.app.group, empty);
    ui.click(ui.point("取消"));
    assert!(ui.app.dialog.is_none());
    assert!(!ui.app.runtime.app.has_pending());
    ui.open(Dialog::groups(&ui.app.model));
    ui.edit_group(empty);
    let duplicate = ui.app.model.group_name(nonempty).unwrap().to_owned();
    ui.type_text(&duplicate);
    assert!(ui.rename().error.duplicate);
    ui.click(ui.action_point(empty, "刪除"));
    ui.assert_idle_groups();
    assert!(ui.group_draft().group_name(empty).is_none());
    assert!(ui.app.model.group_name(empty).is_some());
    ui.click(ui.point("套用"));
    wait_runtime(&mut ui);
    assert!(ui.app.dialog.is_none());
    assert!(ui.app.model.group_name(empty).is_none());
    assert_eq!(ui.app.group, default_group);
    assert_eq!(ui.app.model.entries, entries);
}
