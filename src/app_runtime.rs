use super::*;
use crate::runtime::{ImportForm, PendingImport, SYNCING_NOTICE};
use bnauth_app::{Event, Phase};
use bnauth_core::{ErrorCode, OperationError, VaultSnapshot};

fn error_parts(message: Option<&str>, fallback: ErrorCode) -> (&str, Option<&str>) {
    message
        .and_then(OperationError::display_parts)
        .unwrap_or_else(|| {
            (
                fallback.description(),
                message.or(fallback.default_detail()),
            )
        })
}

fn show_error_detail(ui: &mut egui::Ui, detail: Option<&str>) {
    let Some(detail) = detail else { return };
    egui::ScrollArea::vertical()
        .id_salt("operation_error_detail")
        .max_height((ui.available_height() * 0.5).clamp(0.0, 180.0))
        .min_scrolled_height(0.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.colored_label(RED, detail);
        });
}

fn file_status_panel(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE.fill(BG).inner_margin(18).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        contents(ui);
    });
}

fn show_file_error(
    ui: &mut egui::Ui,
    description: &str,
    detail: Option<&str>,
    discard_notice: Option<&str>,
    manual_backup: Option<&bnauth_core::Authenticator>,
    buttons: ActionButtons,
    action_enabled: bool,
) -> (bool, bool) {
    ui.heading(description);
    show_error_detail(ui, detail);
    if let Some(notice) = discard_notice {
        ui.colored_label(RED, notice);
    }
    if let Some(authenticator) = manual_backup {
        // Keep the final actions reachable even with long error paths in the
        // minimum window. The credential values themselves remain selectable.
        let maximum = (ui.available_height() - ui.spacing().interact_size.y * 2.0).max(1.0);
        egui::ScrollArea::vertical()
            .id_salt("created_manual_backup")
            .max_height(maximum)
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show(ui, |ui| create_bind::show_manual_backup(ui, authenticator));
    }
    buttons.show_row(ui, action_enabled, |_| {})
}

pub(super) fn read_only_banner(ui: &mut egui::Ui, can_reload: bool) -> bool {
    const RELOAD: &str = "重新讀取";
    egui::Frame::NONE
        .fill(PANEL)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            let font = egui::FontSelection::Default.resolve(ui.style());
            let notice = ui
                .fonts_mut(|fonts| fonts.layout_no_wrap(READ_ONLY_UPDATE_NOTICE.into(), font, RED));
            let mut row_size = notice.size();
            if can_reload {
                let style: egui::widget_style::ButtonStyle =
                    ui.widget_style(ui.next_auto_id(), &Default::default());
                let style = style.atom_layout;
                let margin = style.frame.total_margin().sum();
                let label = ui.fonts_mut(|fonts| {
                    fonts.layout_no_wrap(RELOAD.into(), style.text_style.font_id, INK)
                });
                let button_size = (label.size() + margin).max(style.min_size);
                row_size.x += ui.spacing().item_spacing.x + button_size.x;
                row_size.y = row_size
                    .y
                    .max(button_size.y)
                    .max(ui.spacing().interact_size.y);
            }
            ui.allocate_ui_with_layout(
                egui::vec2(width, row_size.y),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add_space(((width - row_size.x) * 0.5).max(0.0));
                    ui.label(notice);
                    can_reload && ui.button(RELOAD).clicked()
                },
            )
            .inner
        })
        .inner
}

#[derive(Clone, Copy)]
pub(super) enum ActionButtons {
    Single(&'static str),
    Apply,
    Setup,
    Confirm,
    Retry,
    Abandon,
}

impl ActionButtons {
    pub(super) fn show_row(
        self,
        ui: &mut egui::Ui,
        action_enabled: bool,
        add_left: impl FnOnce(&mut egui::Ui),
    ) -> (bool, bool) {
        let (action, other) = match self {
            Self::Single(label) => (label, None),
            Self::Apply => ("套用", None),
            Self::Setup => ("建立", Some("從備份還原")),
            Self::Confirm => ("確認", Some("取消")),
            Self::Retry => ("重試", Some("放棄")),
            Self::Abandon => ("放棄", Some("返回")),
        };
        egui::containers::Sides::new()
            .height(32.0)
            .shrink_left()
            .show(ui, add_left, |ui| {
                let primary = |ui: &mut egui::Ui| {
                    ui.push_id(action, |ui| {
                        let button = if matches!(self, Self::Apply) {
                            egui::Button::new(egui::RichText::new(action).color(ON_ACCENT))
                                .fill(BLUE)
                        } else {
                            egui::Button::new(action)
                        };
                        ui.add_enabled(action_enabled, button).clicked()
                    })
                    .inner
                };
                let secondary =
                    |ui: &mut egui::Ui| other.is_some_and(|label| ui.button(label).clicked());
                if matches!(self, Self::Confirm | Self::Abandon) {
                    (primary(ui), secondary(ui))
                } else {
                    let other = secondary(ui);
                    (primary(ui), other)
                }
            })
            .1
    }
}

pub(super) enum RecoveryFields {
    Key { embedded_serial: bool },
    Email,
}

enum MaterialField {
    Secret,
    Serial,
    RestoreCode,
}

fn show_material_field(
    ui: &mut egui::Ui,
    text: &mut String,
    field: MaterialField,
) -> egui::text_edit::TextEditOutput {
    let (editor, uppercase, hint) = match field {
        MaterialField::Secret => (DialogEditor::Secret, true, ""),
        MaterialField::Serial => (DialogEditor::Serial, false, "US-1234-5678-9012"),
        MaterialField::RestoreCode => (DialogEditor::RestoreCode, false, "A2C4E6G8J0"),
    };
    let id = editor.id();
    let (focused, owns_ime) =
        ui.memory(|memory| (memory.has_focus(id), memory.owns_ime_events(id)));
    // egui deletes a selection before calling insert_text_at. Hide completely
    // rejected input from this widget without copying another field's paste.
    let rejects =
        |text: &str| !text.is_empty() && !text.bytes().any(|byte| byte.is_ascii_graphic());
    let mut hidden = Vec::new();
    ui.input_mut(|input| {
        for (index, event) in input.events.iter_mut().enumerate() {
            let reject = match event {
                egui::Event::Ime(egui::ImeEvent::Preedit { .. }) if owns_ime => true,
                egui::Event::Text(s) | egui::Event::Paste(s) if focused => rejects(s),
                egui::Event::Ime(egui::ImeEvent::Commit(s)) if owns_ime => rejects(s),
                egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                    target_node,
                    target_tree,
                    action: egui::accesskit::Action::SetValue
                        | egui::accesskit::Action::ReplaceSelectedText,
                    data: Some(egui::accesskit::ActionData::Value(s)),
                }) if *target_node == id.accesskit_id()
                    && *target_tree == egui::accesskit::TreeId::ROOT => rejects(s),
                _ => false,
            };
            if reject {
                let rejected = std::mem::replace(event, egui::Event::Text(String::new()));
                hidden.push((index, rejected));
            }
        }
    });
    let mut buffer = limited_edit::InputBuffer {
        text,
        rule: limited_edit::Rule::Ascii { uppercase },
    };
    let output = egui::TextEdit::singleline(&mut buffer)
        .id(id)
        .desired_width(f32::INFINITY)
        .hint_text(hint)
        .show(ui);
    if !hidden.is_empty() {
        ui.input_mut(|input| {
            for (index, event) in hidden {
                input.events[index] = event;
            }
        });
    }
    output
}

pub(super) fn show_serial_and_restore(
    ui: &mut egui::Ui,
    serial: &mut String,
    restore: &mut String,
    fields: RecoveryFields,
) -> (egui::Response, egui::Response) {
    let (serial_label, restore_label) = match fields {
        RecoveryFields::Key { .. } => ("序號", "還原碼"),
        RecoveryFields::Email => ("序號 *", "還原碼 *"),
    };
    ui.columns_const(|[left, right]| {
        left.label(serial_label);
        let output = match fields {
            RecoveryFields::Key {
                embedded_serial: true,
            } => egui::TextEdit::singleline(&mut serial.as_str())
                .id(DialogEditor::Serial.id())
                .desired_width(f32::INFINITY)
                .show(left),
            _ => show_material_field(left, serial, MaterialField::Serial),
        };
        right.label(restore_label);
        let restore = show_material_field(right, restore, MaterialField::RestoreCode);
        (output.response.response, restore.response.response)
    })
}

impl BnAuthApp {
    fn poll_add_check(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;

        let Some(check) = self.runtime.add_check.take() else {
            return;
        };
        let cancelled_menu = matches!(check.action, AddAction::Menu(_))
            && (self.dialog.is_some()
                || ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        || i.pointer.any_pressed()
                }));
        if cancelled_menu || self.runtime.close_requested {
            return;
        }
        let access = match check.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                self.runtime.add_check = Some(check);
                return;
            }
            Err(TryRecvError::Disconnected) => Err(ErrorCode::ReadFailed.notice().to_string()),
        };
        match access {
            Ok(true) => {}
            Ok(false) => {
                self.runtime.app.repository_state.read_only = true;
                self.cancel_clock_work();
                if self.dialog.take().is_some() {
                    DialogEditor::reset_all(ctx);
                }
                return;
            }
            Err(error) => {
                match &mut self.dialog {
                    Some(Dialog::EmailRecovery(form)) => form.error = error,
                    Some(Dialog::CreateBind(form)) => form.error = error,
                    _ => self.warn(error),
                }
                return;
            }
        }
        match (check.action, &mut self.dialog) {
            (AddAction::Menu(id), None) => {
                egui::Popup::open_id(ctx, id);
                ctx.request_discard("Measure the add menu before painting");
            }
            (AddAction::Recover(serial, destination), Some(Dialog::EmailRecovery(form))) => {
                if let Err(error) = form.start(&self.runtime, serial, destination) {
                    form.error = error;
                }
            }
            (AddAction::Bind(token, destination), Some(Dialog::CreateBind(form))) => {
                if let Err(error) = form.start(&self.runtime, &self.model, token, destination) {
                    if ErrorCode::FileTooLarge.matches_message(&error) {
                        form.error = error;
                    } else {
                        form.request_failure = Some(
                            bnauth_adapters::create_bind::CreateBindFailure::NotSent(error),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn begin_time_sync(&mut self) {
        self.begin_time_sync_for(true);
    }

    fn begin_time_sync_for(&mut self, manual: bool) {
        let runtime = &mut self.runtime;
        if runtime.close_requested
            || !runtime.app.repository_state.allows_writes()
            || (!manual && runtime.clock.is_synced())
        {
            return;
        }
        if manual {
            self.notifications.sync(SYNCING_NOTICE);
        }
        if runtime.sync_rx.is_some() {
            if manual && !runtime.sync_manual {
                runtime.clock_notices.begin_sync();
            }
            runtime.sync_manual |= manual;
            return;
        }
        runtime.clock_notices.begin_sync();
        #[cfg(not(test))]
        {
            let reference = runtime.clock.reference();
            let (tx, rx) = crate::runtime::worker_channel(&runtime.ui_ctx);
            std::thread::spawn(move || {
                tx.send(bnauth_adapters::time_sync::synchronize(reference));
            });
            runtime.sync_rx = Some(rx);
            runtime.sync_manual = manual;
        }
        #[cfg(test)]
        {
            runtime.sync_requests += 1;
        }
    }
    pub(super) fn poll_runtime(&mut self, ctx: &egui::Context) {
        self.poll_runtime_with_clock(ctx, bnauth_core::clock::ClockObservation::now);
    }

    pub(super) fn poll_runtime_with_clock(
        &mut self,
        ctx: &egui::Context,
        mut observation_source: impl FnMut() -> bnauth_core::clock::ClockObservation,
    ) {
        let observation = observation_source();
        // Reuse this reading if an ACK rebases the clock during this poll.
        self.observe_shared_clock(observation);
        let sync_result = self
            .runtime
            .sync_rx
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(reply) => Some(reply),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err(ErrorCode::retry_connection().into()))
                }
            });
        let (raw_close, hidden) = ctx.input(|i| {
            (
                i.viewport().close_requested(),
                i.viewport().visible() == Some(false),
            )
        });
        let raw_close = if raw_close
            && self
                .dialog
                .as_ref()
                .is_some_and(Dialog::requires_writable_settings)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if hidden || ctx.input(|i| i.viewport().minimized == Some(true)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            self.notify("請先關閉目前的操作視窗。");
            false
        } else {
            raw_close
        };
        self.runtime.close_requested |= raw_close;
        self.poll_group_import();
        self.poll_full_restore();
        let runtime = &mut self.runtime;
        let mut sync_after_commit = false;
        let mut retry_after_cleanup = false;
        let mut storage_completed = false;
        let mut load_clock = false;
        let mut preserve_manual_clock = false;
        let mut cancel_clock = false;
        for mut event in runtime.app.poll() {
            storage_completed = true;
            match event {
                Event::Loaded(_) | Event::Committed => {
                    let loaded = matches!(event, Event::Loaded(_));
                    let save = runtime.pending_save.take();
                    let clock_commit = matches!(save, Some(PendingSave::Clock));
                    let (edit, restore_index) = match save {
                        Some(PendingSave::Edit(edit)) => (Some(edit), None),
                        Some(PendingSave::Restore { index, .. }) => (None, Some(index)),
                        _ => (None, None),
                    };
                    let restored = restore_index.is_some();
                    let import = match &edit {
                        Some(ListEdit::Import(kind)) => Some(kind),
                        _ => None,
                    };
                    load_clock |= loaded;
                    #[cfg(test)]
                    if clock_commit && let Some(snapshot) = &runtime.app.current {
                        self.model.apply_snapshot_metadata(snapshot);
                    }
                    if !clock_commit && let Some(snapshot) = &runtime.app.current {
                        if let Some(ListEdit::Delete(ids)) = &edit {
                            for &id in ids {
                                self.otp_cache.remove(id);
                            }
                        } else if edit.is_none() {
                            self.otp_cache.clear();
                        }

                        let index = match &mut event {
                            Event::Loaded(index) => index.take(),
                            _ => restore_index,
                        };
                        if let Some(index) = index {
                            self.model.apply_indexed_snapshot(snapshot, *index);
                        } else {
                            self.model.apply_snapshot(snapshot);
                        }
                        match &edit {
                            Some(ListEdit::Move | ListEdit::Delete(_)) => self.selected.clear(),
                            Some(ListEdit::Groups) => self.tab_reveal = Some(self.group),
                            Some(ListEdit::Import(PendingImport::Group)) => {
                                self.group = self.model.groups.last().unwrap().id;
                                self.tab_reveal = Some(self.group);
                                self.query.clear();
                                self.selected.clear();
                            }
                            _ => {}
                        }
                    }
                    if !clock_commit
                        && (restored
                            || runtime.app.current.is_none()
                            || self.model.group_index(self.group).is_none())
                    {
                        self.group = self.model.default_group();
                        self.tab_reveal = Some(self.group);
                        self.selected.clear();
                    } else if !clock_commit && !self.selected.is_empty() {
                        let query = self.query.trim().to_lowercase();
                        self.selected.retain(|id| {
                            self.model.entry(*id).is_some_and(|entry| {
                                if query.is_empty() {
                                    entry.memberships.contains_key(&self.group)
                                } else {
                                    entry.matches(&query)
                                }
                            })
                        });
                    }
                    if !loaded {
                        if restored {
                            self.query.clear();
                            load_clock = true;
                            preserve_manual_clock = true;
                        }
                        let notice = match import {
                            Some(PendingImport::FromEmail) => Some("已保存恢復的驗證器"),
                            Some(PendingImport::Created) => Some("已保存建立並綁定的驗證器"),
                            _ if restored => Some("已還原完整資料庫"),
                            _ if !clock_commit
                                && !runtime.clock_save_manual
                                && runtime.app.warning.is_none() =>
                            {
                                Some("已保存")
                            }
                            _ => None,
                        };
                        if let Some(warning) = &runtime.app.warning
                            && (!clock_commit || runtime.clock_save_manual)
                        {
                            self.notifications.warning(warning.clone());
                        }
                        if let Some(message) = notice {
                            self.notifications.status(message);
                        }
                        if runtime.app.repository_state.read_only {
                            // This write reached 32 MiB. Cancel outstanding clock work only
                            // after acknowledgement, preserving retry state on failure.
                            load_clock = true;
                            preserve_manual_clock = false;
                        } else {
                            sync_after_commit |= import.is_some();
                        }
                        if let Some(saved) = runtime.clock_save_inflight.take()
                            && runtime
                                .app
                                .current
                                .as_ref()
                                .and_then(|snapshot| snapshot.service_time_sync.battlenet.as_ref())
                                == Some(&saved)
                        {
                            if runtime.pending_clock_record.as_ref() == Some(&saved) {
                                runtime.pending_clock_record = None;
                                runtime.pending_clock_manual = false;
                            }
                            if std::mem::take(&mut runtime.clock_save_manual) {
                                self.notifications.sync("校時成功");
                            }
                        }
                    }
                }
                Event::Cleaned => retry_after_cleanup = true,
                Event::Failed => cancel_clock |= runtime.app.phase == Phase::Error,
            }
        }

        if load_clock {
            self.rebase_shared_clock(observation, preserve_manual_clock);
        } else if cancel_clock {
            self.cancel_clock_work();
        }
        let runtime = &mut self.runtime;
        let sync_feedback = runtime.sync_manual;
        let mut rejected_for_discontinuity = false;
        // Loading another vault may have cancelled the round after we read its reply.
        if let Some(result) = sync_result.filter(|_| runtime.sync_rx.is_some()) {
            if sync_feedback {
                self.notifications.clear_sync();
            }
            runtime.sync_rx = None;
            runtime.sync_manual = false;
            match result {
                Ok(sample) => {
                    let record = sample.record.clone();
                    match runtime.clock.apply(sample) {
                        Ok(()) => {
                            let awaiting_manual_save = runtime.pending_clock_manual
                                && runtime.pending_clock_record != runtime.clock_save_inflight;
                            runtime.pending_clock_record = Some(record);
                            runtime.pending_clock_manual = sync_feedback || awaiting_manual_save;
                        }
                        Err(_) => {
                            // apply already records the error and observes clock continuity.
                            rejected_for_discontinuity = true;
                        }
                    }
                }
                Err(failure) => {
                    rejected_for_discontinuity = failure.is_clock_discontinuity();
                    let error = failure.into_message();
                    if sync_feedback && !rejected_for_discontinuity {
                        self.notifications.sync(error.clone());
                    }
                    runtime.clock.note_failure(error);
                }
            }
            // apply() and note_failure() read the clock while handling the reply.
            runtime.frame_time = runtime.clock.observe(observation_source());
        }
        // Include a clock reply received while the retry was cleaning its files.
        if retry_after_cleanup && let Err(error) = runtime.retry_pending_save() {
            runtime.app.error = Some(error);
        }
        if runtime.clock_notices.should_report_discontinuity(
            runtime.clock.take_clock_jump(),
            rejected_for_discontinuity && sync_feedback,
        ) {
            self.notifications
                .warning(ErrorCode::time_deviation().to_string());
        }
        // Export with the acknowledged records and the clock checked in this poll.
        self.poll_file_export(ctx);
        match &mut self.dialog {
            Some(Dialog::EmailRecovery(form)) => form.poll(&self.runtime, &self.model),
            Some(Dialog::CreateBind(form)) => form.poll(&self.runtime, ctx),
            _ => {}
        }
        // Include any calibration received during the write-access check in the size estimate.
        self.poll_add_check(ctx);
        if sync_after_commit {
            self.begin_time_sync_for(false);
        }

        self.save_shared_clock_if_ready();

        let runtime = &self.runtime;
        if runtime.close_requested {
            if runtime.close_blocked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if (raw_close || storage_completed) && hidden && !runtime.app.save_in_progress() {
                    // A completed operation can still need cleanup or a decision
                    // about a pending candidate after a taskbar close.
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            } else if !raw_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
    pub(super) fn startup_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let runtime = &self.runtime;
        if runtime.app.phase != Phase::Ready
            && runtime.app.phase != Phase::Loading
            && runtime.app.shows_save_status()
        {
            self.saving_ui(ui);
            return true;
        }
        let mut restore = false;
        let mut reload = false;
        let runtime = &mut self.runtime;
        if runtime.app.phase == Phase::Ready {
            return false;
        }
        file_status_panel(ui, |ui| {
            match runtime.app.phase {
                Phase::Loading => {
                    ui.spinner();
                    ui.label("正在讀取資料");
                }
                Phase::Missing => {
                    let state = runtime.app.repository_state;
                    let writable = state.allows_writes();
                    if !writable {
                        reload = read_only_banner(ui, !state.cleanup_required);
                    }
                    ui.heading("建立驗證器資料");
                    ui.add_space(12.0);
                    let (create, restore_from_file) = ui
                        .add_enabled_ui(writable, |ui| {
                            ActionButtons::Setup.show_row(ui, true, |_| {})
                        })
                        .inner;
                    if create {
                        match runtime.app.commit(VaultSnapshot::new_empty) {
                            Ok(()) => runtime.pending_save = Some(PendingSave::Create),
                            Err(error) => runtime.app.error = Some(error),
                        }
                    }
                    restore = restore_from_file;
                    if let Some(error) = &runtime.app.error {
                        let (description, detail) =
                            error_parts(Some(error), ErrorCode::WriteFailed);
                        ui.colored_label(RED, description);
                        show_error_detail(ui, detail);
                    }
                }
                Phase::Error => {
                    let (description, detail) = runtime
                        .app
                        .error
                        .as_deref()
                        .and_then(OperationError::display_parts)
                        .unwrap_or((ErrorCode::ReadFailed.description(), None));
                    reload = show_file_error(
                        ui,
                        description,
                        detail,
                        None,
                        None,
                        ActionButtons::Single("重新讀取"),
                        true,
                    )
                    .0;
                }
                Phase::Ready => {}
            }
            if runtime.app.phase != Phase::Error {
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(file_export::display_file_path(&runtime.path))
                        .size(11.0)
                        .color(MUTED),
                );
            }
        });
        if restore {
            self.open_full_restore(ui.ctx());
        }
        if reload && let Err(error) = self.reload_with_clock_cancel() {
            self.runtime.app.error = Some(error);
        }
        true
    }
    pub(super) fn saving_ui(&mut self, ui: &mut egui::Ui) {
        let mut discard = false;
        let mut retry = false;
        let runtime = &mut self.runtime;
        file_status_panel(ui, |ui| {
            let state = runtime.app.repository_state;
            if runtime.app.save_in_progress() {
                ui.spinner();
                ui.label("正在保存");
                return;
            }
            let fallback = if state.read_only && !state.blocked {
                ErrorCode::PermissionDenied
            } else {
                ErrorCode::WriteFailed
            };
            let error = runtime.app.error.as_deref();
            let (description, detail) = error_parts(error, fallback);
            let detail = detail.filter(|_| {
                !state.blocked
                    || !error.is_some_and(|error| ErrorCode::WriteFailed.matches_message(error))
            });
            let created = matches!(
                runtime.pending_save,
                Some(PendingSave::Edit(ListEdit::Import(PendingImport::Created)))
            );
            let manual_backup = created
                .then(|| runtime.app.pending_snapshot())
                .flatten()
                .and_then(|snapshot| snapshot.authenticators.last());
            (retry, discard) = show_file_error(
                ui,
                description,
                detail,
                created.then_some(create_bind::DISCARD_NOTICE),
                manual_backup,
                ActionButtons::Retry,
                !state.blocked,
            );
        });
        if retry && let Err(error) = runtime.retry_pending_save() {
            runtime.app.error = Some(error);
        }
        if discard {
            self.discard_unsaved_changes();
        }
    }

    pub(super) fn recovery_footer(
        &self,
        ui: &mut egui::Ui,
        label: &str,
        group: &mut Uuid,
        buttons: ActionButtons,
    ) -> (bool, bool) {
        let selected = self.model.group_name(*group);
        let action_enabled = !self.runtime.close_requested && self.runtime.vault_for_add().is_ok();
        buttons.show_row(ui, action_enabled && selected.is_some(), |ui| {
            ui.label(label);
            let name = selected.unwrap_or_default();
            let width = ui.available_width().clamp(36.0, 144.0);
            ui.allocate_ui(egui::vec2(width, ui.available_height()), |ui| {
                let id = "recovery_destination";
                let open =
                    egui::ComboBox::is_open(ui.ctx(), ui.make_persistent_id(egui::IdSalt::new(id)));
                egui::ComboBox::from_id_salt(id)
                    .selected_text(clipped_button_label(
                        ui,
                        name,
                        width - ui.spacing().icon_width,
                    ))
                    .width(width)
                    .wrap_mode(egui::TextWrapMode::Truncate)
                    .show_ui(ui, |ui| {
                        ui.set_width((ui.ctx().content_rect().width() - 40.0).clamp(36.0, 220.0));
                        if let Some(target) =
                            group_picker(ui, &self.model, None, Some(*group), !open)
                        {
                            *group = target;
                            ui.close();
                        }
                    })
                    .response
                    .on_hover_text(name);
            });
        })
    }

    pub(super) fn confirm_add(
        &mut self,
        fields: &mut EntryFields,
        group: Uuid,
        preview: &bnauth_core::ImportPreview,
        source: PendingImport,
    ) -> Result<(), String> {
        let vault = self.runtime.vault_for_add()?;
        let target = fields.add_target(&self.model, group)?;
        let candidate = preview.confirm(vault, target)?;
        self.runtime
            .queue_edit(ListEdit::Import(source), || candidate)
    }

    pub(super) fn show_preview_code(
        &self,
        ui: &mut egui::Ui,
        cache: &mut crate::otp_cache::PreviewCode,
        secret: &bnauth_core::Secret,
    ) {
        let now_ms = self.runtime.frame_time;
        let code = cache.at(secret, now_ms);
        if code.digits.len() != 8 {
            ui.colored_label(RED, ErrorCode::TimeError.notice().to_string());
            return;
        }
        ui.add(
            egui::Label::new(
                egui::RichText::new(code.formatted.as_str())
                    .monospace()
                    .size(27.0)
                    .color(INK),
            )
            .selectable(true),
        );
        ui.add(
            egui::ProgressBar::new(now_ms.rem_euclid(30_000) as f32 / 30_000.0)
                .desired_height(4.0)
                .fill(ACCENT),
        );
    }

    pub(super) fn import_dialog(&mut self, ui: &mut egui::Ui, form: &mut ImportForm) -> bool {
        ui.label("接受 40 位密鑰或 74 位 WinAuth 未加密 secretdata，74位資料會自動帶入序號。");
        let (name_field, note_field, alias_field) = form.fields.show(ui, None);
        ui.label("密鑰 *");
        let secret_field =
            show_material_field(ui, &mut form.secret, MaterialField::Secret).response;
        let secret_changed = secret_field.changed();
        if secret_changed {
            form.invalid_secret = false;
            form.packed_key = (form.secret.len() == bnauth_core::PACKED_KEY_LEN)
                .then(|| bnauth_core::ManualMaterial::from_key(&form.secret));
            let embedded = form
                .packed_key
                .as_ref()
                .and_then(|key| key.as_ref().ok())
                .and_then(|key| key.embedded_serial_display());
            if embedded.is_some() || form.serial_is_embedded {
                DialogEditor::Serial.reset(ui.ctx());
                form.serial_is_embedded = embedded.is_some();
                form.invalid_serial = false;
                form.serial = embedded.unwrap_or_default();
            }
        }
        let (serial_field, restore_field) = show_serial_and_restore(
            ui,
            &mut form.serial,
            &mut form.restore,
            RecoveryFields::Key {
                embedded_serial: form.serial_is_embedded,
            },
        );
        if !form.serial_is_embedded && serial_field.changed() {
            form.invalid_serial = false;
        }
        if restore_field.changed() {
            form.invalid_restore = false;
        }
        let recovery_fields_changed =
            (!form.serial_is_embedded && serial_field.changed()) || restore_field.changed();
        if secret_changed || recovery_fields_changed {
            drop(form.take_preview());
        }
        if name_field.changed()
            || note_field.changed()
            || alias_field.changed()
            || secret_changed
            || recovery_fields_changed
        {
            form.error.clear();
        }

        if let Some(preview) = &form.preview {
            ui.add_space(8.0);
            self.show_preview_code(ui, &mut form.preview_code, &preview.secret);
        }

        let has_preview = form.preview.is_some();
        let buttons = if has_preview {
            ActionButtons::Confirm
        } else {
            ActionButtons::Single("預覽匯入")
        };
        let previous_group = form.group;
        let (clicked, cancel) = self.recovery_footer(ui, "匯入至", &mut form.group, buttons);
        if std::mem::take(&mut form.reveal_preview) {
            ui.scroll_to_cursor(Some(egui::Align::Max));
        }
        if form.group != previous_group {
            form.error.clear();
        }
        if cancel {
            return false;
        }
        if clicked {
            let result = if let Some(preview) = &form.preview {
                self.confirm_add(
                    &mut form.fields,
                    form.group,
                    preview,
                    PendingImport::FromKey,
                )
            } else {
                self.runtime
                    .vault_for_add()
                    .map_err(str::to_owned)
                    .and_then(|vault| form.prepare_preview(vault, &self.model))
            };
            match result {
                Err(_) if form.fields.invalid() => form.error.clear(),
                Ok(()) if has_preview => return false,
                Ok(()) => {
                    form.reveal_preview = true;
                    ui.ctx().request_repaint();
                }
                Err(error) => form.error = error,
            }
        }

        let invalid = show_invalid_fields(
            ui,
            [
                (form.fields.invalid_name, &name_field),
                (form.fields.invalid_alias, &alias_field),
                (form.invalid_secret, &secret_field),
                (form.invalid_serial, &serial_field),
                (form.invalid_restore, &restore_field),
            ],
            clicked,
        );
        if !invalid && !form.error.is_empty() {
            let error = ui.colored_label(RED, &form.error);
            if clicked {
                error.scroll_to_me(None);
            }
        }
        true
    }
}
