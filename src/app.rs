use crate::model::{Entry, GroupDraft, GroupEditError, VaultModel};
use crate::runtime::{AddAction, EntryFields, ListEdit, PendingSave};
use bnauth_core::{MAX_ENTRY_CHARS, READ_ONLY_UPDATE_NOTICE, Uuid};
#[path = "app_runtime.rs"]
mod app_runtime;
#[path = "clock_persistence.rs"]
mod clock_persistence;
#[path = "create_bind.rs"]
pub(crate) mod create_bind;
#[path = "delete_confirmation.rs"]
mod delete_confirmation;
#[path = "email_recovery.rs"]
pub(crate) mod email_recovery;
#[path = "file_export.rs"]
mod file_export;
use file_export::ExportTarget;
#[path = "full_restore.rs"]
pub(crate) mod full_restore;
#[path = "group_import.rs"]
mod group_import;
#[path = "limited_edit.rs"]
mod limited_edit;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use std::{
    collections::{BTreeSet, HashSet},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

const BG: Color32 = Color32::from_rgb(16, 24, 35);
const PANEL: Color32 = Color32::from_rgb(22, 34, 49);
const ROW_A: Color32 = Color32::from_rgb(25, 39, 56);
const ROW_B: Color32 = Color32::from_rgb(32, 49, 71);
const HOVER: Color32 = Color32::from_rgb(41, 63, 87);
const SELECTED_A: Color32 = Color32::from_rgb(25, 60, 93);
const SELECTED_B: Color32 = Color32::from_rgb(32, 72, 107);
const INK: Color32 = Color32::from_rgb(231, 237, 245);
const NAME_COLOR: Color32 = Color32::from_rgb(140, 200, 255);
const MUTED: Color32 = Color32::from_rgb(154, 170, 192);
const LINE: Color32 = Color32::from_rgb(51, 70, 94);
const BLUE: Color32 = Color32::from_rgb(23, 99, 167);
const ACCENT: Color32 = Color32::from_rgb(71, 168, 245);
const TINT: Color32 = Color32::from_rgb(36, 70, 99);
const RED: Color32 = Color32::from_rgb(248, 132, 137);
const DANGER: Color32 = Color32::from_rgb(160, 48, 58);
const ON_ACCENT: Color32 = Color32::WHITE;
const ROW_HEIGHT: f32 = 68.0;
const GROUP_TARGET_HEIGHT: f32 = 32.0;
const FOOTER_HEIGHT: f32 = 44.0;
const EDIT_ENTRY_TITLE: &str = "編輯";
const GROWTH_LIMIT_NOTICE: &str = "設定檔已達 31 MiB。";

#[cfg(test)]
#[path = "group_ui_tests.rs"]
mod group_ui_tests;

#[cfg(test)]
#[path = "tab_ui_tests.rs"]
mod tab_ui_tests;

#[derive(Clone, Copy)]
enum Icon {
    Copy,
    Clock,
    More,
}

struct GroupRename {
    id: Uuid,
    index: usize,
    name: String,
    focus: bool,
    error: GroupNameFeedback,
}

enum GroupAction {
    Rename(usize),
    Move(usize, isize),
    Delete(usize),
    Add,
    Apply,
}

#[derive(Clone, Copy, Debug, Hash)]
enum DialogEditor {
    Name,
    Description,
    Alias,
    Secret,
    Serial,
    RestoreCode,
    RecoveryEmail,
    CreateBindUrl,
    NewGroupName,
    GroupRename,
    ExportFilename,
}

impl DialogEditor {
    fn id(self) -> egui::Id {
        egui::Id::unique(("dialog_editor", self))
    }

    fn reset(self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(self.id()));
        ctx.memory_mut(|memory| memory.surrender_focus(self.id()));
    }

    fn reset_all(ctx: &egui::Context) {
        use DialogEditor::*;
        for field in [
            Name,
            Description,
            Alias,
            Secret,
            Serial,
            RestoreCode,
            RecoveryEmail,
            CreateBindUrl,
            NewGroupName,
            GroupRename,
            ExportFilename,
        ] {
            field.reset(ctx);
        }
    }
}

enum Dialog {
    Import(Box<crate::runtime::ImportForm>),
    EmailRecovery(Box<email_recovery::Form>),
    CreateBind(Box<create_bind::Form>),
    GroupImport(Box<crate::runtime::GroupImportForm>),
    FullRestore(Box<full_restore::RestoreForm>),
    Edit {
        id: Uuid,
        fields: EntryFields,
        error: String,
    },
    Details {
        record: bnauth_core::Authenticator,
        group_name: String,
    },
    Export(file_export::ExportForm),
    Delete(Vec<Uuid>),
    Groups {
        draft: Box<GroupDraft>,
        name: String,
        reveal_new_group: bool,
        rename: Option<GroupRename>,
        error: GroupNameFeedback,
    },
    Info,
}

impl Dialog {
    fn details(model: &VaultModel, entry: &Entry) -> Self {
        Self::Details {
            record: entry.record.clone(),
            group_name: model.group_names(entry, "／").into_owned(),
        }
    }

    fn groups(model: &VaultModel) -> Self {
        Self::Groups {
            draft: Box::new(model.group_draft()),
            name: String::new(),
            reveal_new_group: false,
            rename: None,
            error: GroupNameFeedback::default(),
        }
    }

    fn requires_writable_settings(&self) -> bool {
        !matches!(self, Self::Details { .. } | Self::Export(_) | Self::Info)
    }
}

#[derive(Default)]
struct EntryProjection {
    token: Option<u64>,
    group: Option<Uuid>,
    query: String,
    ids: Vec<Uuid>,
    reset_search_scroll: bool,
}

#[derive(Clone, Copy)]
enum GroupTransfer {
    Copy(usize),
    Move(usize),
    MoveSelected,
}

enum DropTarget {
    Group { id: Uuid },
    GroupSlot(usize),
}

pub struct BnAuthApp {
    window_chrome: crate::window_chrome::WindowChrome,
    pub(crate) model: VaultModel,
    group: Uuid,
    tab_reveal: Option<Uuid>,
    tab_scroll: Option<f32>,
    query: String,
    selected: BTreeSet<Uuid>,
    dialog: Option<Dialog>,
    notifications: crate::notifications::Notifications,
    drag_origin: Option<Uuid>,
    dragging: Option<usize>,
    drop: Option<DropTarget>,
    runtime: crate::runtime::RuntimeState,
    otp_cache: crate::otp_cache::OtpCache,
    projection: EntryProjection,
}

fn configure_spacing(style: &mut egui::Style) {
    style.spacing.button_padding = Vec2::new(10.0, 7.0);
    style.spacing.item_spacing = Vec2::new(6.0, 6.0);
    style.spacing.tooltip_width = 380.0;
}

fn unpack_asset(compressed: &[u8]) -> Vec<u8> {
    let mut bytes = miniz_oxide::inflate::decompress_to_vec_zlib(compressed)
        .expect("invalid bundled zlib asset");
    bytes.shrink_to_fit();
    bytes
}

pub(crate) static APP_FONTS: LazyLock<egui::FontDefinitions> = LazyLock::new(|| {
    let name = "Nowar Sans TW";
    let mut fonts = egui::FontDefinitions::empty();
    let data = unpack_asset(include_bytes!(concat!(env!("OUT_DIR"), "/font.zlib")));
    fonts
        .font_data
        .insert(name.into(), egui::FontData::from_owned(data).into());
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.insert(family, vec![name.into()]);
    }
    fonts
});

fn bundled_licenses() -> String {
    let data = unpack_asset(include_bytes!(concat!(env!("OUT_DIR"), "/licenses.zlib")));
    String::from_utf8(data).expect("bundled licenses must be UTF-8")
}

impl BnAuthApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_fonts(APP_FONTS.clone());
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.override_text_color = Some(INK);
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = PANEL;
        style.visuals.window_stroke = Stroke::new(1.0, LINE);
        style.visuals.extreme_bg_color = BG;
        style.visuals.faint_bg_color = ROW_B;
        style.visuals.window_corner_radius = egui::CornerRadius::ZERO;
        style.visuals.menu_corner_radius = egui::CornerRadius::ZERO;
        style.visuals.selection.bg_fill = TINT;
        style.visuals.selection.stroke = Stroke::new(1.0, INK);
        for w in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
            &mut style.visuals.widgets.noninteractive,
            &mut style.visuals.widgets.open,
        ] {
            w.corner_radius = egui::CornerRadius::ZERO;
            w.bg_fill = PANEL;
            w.weak_bg_fill = PANEL;
            w.bg_stroke = Stroke::new(1.0, LINE);
            w.fg_stroke = Stroke::new(1.0, INK);
        }
        style.visuals.widgets.hovered.bg_fill = HOVER;
        style.visuals.widgets.hovered.weak_bg_fill = HOVER;
        style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        style.visuals.widgets.active.bg_fill = TINT;
        style.visuals.widgets.active.weak_bg_fill = TINT;
        style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        style.visuals.widgets.open.bg_fill = TINT;
        style.visuals.widgets.open.weak_bg_fill = TINT;
        style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
        configure_spacing(&mut style);
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(13.0));
        cc.egui_ctx.set_global_style(style);
        let model = VaultModel::from_snapshot(&bnauth_core::VaultSnapshot::new_empty());
        let group = model.default_group();
        Self {
            window_chrome: crate::window_chrome::WindowChrome::default(),
            model,
            group,
            tab_reveal: Some(group),
            tab_scroll: None,
            query: String::new(),
            selected: BTreeSet::new(),
            dialog: None,
            notifications: crate::notifications::Notifications::default(),
            drag_origin: None,
            dragging: None,
            drop: None,
            runtime: crate::runtime::RuntimeState::new(cc.egui_ctx.clone()),
            otp_cache: crate::otp_cache::OtpCache::default(),
            projection: EntryProjection::default(),
        }
    }
    fn notify(&mut self, text: impl Into<String>) {
        self.notifications.status(text);
    }
    fn warn(&mut self, text: impl Into<String>) {
        self.notifications.warning(text);
    }
    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }
    fn refresh_projection(&mut self) {
        let query = self.query.trim().to_lowercase();
        let group = query.is_empty().then_some(self.group);
        let token = Some(self.model.change_token());
        let view = &mut self.projection;
        if view.token != token || view.group != group || view.query != query {
            view.reset_search_scroll |= view.query != query;
            view.ids = self
                .model
                .filtered_folded(self.group, &query, group.is_none());
            view.query = query;
            view.group = group;
            view.token = token;
        }
    }
    fn select_all_visible(&mut self) {
        self.refresh_projection();
        // Selection is always a subset of the current tab or search results.
        if self.selected.len() != self.projection.ids.len() {
            self.selected = self.projection.ids.iter().copied().collect();
        }
    }
    #[cfg(test)]
    fn visible_ids(&mut self) -> Vec<Uuid> {
        self.refresh_projection();
        self.projection.ids.clone()
    }
    fn open_dialog(&mut self, ctx: &egui::Context, dialog: Dialog) {
        let state = self.runtime.app.repository_state;
        if (!state.allows_writes() && dialog.requires_writable_settings())
            || (matches!(dialog, Dialog::Groups { .. }) && self.searching())
            || (!state.allows_growth()
                && matches!(
                    dialog,
                    Dialog::Import(_)
                        | Dialog::EmailRecovery(_)
                        | Dialog::CreateBind(_)
                        | Dialog::GroupImport(_)
                        | Dialog::Edit { .. }
                ))
        {
            return;
        }
        self.cancel_drag();
        if self.dialog.replace(dialog).is_some() {
            DialogEditor::reset_all(ctx);
        }
    }
    fn edit(&mut self, ctx: &egui::Context, id: Option<Uuid>) {
        let Some(id) = id else {
            self.open_dialog(
                ctx,
                Dialog::Import(Box::new(crate::runtime::ImportForm::new(self.group))),
            );
            return;
        };
        let Some(entry) = self.model.entry(id) else {
            self.notify("找不到驗證器。");
            return;
        };
        let dialog = Dialog::Edit {
            id,
            fields: EntryFields {
                name: entry.record.name.clone(),
                description: entry.record.description.clone(),
                alias: entry.record.alias.clone(),
                ..Default::default()
            },
            error: String::new(),
        };
        self.open_dialog(ctx, dialog);
    }
    fn save_entry_edit(&mut self, id: Uuid, fields: &mut EntryFields) -> Result<(), String> {
        let Some(row) =
            self.model
                .check_entry_edit(id, &fields.name, &fields.description, &fields.alias)?
        else {
            return Ok(());
        };
        let mut candidate = self.current_vault().clone();
        self.runtime.queue_edit(ListEdit::Refresh, || {
            let EntryFields {
                name,
                description,
                alias,
                ..
            } = std::mem::take(fields);
            candidate.authenticators[row] =
                self.model.entries[row]
                    .record
                    .with_text(name, description, alias);
            candidate
        })
    }

    fn current_vault(&self) -> &bnauth_core::VaultSnapshot {
        self.runtime
            .app
            .current
            .as_deref()
            .expect("editing an open vault")
    }

    fn save_groups(&mut self, draft: &GroupDraft) -> Result<(), String> {
        let candidate = draft.snapshot(self.current_vault());
        self.runtime.queue_edit(ListEdit::Groups, || candidate)
    }
    fn switch_group(&mut self, group: Uuid) {
        self.group = group;
        self.tab_reveal = Some(group);
        self.selected.clear();
        self.cancel_drag();
    }
    fn cancel_drag(&mut self) {
        self.drag_origin = None;
        self.dragging = None;
        self.drop = None;
    }
    fn dragged_entry(&self) -> Option<&Entry> {
        self.model
            .entries
            .get(self.dragging?)
            .filter(|entry| Some(entry.record.id) == self.drag_origin)
    }
    fn transfer_to_group(&mut self, transfer: GroupTransfer, target: Uuid) -> Result<(), String> {
        let current = self.current_vault();
        let single;
        let ids = match transfer {
            GroupTransfer::Copy(index) => {
                let link = self.model.prepare_copy(index, target)?;
                let mut candidate = current.clone();
                candidate.group_memberships.push(link);
                return self.runtime.queue_edit(ListEdit::Refresh, || candidate);
            }
            GroupTransfer::Move(index) => {
                single = BTreeSet::from([self.model.entries[index].record.id]);
                &single
            }
            GroupTransfer::MoveSelected => &self.selected,
        };
        if let Some(candidate) = self.model.move_selected(current, self.group, target, ids)? {
            self.runtime.queue_edit(ListEdit::Move, || candidate)?;
        }
        Ok(())
    }

    fn reorder_entry(&mut self, index: usize, slot: usize) -> Result<(), String> {
        if let Some(candidate) =
            self.model
                .reorder_entry_at(self.current_vault(), index, self.group, slot)?
        {
            self.runtime.queue_edit(ListEdit::Refresh, || candidate)?;
        }
        Ok(())
    }

    fn group_menu(&mut self, ui: &mut egui::Ui, transfer: GroupTransfer) {
        if !self.runtime.app.repository_state.allows_growth() || self.searching() {
            return;
        }
        let mut excluded = HashSet::new();
        match transfer {
            GroupTransfer::Copy(row) | GroupTransfer::Move(row) => {
                excluded.extend(self.model.entries[row].memberships.keys().copied());
            }
            GroupTransfer::MoveSelected => {
                for &id in &self.selected {
                    if let Some(entry) = self.model.entry(id) {
                        excluded.extend(entry.memberships.keys().copied());
                    }
                }
            }
        }
        ui.set_width(190.0);
        if excluded.len() == self.model.groups.len() {
            ui.add_enabled(false, egui::Button::new("沒有可移動的分組"));
            return;
        }
        let target = egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                group_picker(ui, &self.model, Some(&excluded), None, false)
            })
            .inner;
        let Some(target) = target else {
            return;
        };
        ui.close();
        if let Err(error) = self.transfer_to_group(transfer, target) {
            self.notify(error);
        }
    }

    fn remove_from_group(&mut self, row: usize) {
        let candidate = self
            .model
            .snapshot_for_removal(self.current_vault(), row, self.group);
        if let Err(error) = self.runtime.queue_edit(ListEdit::Refresh, || candidate) {
            self.notify(error);
        }
    }

    fn tab_context_menu(&mut self, tab: &egui::Response, group: Uuid, writable: bool) {
        let ctx = &tab.ctx;
        let mut popup = egui::Popup::context_menu(tab);
        let open_by_key = self.dialog.is_none()
            && tab.has_focus()
            && !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::SHIFT, egui::Key::F10)
                    || input.consume_key(egui::Modifiers::NONE, egui::Key::Menu)
            });
        if open_by_key {
            egui::Popup::open_id(ctx, popup.get_id());
        }
        // Pointer-opened context menus store their original click position.
        // A keyboard-opened menu follows its tab until dismissed.
        let keyboard_menu = popup.is_open()
            && !tab.secondary_clicked()
            && egui::Popup::position_of_id(ctx, popup.get_id()).is_none();
        if keyboard_menu {
            popup = popup.anchor(tab);
        }

        popup.show(|ui| {
            let can_manage = writable && !self.searching();
            let manage = ui.add_enabled(can_manage, egui::Button::new("管理分組"));
            let has_entries = self.model.group_count(group) > 0;
            let export = ui.add_enabled(has_entries, egui::Button::new("匯出此分組"));
            if open_by_key && (can_manage || has_entries) {
                if can_manage { &manage } else { &export }.request_focus();
            }
            if manage.clicked() {
                self.open_dialog(ctx, Dialog::groups(&self.model));
                ui.close();
            }
            if export.clicked() {
                self.open_export(ctx, ExportTarget::Group(group));
                ui.close();
            }
            self.group_import_menu(ui);
            ui.separator();
            let backup = ui.button("備份完整資料庫");
            if open_by_key && !can_manage && !has_entries {
                backup.request_focus();
            }
            if backup.clicked() {
                self.open_export(ctx, ExportTarget::Full);
                ui.close();
            }
            if ui
                .add_enabled(writable, egui::Button::new(full_restore::TITLE))
                .clicked()
            {
                self.open_full_restore(ctx);
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(
                    self.model.alias_count() > 0,
                    egui::Button::new(bnauth_adapters::export_file::Format::AliasJson.title()),
                )
                .clicked()
            {
                self.open_export(ctx, ExportTarget::Aliases);
                ui.close();
            }
        });
        if keyboard_menu
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            tab.request_focus();
        }
    }

    fn group_tab(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        name: Arc<egui::Galley>,
        width: f32,
        reveal: bool,
    ) {
        let group = self.model.groups[index].id;
        let active = self.group == group;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = if active {
            TINT
        } else if index % 2 == 0 {
            ROW_A
        } else {
            ROW_B
        };
        let response = ui
            .add_sized([width, 36.0], egui::Button::new(name).stroke(Stroke::NONE))
            .on_hover_text(self.model.groups[index].name.clone());
        let rect = response.rect;
        if reveal {
            response.scroll_to_me(None);
        }
        if active {
            ui.painter().line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                Stroke::new(2.0, ACCENT),
            );
        }
        if response.clicked() {
            if !active || !self.selected.is_empty() {
                ui.ctx()
                    .request_discard("refresh selection controls after tab click");
            }
            self.switch_group(group);
        }
        let mut border = response.has_focus().then_some(1.0);
        if response.contains_pointer()
            && let Some(entry) = self.dragged_entry()
        {
            if !self.runtime.app.repository_state.allows_growth()
                || entry.memberships.contains_key(&group)
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::NoDrop);
            } else {
                self.drop = Some(DropTarget::Group { id: group });
                border = Some(2.0);
            }
        }
        if let Some(width) = border {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                0,
                Stroke::new(width, ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        self.tab_context_menu(
            &response,
            group,
            self.runtime.app.repository_state.allows_writes(),
        );
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .show(ui, |ui| {
                ui.horizontal(|ui| self.tab_strip(ui));
            });
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui) {
        const MAX_LABEL: f32 = 104.0;
        const CONTROL_WIDTH: f32 = 32.0 + 6.0;
        ui.spacing_mut().item_spacing.x = 6.0;
        let tabs: Vec<_> = self
            .model
            .groups
            .iter()
            .map(|g| {
                let color = if g.id == self.group { ACCENT } else { MUTED };
                let name = single_line(ui.painter(), &g.name, 13.0, color, MAX_LABEL);
                let width = if name.elided {
                    MAX_LABEL
                } else {
                    name.size().x.min(MAX_LABEL)
                } + 12.0;
                (g.id, name, width)
            })
            .collect();
        let available = (ui.available_width() - CONTROL_WIDTH).max(0.0);
        let overflow = tabs.iter().map(|t| t.2).sum::<f32>() > available + 0.5;
        let width = (available - if overflow { CONTROL_WIDTH } else { 0.0 }).max(1.0);
        let reveal = self.tab_reveal.take();
        let output = ui
            .allocate_ui_with_layout(
                Vec2::new(width, 36.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.style_mut().always_scroll_the_only_direction = true;
                    let mut scroll = egui::ScrollArea::horizontal()
                        .id_salt("tabs")
                        .max_width(width)
                        .min_scrolled_width(0.0)
                        .auto_shrink([false, true])
                        .animated(false)
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .scroll_source(egui::scroll_area::ScrollSource {
                            drag: egui::scroll_area::DragScroll::Never,
                            ..Default::default()
                        });
                    if let Some(offset) = self.tab_scroll.take() {
                        scroll = scroll.horizontal_scroll_offset(offset);
                    }
                    scroll.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.spacing_mut().button_padding = Vec2::ZERO;
                            for (index, (id, name, width)) in tabs.into_iter().enumerate() {
                                ui.push_id(id, |ui| {
                                    self.group_tab(ui, index, name, width, reveal == Some(id))
                                });
                            }
                        });
                    })
                },
            )
            .inner;
        if overflow {
            let offset = output.state.clamped_offset().x;
            let max_offset = (output.content_size.x - output.inner_rect.width()).max(0.0);
            let drag_step = ui.input(|input| {
                if self.dragging.is_some() && input.pointer.primary_down() {
                    320.0 * input.stable_dt.min(0.05)
                } else {
                    0.0
                }
            });
            let viewport = output.inner_rect;
            let mut scroll_by = match ui
                .ctx()
                .pointer_hover_pos()
                .filter(|p| viewport.contains(*p))
            {
                Some(pos) if pos.x < viewport.left() + 24.0 => -drag_step,
                Some(pos) if pos.x > viewport.right() - 24.0 => drag_step,
                _ => 0.0,
            };
            ui.allocate_ui_with_layout(
                Vec2::splat(32.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.spacing_mut().button_padding = Vec2::ZERO;
                    ui.spacing_mut().interact_size.y = 13.0;
                    for (label, direction, enabled, hint) in [
                        (
                            "←",
                            -1.0,
                            offset > 0.5,
                            "向左捲動分頁；也可在分頁列使用滾輪",
                        ),
                        (
                            "→",
                            1.0,
                            offset < max_offset - 0.5,
                            "向右捲動分頁；也可在分頁列使用滾輪",
                        ),
                    ] {
                        let button =
                            egui::Button::new(egui::RichText::new(label).size(11.0).color(MUTED))
                                .min_size(Vec2::new(32.0, 13.0));
                        let response = ui.add_enabled(enabled, button).on_hover_text(hint);
                        if response.clicked() {
                            scroll_by = direction * width * 0.8;
                        } else if response.contains_pointer() {
                            scroll_by = direction * drag_step;
                        }
                    }
                },
            );
            let next_offset = (offset + scroll_by).clamp(0.0, max_offset);
            if next_offset != offset {
                self.tab_scroll = Some(next_offset);
                ui.ctx().request_repaint();
            }
        }
        let writable = self.runtime.app.repository_state.allows_writes();
        let clock = ui
            .add_enabled_ui(writable, |ui| icon_button(ui, Icon::Clock))
            .inner;
        let hint = crate::runtime::clock_status_tooltip(
            &self.runtime.clock,
            self.runtime.sync_rx.is_some(),
            ui.style(),
            RED,
        );
        let clock = if writable {
            clock.on_hover_text(hint)
        } else {
            clock.on_disabled_hover_text(hint)
        };
        if clock.clicked() {
            self.begin_time_sync();
        }
    }
    fn search(&mut self, ui: &mut egui::Ui) -> egui::Response {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 8,
                bottom: 6,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let reserve = if self.query.is_empty() { 82.0 } else { 116.0 };
                    let w = (ui.available_width() - reserve).max(60.0);
                    let search_id = egui::Id::unique("vault_search");
                    let paste =
                        limited_edit::prepare_paste(ui, search_id, MAX_ENTRY_CHARS, |_| true);
                    let search = ui.add_sized(
                        [w, 32.0],
                        egui::TextEdit::singleline(&mut self.query)
                            .id(search_id)
                            .char_limit(MAX_ENTRY_CHARS)
                            .hint_text("根據名稱或別名查找"),
                    );
                    drop(paste);
                    if search.changed() {
                        self.selected.clear();
                        self.cancel_drag();
                    }
                    if !self.query.is_empty()
                        && ui
                            .add_sized([28.0, 32.0], egui::Button::new("×"))
                            .on_hover_text("清空搜尋")
                            .clicked()
                    {
                        self.query.clear();
                        self.selected.clear();
                        self.cancel_drag();
                    }
                    self.refresh_projection();
                    let count = self.projection.ids.len();
                    let all_selected = count != 0 && self.selected.len() == count;
                    let button = egui::Button::new(if all_selected {
                        "取消全選"
                    } else {
                        "全選"
                    })
                    .min_size(Vec2::new(76.0, 32.0));
                    if ui
                        .add_enabled(count > 0, button)
                        .on_hover_text("選取或取消目前列表的全部結果")
                        .clicked()
                    {
                        if all_selected {
                            self.selected.clear();
                        } else {
                            self.select_all_visible();
                        }
                    }
                    search
                })
                .inner
            })
            .inner
    }
    fn row(&mut self, ui: &mut egui::Ui, index: usize, primary_press: Option<Pos2>) -> bool {
        let writable = self.runtime.app.repository_state.allows_writes();
        let h = ROW_HEIGHT;
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
        let searching = self.searching();
        let model_index = self.model.entry_slot(self.projection.ids[index]);
        let entry = &self.model.entries[model_index];
        let entry_id = entry.record.id;
        let group_label = searching.then(|| self.model.group_names(entry, "／"));
        let has_description = !entry.record.description.is_empty();
        let y = r.bottom() - 21.0;
        let action_width = 32.0 + 4.0 + 32.0;
        let actions = Rect::from_min_size(
            Pos2::new(r.right() - 12.0 - action_width, y - 16.0),
            Vec2::new(action_width, 32.0),
        );
        let body = Rect::from_min_max(
            Pos2::new(r.left(), r.top() + 28.0),
            Pos2::new(actions.left() - 4.0, r.bottom()),
        );
        let title = Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + 28.0));
        let row_sense = if writable && !searching {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let title_response =
            ui.interact(title, egui::Id::unique(("row_title", entry_id)), row_sense);
        let body_response = ui.interact(body, egui::Id::unique(("row", entry_id)), row_sense);
        let focused = title_response.has_focus() || body_response.has_focus();
        let resp = (title_response | body_response).on_hover_text({
            let mut hint = entry.record.name.clone();
            if !entry.record.alias.is_empty() {
                hint.push_str("\n別名：");
                hint.push_str(&entry.record.alias);
            }
            if has_description {
                hint.push('\n');
                hint.push_str(&entry.record.description);
            }
            if let Some(label) = &group_label {
                hint.push_str("\n分組：");
                hint.push_str(label);
            }
            hint
        });
        // A drag's source is the row under the actual left-button press,
        // not the row under a later right press while the left button is held.
        if writable
            && !searching
            && let Some(pos) = primary_press
            && ui.clip_rect().contains(pos)
            && (title.contains(pos) || body.contains(pos))
            && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
        {
            self.drag_origin = Some(entry_id);
        }
        let selected = self.selected.contains(&entry_id);
        ui.painter().rect_filled(
            r,
            0,
            if selected {
                if index.is_multiple_of(2) {
                    SELECTED_A
                } else {
                    SELECTED_B
                }
            } else if resp.hovered() {
                HOVER
            } else if index.is_multiple_of(2) {
                ROW_A
            } else {
                ROW_B
            },
        );
        if selected {
            ui.painter().rect_filled(
                Rect::from_min_size(r.min, Vec2::new(3.0, r.height())),
                0,
                ACCENT,
            );
        }
        if focused {
            ui.painter().rect_stroke(
                r.shrink(1.0),
                0,
                Stroke::new(1.0, ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        let p = ui.painter().with_clip_rect(r.shrink2(Vec2::new(12.0, 0.0)));
        let inner_width = (r.width() - 24.0).max(0.0);
        let header_y = r.top() + 18.0;
        // Notes use their natural width up to 52%; names keep the remaining space.
        let note_limit = inner_width * 0.52;
        let description = has_description
            .then(|| single_line(&p, &entry.record.description, 12.0, MUTED, note_limit));
        let note_width = description.as_ref().map_or(0.0, |g| g.size().x + 12.0);
        let name_width = (inner_width - note_width).max(0.0);
        let name = single_line(&p, &entry.record.name, 16.0, NAME_COLOR, name_width);
        let name_rect = Rect::from_min_max(
            r.min + Vec2::new(12.0, 0.0),
            r.min + Vec2::new(12.0 + name_width, 28.0),
        );
        p.with_clip_rect(name_rect).galley(
            Pos2::new(name_rect.left(), header_y - name.size().y / 2.0),
            name,
            NAME_COLOR,
        );
        if let Some(note) = description {
            let note_rect = Rect::from_min_max(
                Pos2::new(r.right() - 12.0 - note.size().x, r.top()),
                Pos2::new(r.right() - 12.0, r.top() + 28.0),
            );
            p.with_clip_rect(note_rect).galley(
                Pos2::new(note_rect.left(), header_y - note.size().y / 2.0),
                note,
                MUTED,
            );
        }
        let code = self
            .otp_cache
            .display(&entry.record, self.runtime.frame_time);
        let (code_font, code_color) = if code.digits.len() == 8 {
            (FontId::monospace(27.0), INK)
        } else {
            (FontId::proportional(12.0), RED)
        };
        let code_galley = p.layout_no_wrap(code.formatted.clone(), code_font, code_color);
        let code_right = r.left() + 12.0 + code_galley.size().x;
        p.galley(
            Pos2::new(r.left() + 12.0, y - code_galley.size().y / 2.0),
            code_galley,
            code_color,
        );
        let mut labels = Rect::from_min_max(
            Pos2::new(code_right + 10.0, y - 12.0),
            Pos2::new(actions.left() - 8.0, y + 12.0),
        );
        let alias = (!entry.record.alias.is_empty() && labels.width() > 0.0).then(|| {
            p.layout_no_wrap(
                entry.record.alias.clone(),
                FontId::proportional(16.0),
                NAME_COLOR,
            )
        });
        let group = group_label.filter(|_| labels.width() > 16.0).map(|label| {
            // Share the space when both labels are long, otherwise let the longer one expand.
            let reserved = alias
                .as_ref()
                .map_or(0.0, |a| (a.size().x + 8.0).min(labels.width() * 0.5));
            single_line(&p, &label, 11.0, MUTED, labels.width() - reserved)
        });
        if let Some(alias) = alias {
            let mut alias_rect = labels;
            if let Some(group) = &group {
                alias_rect.min.x += group.size().x + 8.0;
            }
            let x = alias_rect.right() - alias.size().x;
            p.with_clip_rect(alias_rect).galley(
                Pos2::new(x, y - alias.size().y / 2.0),
                alias,
                NAME_COLOR,
            );
            labels.max.x = x.max(alias_rect.left()) - 8.0;
        }
        if let Some(group) = group {
            p.with_clip_rect(labels).galley(
                Pos2::new(labels.right() - group.size().x, y - group.size().y / 2.0),
                group,
                MUTED,
            );
        }
        // The row has already reserved its full height. Its buttons must not
        // advance the parent cursor again and overlap the next row's boundary.
        let mut action_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("row_actions", entry_id))
                .max_rect(actions),
        );
        action_ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ui
                .add_enabled_ui(code.digits.len() == 8, |ui| {
                    icon_button(ui, Icon::Copy).on_hover_text("複製驗證碼")
                })
                .inner
                .clicked()
            {
                ui.ctx().copy_text(code.digits.clone());
                self.notify("已複製 8 位驗證碼");
            }
            let more = icon_button(ui, Icon::More).on_hover_text("更多操作");
            egui::Popup::menu(&more).show(|ui| {
                if ui
                    .add_enabled(
                        self.runtime.app.repository_state.allows_growth(),
                        egui::Button::new(EDIT_ENTRY_TITLE),
                    )
                    .clicked()
                {
                    self.edit(ui.ctx(), Some(entry_id));
                    ui.close();
                }
                if !searching {
                    let count = self.model.entries[model_index].memberships.len();
                    let available = self.runtime.app.repository_state.allows_growth()
                        && count < self.model.groups.len();
                    ui.add_enabled_ui(available, |ui| {
                        ui.menu_button("移動至分組", |ui| {
                            self.group_menu(ui, GroupTransfer::Move(model_index))
                        });
                        ui.menu_button("複製到分組", |ui| {
                            self.group_menu(ui, GroupTransfer::Copy(model_index))
                        });
                    });
                    if count > 1
                        && ui
                            .add_enabled(writable, egui::Button::new("從分組移除"))
                            .clicked()
                    {
                        self.remove_from_group(model_index);
                        ui.close();
                    }
                    if ui.button("查看資料").clicked() {
                        let dialog = Dialog::details(&self.model, &self.model.entries[model_index]);
                        self.open_dialog(ui.ctx(), dialog);
                        ui.close();
                    }
                    if ui.button("匯出 WinAuth2 XML").clicked() {
                        self.open_export(ui.ctx(), ExportTarget::Xml(entry_id));
                        ui.close();
                    }
                }
                ui.separator();
                if ui
                    .add_enabled(
                        writable,
                        egui::Button::new(egui::RichText::new("刪除驗證器").color(RED)),
                    )
                    .clicked()
                {
                    self.open_dialog(ui.ctx(), Dialog::Delete(vec![entry_id]));
                    ui.close();
                }
            });
        });
        // Plain click toggles a single selection; Ctrl toggles only this row.
        // Editing remains available in the More menu.
        if resp.clicked() {
            if ui.input(|i| i.modifiers.ctrl) {
                if !self.selected.insert(entry_id) {
                    self.selected.remove(&entry_id);
                }
            } else {
                let was_only_selection =
                    self.selected.len() == 1 && self.selected.contains(&entry_id);
                self.selected.clear();
                if !was_only_selection {
                    self.selected.insert(entry_id);
                }
            }
        }
        if self.dragging.is_none()
            && self.drag_origin == Some(entry_id)
            && resp.drag_started_by(egui::PointerButton::Primary)
            && !ui.input(|i| i.modifiers.ctrl)
        {
            self.dragging = Some(model_index);
        }
        if resp.contains_pointer()
            && !searching
            && self
                .dragged_entry()
                .is_some_and(|dragged| dragged.record.id != entry_id)
        {
            let below = ui.input(|i| i.pointer.hover_pos().is_some_and(|p| p.y > r.center().y));
            self.drop = Some(DropTarget::GroupSlot(index + usize::from(below)));
            let y = if below { r.bottom() } else { r.top() };
            ui.painter().line_segment(
                [Pos2::new(r.left(), y), Pos2::new(r.right(), y)],
                Stroke::new(2.0, ACCENT),
            );
        }
        focused
    }
    fn entry_list(&mut self, ui: &mut egui::Ui) -> bool {
        if !window_hidden(ui.ctx()) {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 2.0), Sense::hover());
        ui.painter().rect_filled(bar, 0, LINE);
        let progress = self.runtime.frame_time.rem_euclid(30_000) as f32 / 30_000.0;
        ui.painter().rect_filled(
            Rect::from_min_size(bar.min, Vec2::new(bar.width() * progress, bar.height())),
            0,
            ACCENT,
        );
        self.refresh_projection();
        let primary_press = ui.input(|input| {
            input.events.iter().rev().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            })
        });
        let list_height = (ui.available_height() - FOOTER_HEIGHT).max(60.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        // Search covers every group, so it needs only one current scroll state.
        // Ordinary lists retain their individual group positions.
        let searching = self.searching();
        let scroll_key = ("entries", (!searching).then_some(self.group));
        let reset_search_scroll = std::mem::take(&mut self.projection.reset_search_scroll);
        if searching && reset_search_scroll {
            // Match ScrollArea's conversion of its salt before composing the ID.
            let id = ui.make_persistent_id(egui::IdSalt::new(scroll_key));
            ui.ctx()
                .data_mut(|data| data.remove::<egui::scroll_area::State>(id));
        }
        let scroll = egui::ScrollArea::vertical()
            .id_salt(scroll_key)
            .auto_shrink([false, false])
            .max_height(list_height);
        if self.projection.ids.is_empty() {
            scroll.show(ui, |ui| {
                ui.add_space(45.0);
                ui.vertical_centered(|ui| {
                    ui.label("沒有符合的驗證器");
                    ui.label(egui::RichText::new("換個名稱搜尋，或匯入驗證器。").color(MUTED));
                });
            });
            return false;
        }
        scroll
            .show_rows(ui, ROW_HEIGHT, self.projection.ids.len(), |ui, range| {
                let mut row_focused = false;
                for index in range {
                    row_focused |= self.row(ui, index, primary_press);
                }
                if self.dragging.is_some()
                    && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
                {
                    let clip = ui.clip_rect();
                    if clip.contains(pos) {
                        let delta = if pos.y < clip.top() + 24.0 {
                            8.0
                        } else if pos.y > clip.bottom() - 24.0 {
                            -8.0
                        } else {
                            0.0
                        };
                        if delta != 0.0 {
                            ui.scroll_with_delta(Vec2::new(0.0, delta));
                        }
                    }
                }
                row_focused
            })
            .inner
    }
    fn footer(&mut self, ui: &mut egui::Ui) {
        let writable = self.runtime.app.repository_state.allows_writes();
        egui::Frame::NONE
            .fill(PANEL)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let narrow = ui.available_width() < 340.0;
                let add_width = if narrow { 64.0 } else { 76.0 };
                let action_width = if narrow { 44.0 } else { 52.0 };
                let left_width = ui.available_width() - add_width - 6.0;
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(left_width, 32.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_size(Vec2::new(left_width, 32.0));
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if self.selected.is_empty() {
                                let count_label = if self.searching() {
                                    self.refresh_projection();
                                    format!("找到 {} 個驗證器", self.projection.ids.len())
                                } else {
                                    format!(
                                        "總共 {} 個，本組 {} 個",
                                        self.model.entries.len(),
                                        self.model.group_count(self.group)
                                    )
                                };
                                ui.label(egui::RichText::new(count_label).size(11.0).color(MUTED));
                                if ui
                                    .small_button("說明")
                                    .on_hover_text("版本、專案與授權")
                                    .clicked()
                                {
                                    self.open_dialog(ui.ctx(), Dialog::Info);
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new(format!("已選 {}", self.selected.len()))
                                        .size(12.0),
                                );
                                if !self.searching() {
                                    let enabled = self.runtime.app.repository_state.allows_growth()
                                        && self.model.groups.len() > 1
                                        && (self.selected.len() > 1
                                            || self
                                                .selected
                                                .first()
                                                .and_then(|id| self.model.entry(*id))
                                                .is_some_and(|e| {
                                                    e.memberships.len() < self.model.groups.len()
                                                }));
                                    ui.add_enabled_ui(enabled, |ui| {
                                        let button = ui.add_sized(
                                            [action_width, 32.0],
                                            egui::Button::new("移動"),
                                        );
                                        if enabled {
                                            egui::Popup::menu(&button).show(|ui| {
                                                self.group_menu(ui, GroupTransfer::MoveSelected)
                                            });
                                        }
                                    });
                                }
                                if ui
                                    .add_enabled_ui(writable, |ui| {
                                        ui.add_sized(
                                            [action_width, 32.0],
                                            egui::Button::new(
                                                egui::RichText::new("刪除").color(RED),
                                            ),
                                        )
                                    })
                                    .inner
                                    .clicked()
                                {
                                    self.open_dialog(
                                        ui.ctx(),
                                        Dialog::Delete(self.selected.iter().copied().collect()),
                                    );
                                }
                                if ui
                                    .add_sized([action_width, 32.0], egui::Button::new("取消"))
                                    .clicked()
                                {
                                    self.selected.clear();
                                }
                            }
                        },
                    );
                    let can_add = self.runtime.app.repository_state.allows_growth();
                    let label = egui::RichText::new("＋ 新增");
                    let button = if can_add {
                        egui::Button::new(label.color(ON_ACCENT)).fill(BLUE)
                    } else {
                        egui::Button::new(label)
                    };
                    let add = ui
                        .add_enabled_ui(can_add, |ui| ui.add_sized([add_width, 32.0], button))
                        .inner
                        .on_disabled_hover_text(if writable {
                            GROWTH_LIMIT_NOTICE
                        } else {
                            READ_ONLY_UPDATE_NOTICE
                        });
                    if can_add {
                        let menu = egui::Popup::menu(&add);
                        if add.clicked() && !menu.is_open() {
                            if let Err(error) = self
                                .runtime
                                .check_add_access(AddAction::Menu(menu.get_id()))
                            {
                                self.warn(error);
                            }
                            return;
                        }
                        menu.align(egui::emath::RectAlign::TOP_END).show(|ui| {
                            if ui.button("從密鑰恢復").clicked() {
                                self.edit(ui.ctx(), None);
                                ui.close();
                            }
                            if ui.button(email_recovery::TITLE).clicked() {
                                self.open_email_recovery(ui.ctx());
                                ui.close();
                            }
                            if ui.button(create_bind::TITLE).clicked() {
                                self.open_create_bind(ui.ctx());
                                ui.close();
                            }
                        });
                    }
                });
            });
    }
    fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        if !self.runtime.app.repository_state.allows_writes()
            && dialog.requires_writable_settings()
            && !matches!(dialog, Dialog::CreateBind(_))
        {
            DialogEditor::reset_all(ctx);
            return;
        }
        let mut keep = true;
        let (title, close_label) = match &dialog {
            Dialog::Import(_) => ("匯入驗證器", "取消恢復"),
            Dialog::EmailRecovery(_) => (email_recovery::TITLE, "取消恢復"),
            Dialog::CreateBind(_) => (create_bind::TITLE, "關閉建立並綁定"),
            Dialog::GroupImport(_) => (group_import::TITLE, "關閉分組匯入"),
            Dialog::FullRestore(_) => (full_restore::TITLE, "關閉完整還原"),
            Dialog::Edit { .. } => (EDIT_ENTRY_TITLE, "關閉編輯"),
            Dialog::Details { .. } => ("驗證器資料", "關閉驗證器資料"),
            Dialog::Export(form) => (form.format().title(), "關閉匯出"),
            Dialog::Delete(ids) if ids.len() > 1 => ("確認刪除", "關閉刪除確認"),
            Dialog::Delete(_) => ("確定要刪除下列驗證器？", "關閉刪除確認"),
            Dialog::Groups { .. } => ("分組管理", "取消分組變更"),
            Dialog::Info => ("BNAuth", "關閉說明"),
        };
        let mut close_requested = false;
        let width = (ctx.content_rect().width() - 40.0).clamp(240.0, 370.0);
        let height = (ctx.content_rect().height() - 100.0).max(220.0);
        let id = egui::Id::unique(("dialog", std::mem::discriminant(&dialog)));
        let previous_size = ctx.memory(|memory| memory.area_rect(id).map(|rect| rect.size()));
        let response = egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(width);
            ui.set_max_height(height);
            let header = ui.horizontal_top(|ui| {
                // Keep the full title column so the close button stays at the right edge.
                let title_width =
                    (ui.available_width() - 28.0 - ui.spacing().item_spacing.x).max(1.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(title_width, 28.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(title_width);
                        ui.add(egui::Label::new(egui::RichText::new(title).heading()).wrap());
                    },
                );
                if ui
                    .add_enabled_ui(
                        match &dialog {
                            Dialog::Export(_) => self.runtime.export_job.is_none(),
                            Dialog::GroupImport(_) => self.runtime.group_import_rx.is_none(),
                            Dialog::FullRestore(_) => self.runtime.full_restore_rx.is_none(),
                            Dialog::CreateBind(form) => !form.waiting(),
                            _ => true,
                        },
                        |ui| ui.add_sized([28.0, 28.0], egui::Button::new("×")),
                    )
                    .inner
                    .on_hover_text(close_label)
                    .clicked()
                {
                    close_requested = true;
                }
            });
            let mut content_height =
                height - header.response.rect.height() - ui.spacing().item_spacing.y;
            if matches!(dialog, Dialog::Groups { .. }) {
                content_height -= 32.0 + ui.spacing().item_spacing.y;
            }
            let mut group_action = None;
            let mut rename_response = None;
            egui::ScrollArea::vertical()
                .max_height(content_height.max(1.0))
                .show(ui, |ui| match &mut dialog {
                    Dialog::Import(form) => {
                        keep = self.import_dialog(ui, form);
                    }
                    Dialog::EmailRecovery(form) => keep = self.email_recovery_dialog(ui, form),
                    Dialog::CreateBind(form) => keep = self.create_bind_dialog(ui, form),
                    Dialog::Export(form) => self.file_export_dialog(ui, form),
                    Dialog::GroupImport(form) => keep = self.group_import_dialog(ui, form),
                    Dialog::FullRestore(form) => keep = self.full_restore_dialog(ui, form),
                    Dialog::Edit { id, fields, error } => {
                        ui.add_space(10.0);
                        let (name, _, alias) = fields.show(ui, Some("BattleTag 或自訂名稱"));
                        if name.changed()
                            && *error == bnauth_core::MISSING_ENTRY_NAME
                            && !fields.name.trim().is_empty()
                        {
                            error.clear();
                        }
                        if alias.changed() {
                            fields.invalid_alias =
                                self.model.check_alias(&fields.alias, Some(*id)).is_err();
                        }
                        if fields.invalid_alias {
                            show_invalid_field(ui, &alias);
                        }
                        if !error.is_empty() {
                            ui.colored_label(RED, error.as_str());
                        }
                        ui.add_space(12.0);
                        let (apply, _) = app_runtime::ActionButtons::Apply.show_row(
                            ui,
                            !fields.invalid_alias,
                            |_| {},
                        );
                        if apply {
                            match self.save_entry_edit(*id, fields) {
                                Ok(()) => keep = false,
                                Err(e) => *error = e,
                            }
                        }
                    }
                    Dialog::Details { record, group_name } => {
                        ui.add_space(12.0);
                        ui.label(egui::RichText::new(&record.name).size(18.0));
                        if !record.alias.is_empty() {
                            ui.label(format!("別名：{}", record.alias));
                        }
                        if !record.description.is_empty() {
                            ui.label(&record.description);
                        }
                        let serial = record.serial.as_deref().map(bnauth_core::display_serial);
                        let mut secret = record.secret.hex();
                        secret.make_ascii_uppercase();
                        for (label, value) in [
                            ("分組", group_name.as_str()),
                            ("序號", serial.as_deref().unwrap_or("尚未提供")),
                            (
                                "還原碼",
                                record.restore_code.as_deref().unwrap_or("尚未提供"),
                            ),
                            ("長密鑰", secret.as_str()),
                        ] {
                            ui.separator();
                            ui.label(egui::RichText::new(label).size(12.0).color(MUTED));
                            ui.add(egui::Label::new(value).selectable(true).wrap());
                        }
                    }
                    Dialog::Delete(ids) => {
                        keep = self.delete_confirmation(ui, ids);
                    }
                    Dialog::Groups {
                        draft,
                        name,
                        reveal_new_group,
                        rename,
                        error,
                    } => {
                        ui.label(
                            egui::RichText::new(format!("{} 組", draft.groups.len()))
                                .size(12.0)
                                .color(MUTED),
                        );
                        let can_grow = self.runtime.app.repository_state.allows_growth();
                        if rename.is_some()
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            })
                        {
                            *rename = None;
                            DialogEditor::GroupRename.reset(ctx);
                        }
                        for (index, g) in draft.groups.iter().enumerate() {
                            ui.scope_builder(
                                egui::UiBuilder::new()
                                    .scope_id(ui.make_persistent_id(("managed_group", g.id))),
                                |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.spacing_mut().button_padding = Vec2::new(6.0, 4.0);
                                        let name_width = (ui.available_width() - 130.0).max(40.0);
                                        let count = self.model.group_count(g.id);
                                        if let Some(edit) =
                                            rename.as_mut().filter(|edit| edit.id == g.id)
                                        {
                                            let mut output = limited_edit::group_name(
                                                ui,
                                                &mut edit.name,
                                                Some(name_width),
                                            );
                                            edit.error.show_border(
                                                ui,
                                                &output.response,
                                                draft,
                                                &edit.name,
                                                Some(g),
                                            );
                                            if edit.focus {
                                                output.response.request_focus();
                                                output.state.cursor.set_char_range(Some(
                                                    egui::text::CCursorRange::select_all_str(
                                                        &edit.name,
                                                    ),
                                                ));
                                                output.state.store(ui.ctx(), output.response.id);
                                                output
                                                    .response
                                                    .scroll_to_me(Some(egui::Align::Center));
                                                edit.focus = false;
                                            } else {
                                                rename_response = Some(output.response);
                                            }
                                        } else {
                                            let label = group_count_label(&g.name, count);
                                            let group_name = ui
                                                .add_sized(
                                                    [name_width, 28.0],
                                                    egui::Button::selectable(false, ())
                                                        .frame_when_inactive(true)
                                                        .left_text(clipped_button_label(
                                                            ui, &label, name_width,
                                                        )),
                                                )
                                                .on_hover_text(if g.is_ungrouped {
                                                    format!("{label}\n系統分組，不能改名或刪除")
                                                } else if !can_grow {
                                                    label.clone()
                                                } else {
                                                    format!("{label}\n雙擊名稱以改名")
                                                });
                                            if can_grow
                                                && !g.is_ungrouped
                                                && group_name.double_clicked()
                                            {
                                                group_action = Some(GroupAction::Rename(index));
                                            }
                                        }
                                        if !g.is_ungrouped {
                                            let buttons = egui::UiBuilder::new()
                                                .scope_id(ui.make_persistent_id("group_actions"))
                                                .layout(egui::Layout::right_to_left(
                                                    egui::Align::Center,
                                                ));
                                            ui.scope_builder(buttons, |ui| {
                                                let delete = egui::Button::new("刪除")
                                                    .min_size(Vec2::new(48.0, 28.0));
                                                if ui.add_enabled(count == 0, delete).clicked() {
                                                    group_action = Some(GroupAction::Delete(index));
                                                }
                                                for (arrow, hint, delta) in [
                                                    ("↓", "向下移動分組", 1),
                                                    ("↑", "向上移動分組", -1),
                                                ] {
                                                    if ui
                                                        .add_sized(
                                                            [32.0, 28.0],
                                                            egui::Button::new(arrow),
                                                        )
                                                        .on_hover_text(hint)
                                                        .clicked()
                                                    {
                                                        group_action =
                                                            Some(GroupAction::Move(index, delta));
                                                    }
                                                }
                                            });
                                        }
                                    })
                                },
                            );
                            if let Some(message) = rename
                                .as_ref()
                                .filter(|edit| edit.id == g.id)
                                .and_then(|edit| edit.error.message.as_deref())
                            {
                                ui.colored_label(RED, message);
                            }
                        }
                        ui.separator();
                        let add_group = ui.add_enabled_ui(can_grow, |ui| {
                            ui.label("新增分組");
                            let new_group = limited_edit::group_name(ui, name, None).response;
                            error.show_border(ui, &new_group, draft, name, None);
                            if new_group.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                group_action = Some(GroupAction::Add);
                            }
                            if let Some(message) = &error.message {
                                ui.colored_label(RED, message);
                            }
                            new_group
                        });
                        // An inserted row or validation message changes the bounds on the next pass.
                        if std::mem::take(reveal_new_group) || add_group.inner.gained_focus() {
                            add_group.response.scroll_to_me(None);
                        }
                    }
                    Dialog::Info => {
                        ui.label(concat!("本地戰網驗證器，版本 ", env!("CARGO_PKG_VERSION")));
                        ui.label("Copyright © 2026 EK · MIT 授權");
                        ui.hyperlink("https://github.com/EKE00372/BNAuth");
                        ui.label("資料自動保存於EXE同目錄的BNAuth.bnauth。");
                        ui.add_space(12.0);
                        ui.label("字型授權");
                        ui.label("字型來源：有愛黑體（Nowar Sans）");
                        ui.label("授權：SIL Open Font License 1.1")
                            .on_hover_text("右鍵可複製完整授權")
                            .context_menu(|ui| {
                                if ui.button("複製完整授權").clicked() {
                                    ctx.copy_text(bundled_licenses());
                                    ui.close();
                                }
                            });
                    }
                });
            if let Dialog::Groups {
                draft,
                name,
                reveal_new_group,
                rename,
                error,
            } = &mut dialog
            {
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 32.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if ui
                            .add_sized([64.0, 32.0], egui::Button::new("套用").fill(BLUE))
                            .clicked()
                        {
                            group_action = Some(GroupAction::Apply);
                        }
                        if ui
                            .add_sized([64.0, 32.0], egui::Button::new("取消"))
                            .clicked()
                        {
                            keep = false;
                        }
                    },
                );
                // A later control can take focus. Finish renaming once, after all controls.
                let lost_focus = rename_response.is_some_and(|r| r.lost_focus() && !r.has_focus());
                if keep
                    && !close_requested
                    && (lost_focus || group_action.is_some())
                    && finish_group_rename(draft, rename, group_action.as_ref(), ctx)
                {
                    match group_action {
                        Some(GroupAction::Rename(index)) => {
                            let group = &draft.groups[index];
                            DialogEditor::GroupRename.reset(ctx);
                            *rename = Some(GroupRename {
                                id: group.id,
                                index,
                                name: group.name.clone(),
                                focus: true,
                                error: GroupNameFeedback::default(),
                            });
                            error.message = None;
                        }
                        Some(GroupAction::Move(index, delta)) => {
                            error.message = draft.move_group_at(index, delta).err();
                        }
                        Some(GroupAction::Delete(index)) => {
                            error.message = draft.delete_group_at(index, &self.model).err();
                        }
                        Some(GroupAction::Add | GroupAction::Apply) => {
                            let add_only = matches!(group_action, Some(GroupAction::Add));
                            if (add_only || !name.is_empty())
                                && let Err(e) = draft.add_group(name)
                            {
                                error.reject(e);
                                *reveal_new_group = true;
                            } else {
                                name.clear();
                                if add_only {
                                    DialogEditor::NewGroupName.reset(ctx);
                                    *error = GroupNameFeedback::default();
                                    *reveal_new_group = true;
                                } else if draft.changed_from(&self.model)
                                    && let Err(e) = self.save_groups(draft)
                                {
                                    error.message = Some(e);
                                } else {
                                    keep = false;
                                }
                            }
                        }
                        None => {}
                    }
                }
                if *reveal_new_group {
                    ctx.memory_mut(|m| m.request_focus(DialogEditor::NewGroupName.id()));
                    ctx.request_repaint();
                }
            }
        });
        // Modal anchors use the previous measured size. Reposition changed layouts
        // before presenting the frame; stable layouts still need only one pass.
        if previous_size.is_none_or(|size| (size - response.response.rect.size()).length() > 0.5) {
            ctx.request_discard("Modal size changed; recenter before painting");
        }
        if keep && close_requested {
            // Only the explicit close button dismisses a dialog. Backdrop clicks
            // and Escape must never discard an import draft or its preview.
            keep = match &mut dialog {
                Dialog::CreateBind(form) => !form.request_close(),
                _ => false,
            };
        }
        if keep {
            self.dialog = Some(dialog);
        } else {
            // Drop the pending check with the form so a late reply cannot send a request.
            self.runtime.add_check = None;
            DialogEditor::reset_all(ctx);
        }
    }
}

impl BnAuthApp {
    fn app_ui(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        if ctx.input(|input| input.pointer.button_pressed(egui::PointerButton::Primary)) {
            self.cancel_drag();
        }
        root.painter().rect_filled(root.max_rect(), 0, BG);
        self.window_chrome.show(root);
        if self.runtime.close_requested && !self.runtime.close_blocked() {
            self.cancel_drag();
            root.label("正在關閉");
            return;
        }
        if self.startup_ui(root) {
            self.cancel_drag();
            self.show_dialog(&ctx);
            return;
        }
        if self.runtime.app.shows_save_status() {
            self.cancel_drag();
            self.saving_ui(root);
            return;
        }
        self.drop = None;
        root.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
        let repository = self.runtime.app.repository_state;
        let writable = repository.allows_writes();
        if !writable {
            self.cancel_drag();
            if app_runtime::read_only_banner(root, !repository.cleanup_required) {
                if let Err(error) = self.reload_with_clock_cancel() {
                    self.warn(error);
                }
                return;
            }
        }
        let search = self.search(root);
        self.tabs(root);
        let row_focused = self.entry_list(root);
        let drag_active = self.drag_origin.is_some();
        if drag_active && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.cancel_drag();
        }
        if ctx.input(|i| i.pointer.button_released(egui::PointerButton::Primary)) {
            if let (Some(index), Some(target)) = (self.dragging, self.drop.take())
                && self.dragged_entry().is_some()
            {
                let result = match target {
                    DropTarget::GroupSlot(slot) => self.reorder_entry(index, slot),
                    DropTarget::Group { id } => {
                        self.transfer_to_group(GroupTransfer::Move(index), id)
                    }
                };
                if let Err(error) = result {
                    self.notify(error);
                }
            }
            self.cancel_drag();
        }
        // Row actions, drops and the footer's batch move can all start a save.
        // Selection still describes the old list until the save completes.
        if !self.runtime.app.shows_save_status() {
            self.footer(root);
        }
        if self.runtime.app.shows_save_status() {
            ctx.request_discard("Refresh after submitting a list edit");
            return;
        }
        // Escape can release the search field before widgets run and close a
        // menu during show(). any_popup_open includes menus drawn this pass.
        let list_has_input = row_focused
            || ctx.memory(|m| m.focused().is_none() && !m.had_focus_last_frame(search.id));
        if list_has_input
            && self.dialog.is_none()
            && self.runtime.add_check.is_none()
            && !drag_active
            && !ctx.any_popup_open()
        {
            // Holding a key while dismissing a menu or editor must not
            // repeat that action on the list once it receives input again.
            let pressed = |key, modifiers| {
                ctx.input(|input| {
                    input.events.iter().any(|event| {
                        matches!(event, egui::Event::Key {
                            key: k, modifiers: m, pressed: true, repeat: false, ..
                        } if *k == key && m.matches_exact(modifiers))
                    })
                })
            };
            if pressed(egui::Key::A, egui::Modifiers::CTRL) {
                self.select_all_visible();
            }
            if pressed(egui::Key::Escape, egui::Modifiers::NONE) {
                self.selected.clear();
            }
            if writable
                && !self.selected.is_empty()
                && pressed(egui::Key::Delete, egui::Modifiers::NONE)
            {
                self.open_dialog(
                    &ctx,
                    Dialog::Delete(self.selected.iter().copied().collect()),
                );
            }
        }
        self.show_dialog(&ctx);
    }
    fn show_notifications(&mut self, ctx: &egui::Context) {
        let Some((messages, remaining)) = self.notifications.visible_for(Instant::now()) else {
            return;
        };
        ctx.request_repaint_after(remaining);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("toast"),
        ));
        let content = ctx.content_rect();
        let mut bottom = content.center_bottom() - Vec2::new(0.0, FOOTER_HEIGHT + 9.0);
        for message in messages.rev() {
            let mut job = egui::text::LayoutJob::simple(
                message.to_owned(),
                FontId::proportional(12.0),
                ON_ACCENT,
                (content.width() - 50.0).max(160.0),
            );
            job.halign = egui::Align::Center;
            let text = painter.layout_job(job);
            let rect = Align2::CENTER_BOTTOM.anchor_size(bottom, text.size() + Vec2::splat(22.0));
            painter.rect(
                rect,
                0,
                TINT,
                Stroke::new(1.0, LINE),
                egui::StrokeKind::Inside,
            );
            painter.galley(
                rect.center() - text.rect.center().to_vec2(),
                text,
                ON_ACCENT,
            );
            bottom.y = rect.top() - 6.0;
        }
    }
    fn schedule_recovery_timeout(&self, ctx: &egui::Context) {
        if let Some(Dialog::EmailRecovery(form)) = &self.dialog
            && let Some(deadline) = form.reply_deadline()
        {
            ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
    }
}

impl eframe::App for BnAuthApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.window_chrome.enforce_window_state(ctx);
        let hidden = window_hidden(ctx);
        if hidden {
            self.cancel_drag();
            self.notifications.pause(Instant::now());
        }
        self.poll_runtime(ctx);
        if hidden {
            self.schedule_recovery_timeout(ctx);
        }
    }
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.app_ui(root);
        // One common exit: loading, saving, cleanup and the normal page all paint
        // important notifications before their display time starts to elapse.
        if !window_hidden(&ctx) {
            self.show_notifications(&ctx);
        }
        self.schedule_recovery_timeout(&ctx);
    }
}

fn window_hidden(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().visible() == Some(false) || i.viewport().minimized == Some(true))
}

#[derive(Default)]
struct GroupNameFeedback {
    duplicate: bool,
    message: Option<String>,
}

fn show_invalid_field(ui: &egui::Ui, field: &egui::Response) {
    ui.painter().rect_stroke(
        field.rect,
        ui.visuals().widgets.inactive.corner_radius,
        Stroke::new(2.0, RED),
        egui::StrokeKind::Inside,
    );
}

fn show_invalid_fields<const N: usize>(
    ui: &egui::Ui,
    fields: [(bool, &egui::Response); N],
    submitted: bool,
) -> bool {
    let mut any_invalid = false;
    for (invalid, field) in fields {
        if invalid {
            show_invalid_field(ui, field);
            if submitted && !any_invalid {
                field.scroll_to_me(None);
            }
            any_invalid = true;
        }
    }
    any_invalid
}

impl GroupNameFeedback {
    fn reject(&mut self, error: GroupEditError) {
        self.message = match error {
            GroupEditError::DuplicateName => None,
            GroupEditError::Message(message) => Some(message),
        };
    }

    fn show_border(
        &mut self,
        ui: &egui::Ui,
        field: &egui::Response,
        draft: &GroupDraft,
        name: &str,
        group: Option<&crate::model::Group>,
    ) {
        if field.changed() {
            self.message = None;
        }
        self.duplicate = !name.is_empty() && draft.group_name_in_use(name, group.map(|g| g.id));
        if self.duplicate {
            show_invalid_field(ui, field);
        }
    }
}

fn finish_group_rename(
    draft: &mut GroupDraft,
    rename: &mut Option<GroupRename>,
    action: Option<&GroupAction>,
    ctx: &egui::Context,
) -> bool {
    let Some(edit) = rename.as_mut() else {
        return true;
    };
    // Deleting the edited row discards its unfinished name.
    if !matches!(action, Some(GroupAction::Delete(index)) if *index == edit.index)
        && let Err(error) = draft.rename_group_at(edit.index, &edit.name)
    {
        edit.error.reject(error);
        edit.focus = true;
        return false;
    }
    *rename = None;
    DialogEditor::GroupRename.reset(ctx);
    true
}

fn single_line(
    painter: &egui::Painter,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    // Keep stored text intact; line breaks become spaces only in the list preview.
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.replace(['\r', '\n', '\t'], " "),
        FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: None,
    };
    painter.layout_job(job)
}

fn clipped_button_label(ui: &egui::Ui, text: &str, width: f32) -> egui::WidgetText {
    let spacing = ui.spacing();
    let text_width = (width - 2.0 * spacing.button_padding.x - spacing.icon_spacing).max(0.0);
    let mut wrap = egui::text::TextWrapping::truncate_at_width(text_width);
    wrap.overflow_character = None;
    egui::WidgetText::from(text)
        .into_galley_impl(
            ui.ctx(),
            ui.style(),
            wrap,
            egui::TextStyle::Button.into(),
            ui.text_valign(),
        )
        .into()
}

fn group_count_label(name: &str, count: usize) -> String {
    format!("{name}  ({count})")
}

fn group_picker(
    ui: &mut egui::Ui,
    model: &VaultModel,
    excluded: Option<&HashSet<Uuid>>,
    selected: Option<Uuid>,
    reveal: bool,
) -> Option<Uuid> {
    let mut choice = None;
    let width = ui.available_width();
    for group in model.groups.iter() {
        if excluded.is_some_and(|set| set.contains(&group.id)) {
            continue;
        }
        let button = match selected {
            Some(id) => egui::Button::selectable(id == group.id, ()).left_text(group.name.as_str()),
            None => egui::Button::new(group_count_label(&group.name, model.group_count(group.id))),
        };
        let response = ui.add(
            button
                .wrap()
                .min_size(Vec2::new(width, GROUP_TARGET_HEIGHT)),
        );
        if reveal && selected == Some(group.id) {
            response.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
        }
        if response.clicked() {
            choice = Some(group.id);
        }
    }
    choice
}

fn icon_button(ui: &mut egui::Ui, icon: Icon) -> egui::Response {
    let resp = ui.add_sized([32.0, 32.0], egui::Button::new(()));
    let c = resp.rect.center();
    let s = Stroke::new(1.3, MUTED);
    let p = ui.painter();
    match icon {
        Icon::Copy => {
            p.rect_stroke(
                Rect::from_center_size(c + Vec2::new(2.0, 2.0), Vec2::new(10.0, 12.0)),
                0,
                s,
                egui::StrokeKind::Inside,
            );
            p.line_segment([c + Vec2::new(-6.0, 3.0), c + Vec2::new(-6.0, -7.0)], s);
            p.line_segment([c + Vec2::new(-6.0, -7.0), c + Vec2::new(3.0, -7.0)], s);
        }
        Icon::Clock => {
            p.circle_stroke(c, 7.0, s);
            p.line_segment([c, c + Vec2::new(0.0, -4.0)], s);
            p.line_segment([c, c + Vec2::new(4.0, 2.0)], s);
        }
        Icon::More => {
            for dy in [-5.0, 0.0, 5.0] {
                p.circle_filled(c + Vec2::new(0.0, dy), 1.3, MUTED);
            }
        }
    }
    resp
}
