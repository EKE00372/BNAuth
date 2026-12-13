use super::*;
use crate::otp_cache::PreviewCode;
use bnauth_adapters::create_bind::{
    CreateBindFailure, CreatedAuthenticator, SessionToken, parse_login_url,
};
use bnauth_core::{ErrorCode, ImportPreview, RecoveryDestination};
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
pub(crate) type Dispatch =
    Box<dyn Fn(&SessionToken, Instant) -> Result<Receiver<Reply>, &'static str>>;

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
    abandon_confirmation: bool,
}

#[derive(Default)]
pub(super) struct Form {
    url: Zeroizing<String>,
    invalid_url: bool,
    fields: EntryFields,
    group: Uuid,
    work: Option<Work>,
    pub(super) error: String,
    pub(super) request_failure: Option<CreateBindFailure>,
}

impl Form {
    pub(super) fn in_progress(&self) -> bool {
        self.work.is_some()
    }

    pub(super) fn waiting(&self) -> bool {
        matches!(self.work, Some(Work::Waiting { .. }))
    }

    // Keep the receiver until the binding result arrives, then require an explicit discard.
    pub(super) fn request_close(&mut self) -> bool {
        if let Some(Work::Received(received)) = &mut self.work {
            received.abandon_confirmation = true;
        }
        !self.in_progress()
    }

    pub(super) fn start(
        &mut self,
        runtime: &crate::runtime::RuntimeState,
        model: &VaultModel,
        token: SessionToken,
        destination: RecoveryDestination,
    ) -> Result<(), String> {
        if runtime.close_requested || self.in_progress() {
            return Err("請先完成目前的建立並綁定工作。".into());
        }
        let vault = runtime.vault_for_add()?;
        destination.check_vault(vault)?;
        let projected = runtime
            .pending_clock_record
            .as_ref()
            .map(|clock| vault.with_battlenet_clock(Some(clock.clone())));
        bnauth_adapters::native::check_binding_size(
            projected.as_ref().unwrap_or(vault),
            &self.fields.name,
            &self.fields.description,
            &self.fields.alias,
            model.max_append_order(),
        )?;
        let deadline = Instant::now() + REQUEST_LIMIT;
        #[cfg(not(test))]
        let reply = start_battle_net_creation(&runtime.ui_ctx, token, deadline)?;
        #[cfg(test)]
        let reply = runtime
            .bind_dispatch
            .as_ref()
            .ok_or("測試未設定人工建立回覆。")?(&token, deadline)?;
        self.work = Some(Work::Waiting { reply, destination });
        Ok(())
    }

    pub(super) fn poll(&mut self, runtime: &crate::runtime::RuntimeState, ctx: &egui::Context) {
        let Some(Work::Waiting { reply, .. }) = &self.work else {
            return;
        };
        let reply = match reply.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(CreateBindFailure::Uncertain(
                ErrorCode::ConnectionFailed.notice().to_string(),
            )),
        };
        let Some(Work::Waiting { destination, .. }) = self.work.take() else {
            unreachable!("polled a waiting creation");
        };
        if !matches!(reply, Err(CreateBindFailure::NotSent(_))) {
            self.url = Zeroizing::new(String::new());
            DialogEditor::CreateBindUrl.reset(ctx);
        }
        match reply {
            Ok(authenticator) => {
                let preview = runtime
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
                self.work = Some(Work::Received(Box::new(Received {
                    authenticator,
                    preview,
                    code: PreviewCode::default(),
                    abandon_confirmation: false,
                })));
                self.request_failure = None;
            }
            Err(error) => {
                self.error.clear();
                self.request_failure = Some(error);
            }
        }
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

    pub(super) fn create_bind_dialog(&mut self, ui: &mut egui::Ui, form: &mut Form) -> bool {
        if let Some(Work::Received(received)) = &mut form.work
            && received.abandon_confirmation
        {
            ui.label("驗證器已綁定至 Battle.net，但尚未保存密鑰。放棄只會清除本機結果，帳號仍維持綁定。請先保存或複製驗證器資料。");
            if ui.button("複製驗證器資料").clicked() {
                let created = &received.authenticator;
                let text = Zeroizing::new(format!(
                    "密鑰：{}\n序號：{}\n還原碼：{}",
                    created.secret.hex(),
                    bnauth_core::display_serial(created.material.serial()),
                    created.material.restore_code(),
                ));
                ui.ctx().copy_text(text.to_string());
            }
            let (abandon, back) = app_runtime::ActionButtons::Abandon.show_row(ui, true, |_| {});
            received.abandon_confirmation = !back;
            return !abandon;
        }
        let received = matches!(form.work, Some(Work::Received(_)));
        let waiting = form.waiting();
        let needs_restart = matches!(
            form.request_failure,
            Some(CreateBindFailure::Uncertain(_) | CreateBindFailure::AccountSetupRequired(_))
        );
        let editable = !waiting && !self.runtime.close_requested;
        let metadata_editable = editable && !received && !needs_restart;
        if !received && !needs_restart {
            ui.colored_label(RED, "建立前請先在 Battle.net 綁定手機號碼並完成簡訊驗證。");
            ui.add_space(10.0);
        }
        let (name, note) = ui
            .add_enabled_ui(metadata_editable, |ui| form.fields.show(ui, None))
            .inner;
        if name.changed() || note.changed() {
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
                editable && self.runtime.vault_for_add().is_ok(),
                |_| {},
            );
            if submit {
                form.request_failure = None;
                let target = form.fields.add_target(&self.model, form.group);
                match parse_login_url(&form.url) {
                    Ok(token) => {
                        form.invalid_url = false;
                        form.error.clear();
                        let destination = target
                            .and_then(|target| target.prepare(self.runtime.vault_for_add()?));
                        if !form.fields.invalid() {
                            match destination {
                                Err(error) => form.error = error,
                                Ok(destination) => {
                                    if let Err(error) =
                                        form.start(&self.runtime, &self.model, token, destination)
                                    {
                                        if ErrorCode::FileTooLarge.matches_message(&error) {
                                            form.error = error;
                                        } else {
                                            form.request_failure =
                                                Some(CreateBindFailure::NotSent(error));
                                        }
                                    }
                                }
                            }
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
                [
                    (form.fields.invalid_name, &name),
                    (form.invalid_url, &field),
                ],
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

    fn created_authenticator_dialog(
        &mut self,
        ui: &mut egui::Ui,
        form: &mut Form,
        name: &egui::Response,
    ) -> bool {
        let Some(Work::Received(received)) = &mut form.work else {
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
        self.show_preview_code(ui, &mut received.code, &received.authenticator.secret);
        ui.label(SUCCESS_NOTICE);
        let previous_group = form.group;
        let (save, _) = self.recovery_footer(
            ui,
            "保存至",
            &mut form.group,
            app_runtime::ActionButtons::Single("確認"),
        );
        if previous_group != form.group {
            form.error.clear();
        }
        if save {
            let result = received
                .preview
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|preview| {
                    self.confirm_add(
                        &mut form.fields,
                        form.group,
                        preview,
                        crate::runtime::PendingImport::Created,
                    )
                });
            match result {
                Ok(()) => return false,
                Err(error) => form.error = error,
            }
        }
        let invalid = show_invalid_fields(ui, [(form.fields.invalid_name, name)], save);
        if !invalid && !form.error.is_empty() {
            let error = ui.colored_label(RED, &form.error);
            if save {
                error.scroll_to_me(None);
            }
        }
        true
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
