use super::*;
use crate::otp_cache::PreviewCode;
use bnauth_adapters::create_bind::{
    CreateBindFailure, CreatedAuthenticator, SessionToken, parse_login_url,
};
use bnauth_core::{ErrorCode, ImportPreview, RecoveryDestination, RecoveryTarget};
use std::sync::mpsc::{Receiver, TryRecvError};
use zeroize::Zeroizing;

pub(super) const TITLE: &str = "建立並綁定";
pub(super) const LOGIN_URL: &str = "https://account.battle.net/login/en/?ref=localhost";
pub(super) const SUCCESS_NOTICE: &str =
    "戰網帳號已成功綁定驗證器。按下確認將驗證器資料存入 BNAuth。";
pub(super) const DISCARD_NOTICE: &str = "放棄操作會丟失驗證器資料，但戰網帳號的驗證器不會解綁。";
pub(super) const SESSION_TOKEN_NOTICE: &str = "請重新取得 Session Token 然後再試一次。";
pub(super) const BINDING_UNCONFIRMED_NOTICE: &str = "無法確認是否綁定成功。";
const REQUEST_LIMIT: Duration = Duration::from_secs(30);
pub(super) type Reply = Result<CreatedAuthenticator, CreateBindFailure>;
#[cfg(test)]
type Dispatch = Box<dyn Fn(&SessionToken, Instant) -> Result<Receiver<Reply>, &'static str>>;

#[derive(Default)]
pub(crate) struct Creation {
    #[cfg(test)]
    pub(super) dispatch: Option<Dispatch>,
    work: Option<Work>,
}

enum Work {
    Waiting {
        reply: Receiver<Reply>,
        destination: RecoveryDestination,
    },
    Received(Box<Received>),
}

struct Received {
    authenticator: CreatedAuthenticator,
    preview: Result<ImportPreview, String>,
    code: PreviewCode,
}

#[derive(Default)]
pub(super) struct Form {
    url: Zeroizing<String>,
    invalid_url: bool,
    name: String,
    description: String,
    invalid_name: bool,
    group: u64,
    error: String,
    request_failure: Option<CreateBindFailure>,
    abandon_confirmation: bool,
}

impl Creation {
    pub(crate) fn in_progress(&self) -> bool {
        self.work.is_some()
    }

    pub(super) fn waiting(&self) -> bool {
        matches!(self.work, Some(Work::Waiting { .. }))
    }

    pub(super) fn clear(&mut self) {
        self.work = None;
    }
}

impl BnAuthApp {
    pub(super) fn open_create_bind(&mut self, ctx: &egui::Context) {
        self.open_dialog(
            ctx,
            Dialog::CreateBind(Box::new(Form {
                group: self.group,
                ..Form::default()
            })),
        );
    }

    // The POST binds the account before it returns the credentials. Keep its
    // receiver alive until it finishes, including when the main window closes.
    pub(super) fn request_close_create_bind(&mut self, form: &mut Form) -> bool {
        match self.runtime.create_bind.work {
            Some(Work::Waiting { .. }) => false,
            Some(Work::Received(_)) => {
                form.abandon_confirmation = true;
                false
            }
            None => true,
        }
    }

    pub(super) fn create_bind_dialog(&mut self, ui: &mut egui::Ui, form: &mut Form) -> bool {
        if form.abandon_confirmation {
            ui.label("驗證器已綁定至 Battle.net，但尚未保存密鑰。放棄只會清除本機結果，帳號仍維持綁定。請先保存或複製驗證器資料。");
            self.copy_created_authenticator(ui);
            let (abandon, back) = app_runtime::ActionButtons::Abandon.show_row(ui, true, |_| {});
            if back {
                form.abandon_confirmation = false;
            }
            if abandon {
                self.runtime.create_bind.clear();
                return false;
            }
            return true;
        }
        let received = matches!(self.runtime.create_bind.work, Some(Work::Received(_)));
        let waiting = self.runtime.create_bind.waiting();
        let needs_restart = matches!(
            form.request_failure,
            Some(CreateBindFailure::Uncertain(_) | CreateBindFailure::AccountSetupRequired(_))
        );
        let editable = !waiting && !self.runtime.close_requested;
        let metadata_editable = editable && !received && !needs_restart;
        let has_destination =
            app_runtime::select_available_recovery_group(&self.model, &mut form.group);
        if !received && !needs_restart {
            ui.colored_label(RED, "建立前請先在 Battle.net 綁定手機號碼並完成簡訊驗證。");
            ui.add_space(10.0);
        }
        let (name, note) = ui
            .add_enabled_ui(metadata_editable, |ui| {
                limited_edit::name_and_note(
                    ui,
                    (&mut form.name, DialogEditor::CreateBindName.id()),
                    (
                        &mut form.description,
                        DialogEditor::CreateBindDescription.id(),
                    ),
                    None,
                )
            })
            .inner;
        let metadata_changed = name.changed() || note.changed();
        if name.changed() {
            form.invalid_name = false;
        }
        if metadata_changed {
            form.error.clear();
            if matches!(form.request_failure, Some(CreateBindFailure::NotSent(_))) {
                form.request_failure = None;
            }
        }
        if received {
            return self.created_authenticator_dialog(ui, form, &name);
        }
        if needs_restart {
            if let Some(failure) = &form.request_failure {
                show_request_failure(ui, failure);
            }
            let (restart, _) =
                app_runtime::ActionButtons::Single("重新開始").show_row(ui, editable, |_| {});
            if restart {
                form.request_failure = None;
                form.error.clear();
            }
            return true;
        }

        ui.add_space(10.0);
        ui.label(
            egui::RichText::new("取得 Session Token")
                .size(16.0)
                .strong(),
        );
        show_login_url(ui);
        let field = ui
            .add_enabled_ui(editable, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut *form.url)
                        .id(DialogEditor::CreateBindUrl.id())
                        .desired_width(f32::INFINITY),
                )
            })
            .inner;
        if field.changed() {
            form.invalid_url = false;
            form.error.clear();
            form.request_failure = None;
        }
        ui.add_space(8.0);
        if waiting {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("正在建立並綁定");
            });
        } else {
            let (submit, _) = app_runtime::ActionButtons::Single(TITLE).show_row(
                ui,
                editable && has_destination && self.runtime.app.repository_state.allows_writes(),
                |ui| {
                    if !has_destination {
                        ui.label(app_runtime::NO_AVAILABLE_RECOVERY_GROUP);
                    }
                },
            );
            if submit {
                form.request_failure = None;
                form.invalid_name = form.name.trim().is_empty();
                match parse_login_url(&form.url) {
                    Ok(token) => {
                        form.invalid_url = false;
                        form.error.clear();
                        if !form.invalid_name {
                            form.request_failure = self
                                .start_create_bind(form, token)
                                .err()
                                .map(CreateBindFailure::NotSent);
                        }
                    }
                    Err(error) => {
                        form.invalid_url = true;
                        form.error = error;
                    }
                }
            }
            show_invalid_fields(
                ui,
                [(form.invalid_name, &name), (form.invalid_url, &field)],
                submit,
            );
        }
        if !form.error.is_empty() {
            ui.colored_label(RED, &form.error);
        }
        if let Some(failure) = &form.request_failure {
            show_request_failure(ui, failure);
        }
        true
    }

    fn start_create_bind(&mut self, form: &Form, token: SessionToken) -> Result<(), String> {
        let runtime = &mut self.runtime;
        if runtime.close_requested || runtime.create_bind.in_progress() {
            return Err("請先完成目前的建立並綁定工作。".into());
        }
        if !runtime.app.repository_state.allows_writes() {
            return Err(bnauth_core::READ_ONLY_UPDATE_NOTICE.into());
        }
        if runtime.app.phase != bnauth_app::Phase::Ready
            || runtime.app.saving
            || runtime.app.cleaning
            || runtime.app.has_pending()
            || runtime.app.warning.is_some()
        {
            return Err("請先確認資料檔可保存。".into());
        }
        let vault = runtime.app.current.as_ref().ok_or("資料檔尚未開啟。")?;
        let group = self
            .model
            .import_group(form.group)
            .ok_or("分組已不存在。")?;
        // Check the supplied labels and capacity before binding the account.
        let destination = RecoveryTarget {
            group,
            name: &form.name,
            description: &form.description,
        }
        .prepare(vault)?;
        let deadline = Instant::now() + REQUEST_LIMIT;
        #[cfg(not(test))]
        let reply = start_battle_net_creation(&runtime.ui_ctx, token, deadline)?;
        #[cfg(test)]
        let reply = runtime
            .create_bind
            .dispatch
            .as_ref()
            .ok_or("測試未設定人工建立回覆。")?(&token, deadline)?;
        runtime.create_bind.work = Some(Work::Waiting { reply, destination });
        Ok(())
    }

    pub(super) fn poll_create_bind(&mut self, ctx: &egui::Context) -> bool {
        let Some(Work::Waiting {
            reply: receiver, ..
        }) = &self.runtime.create_bind.work
        else {
            return false;
        };
        let reply = match receiver.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(CreateBindFailure::Uncertain(
                ErrorCode::ConnectionFailed.notice().to_string(),
            )),
        };
        let Some(Work::Waiting { destination, .. }) = self.runtime.create_bind.work.take() else {
            unreachable!("polled a waiting creation");
        };
        self.runtime.create_bind.work = match reply {
            Ok(authenticator) => {
                let preview = self
                    .runtime
                    .app
                    .current
                    .as_deref()
                    .ok_or_else(|| "資料檔尚未開啟。".to_owned())
                    .and_then(|vault| {
                        destination.preview(
                            vault,
                            authenticator.material.clone(),
                            authenticator.secret.clone(),
                        )
                    });
                Some(Work::Received(Box::new(Received {
                    authenticator,
                    preview,
                    code: PreviewCode::default(),
                })))
            }
            Err(error) => {
                if let Some(Dialog::CreateBind(form)) = &mut self.dialog {
                    if matches!(
                        error,
                        CreateBindFailure::Uncertain(_)
                            | CreateBindFailure::AccountSetupRequired(_)
                    ) {
                        form.url = Zeroizing::new(String::new());
                        DialogEditor::CreateBindUrl.reset(ctx);
                    }
                    form.error.clear();
                    form.request_failure = Some(error);
                } else {
                    let mut message = error.message().to_owned();
                    if let Some(notice) = failure_notice(&error) {
                        message.push('\n');
                        message.push_str(notice);
                    }
                    self.warn(message);
                }
                None
            }
        };
        if let Some(Dialog::CreateBind(form)) = &mut self.dialog
            && self.runtime.create_bind.in_progress()
        {
            form.url = Zeroizing::new(String::new());
            form.request_failure = None;
            DialogEditor::CreateBindUrl.reset(ctx);
        }
        true
    }

    fn copy_created_authenticator(&self, ui: &mut egui::Ui) {
        if ui.button("複製驗證器資料").clicked()
            && let Some(Work::Received(received)) = &self.runtime.create_bind.work
        {
            let created = &received.authenticator;
            let text = Zeroizing::new(format!(
                "密鑰：{}\n序號：{}\n還原碼：{}",
                created.secret.hex(),
                bnauth_core::display_serial(created.material.serial()),
                created.material.restore_code(),
            ));
            ui.ctx().copy_text(text.to_string());
        }
    }

    fn created_authenticator_dialog(
        &mut self,
        ui: &mut egui::Ui,
        form: &mut Form,
        name: &egui::Response,
    ) -> bool {
        let Some(Work::Received(received)) = &mut self.runtime.create_bind.work else {
            return true;
        };
        ui.horizontal(|ui| {
            ui.label("序號");
            ui.label(bnauth_core::display_serial(
                received.authenticator.material.serial(),
            ));
        });
        ui.horizontal(|ui| {
            ui.label("還原碼");
            ui.label(received.authenticator.material.restore_code());
        });
        let now_ms = self.runtime.frame_time;
        Self::show_preview_code(
            ui,
            received.code.at(&received.authenticator.secret, now_ms),
            now_ms,
        );
        ui.label(SUCCESS_NOTICE);
        if let Ok(preview) = &received.preview {
            app_runtime::show_duplicate_hint(ui, &preview.matches);
        }
        let previous_group = form.group;
        let app = &self.runtime.app;
        let available = app.phase == bnauth_app::Phase::Ready
            && !app.saving
            && !app.cleaning
            && !app.has_pending()
            && app.warning.is_none()
            && app.repository_state.allows_writes()
            && !self.runtime.close_requested;
        let (save, _) = app_runtime::recovery_footer(
            ui,
            &self.model,
            "保存至",
            &mut form.group,
            app_runtime::ActionButtons::Single("確認"),
            available,
        );
        if previous_group != form.group {
            form.error.clear();
        }
        if save {
            form.invalid_name = form.name.trim().is_empty();
        }
        let invalid = show_invalid_fields(ui, [(form.invalid_name, name)], save);
        if save && !invalid {
            form.error = self
                .save_created_authenticator(form)
                .err()
                .unwrap_or_default();
            if !self.runtime.create_bind.in_progress() {
                return false;
            }
        }
        if !form.error.is_empty() {
            let error = ui.colored_label(RED, &form.error);
            if save && !invalid {
                error.scroll_to_me(None);
            }
        }
        true
    }

    fn save_created_authenticator(&mut self, form: &Form) -> Result<(), String> {
        let Some(Work::Received(received)) = &self.runtime.create_bind.work else {
            return Ok(());
        };
        let vault = self
            .runtime
            .app
            .current
            .as_ref()
            .ok_or("資料檔尚未開啟。")?;
        let group = self
            .model
            .import_group(form.group)
            .ok_or("分組已不存在。")?;
        let preview = received.preview.as_ref().map_err(Clone::clone)?;
        let candidate = preview.confirm(
            vault,
            RecoveryTarget {
                group,
                name: &form.name,
                description: &form.description,
            },
        )?;
        let result = self
            .runtime
            .commit_with_pending_clock(candidate, Some(crate::runtime::PendingImport::Created));
        if self.runtime.app.has_pending() {
            self.runtime.app.error = result.err();
            // The common pending snapshot now owns the credentials. Retry only
            // writes that snapshot; discard drops it without rebinding the account.
            self.runtime.create_bind.clear();
            Ok(())
        } else {
            result
        }
    }
}

fn failure_notice(failure: &CreateBindFailure) -> Option<&'static str> {
    match failure {
        CreateBindFailure::Uncertain(message)
            if ErrorCode::ConnectionFailed.matches_message(message) =>
        {
            Some(BINDING_UNCONFIRMED_NOTICE)
        }
        CreateBindFailure::NotSent(_) | CreateBindFailure::Uncertain(_) => {
            Some(SESSION_TOKEN_NOTICE)
        }
        CreateBindFailure::AccountSetupRequired(_) => None,
    }
}

fn show_request_failure(ui: &mut egui::Ui, failure: &CreateBindFailure) {
    ui.colored_label(RED, failure.message());
    if let Some(notice) = failure_notice(failure) {
        ui.colored_label(RED, notice);
    }
}

pub(super) fn show_manual_backup(ui: &mut egui::Ui, authenticator: &bnauth_core::Authenticator) {
    let serial = bnauth_core::display_serial(authenticator.serial.as_deref().unwrap_or_default());
    let restore = authenticator.restore_code.as_deref().unwrap_or_default();
    let secret = Zeroizing::new(authenticator.secret.hex());
    ui.add_space(10.0);
    let (copy, _) = app_runtime::ActionButtons::Single("複製").show_row(ui, true, |ui| {
        ui.strong("手動保存驗證器資料");
    });
    for (label, value) in [
        ("序列號", serial.as_str()),
        ("還原碼", restore),
        ("密鑰", secret.as_str()),
    ] {
        let line = Zeroizing::new(format!("{label}：{value}"));
        ui.add(
            egui::Label::new(egui::RichText::new(line.as_str()).monospace())
                .selectable(true)
                .wrap(),
        );
    }
    if copy {
        let data = Zeroizing::new(format!(
            "序列號：{serial}\n還原碼：{restore}\n密鑰：{secret}",
            secret = secret.as_str(),
        ));
        ui.ctx().copy_text(data.to_string());
    }
    ui.add_space(8.0);
}

fn show_login_url(ui: &mut egui::Ui) {
    let button_style: egui::widget_style::ButtonStyle =
        ui.widget_style(ui.next_auto_id(), &Default::default());
    let style = button_style.atom_layout;
    let button_size = ui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap("複製".into(), style.text_style.font_id, INK)
            .size()
    }) + style.frame.total_margin().sum();
    let button_size = button_size
        .max(style.min_size)
        .max(ui.spacing().interact_size);
    let gap = ui.spacing().item_spacing.x;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let text_width = (ui.available_width() - button_size.x - gap).max(1.0);
        let text = ui.allocate_ui_with_layout(
            Vec2::new(text_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_max_width(text_width);
                ui.label("複製網址到瀏覽器打開：");
                let url = ui.hyperlink(LOGIN_URL).rect;
                ui.label("登入後，將404頁面的網址複製貼上：");
                url
            },
        );
        let button_rect = Rect::from_center_size(
            Pos2::new(
                text.response.rect.right() + gap + button_size.x * 0.5,
                text.inner.center().y,
            ),
            button_size,
        );
        if ui.place(button_rect, egui::Button::new("複製")).clicked() {
            ui.ctx().copy_text(LOGIN_URL.to_owned());
        }
        ui.advance_cursor_after_rect(text.response.rect.union(button_rect));
    });
}

#[cfg(not(test))]
fn start_battle_net_creation(
    ctx: &egui::Context,
    token: SessionToken,
    deadline: Instant,
) -> Result<Receiver<Reply>, String> {
    let (sender, receiver) = crate::runtime::worker_channel(ctx);
    std::thread::Builder::new()
        .name("bnauth-create-bind".into())
        .spawn(move || {
            sender.send(bnauth_adapters::create_bind::create_and_bind(
                &token, deadline,
            ));
        })
        .map_err(|_| ErrorCode::retry_connection().to_string())?;
    Ok(receiver)
}
