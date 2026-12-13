use super::*;
use crate::otp_cache::PreviewCode;
use bnauth_core::{ErrorCode, ImportPreview, RecoveryDestination, RecoveryMaterial, Secret};
#[cfg(not(test))]
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use zeroize::Zeroizing;

pub(super) const TITLE: &str = "從 Email 恢復";
const REQUEST_LIMIT: Duration = Duration::from_secs(30);
const EMAIL_LIMIT: usize = 254;
pub(super) type Reply = Result<Secret, String>;
#[cfg(test)]
pub(crate) type Dispatch =
    Box<dyn Fn(&str, &RecoveryMaterial, Instant) -> Result<Receiver<Reply>, &'static str>>;

#[derive(Default)]
pub(super) struct Form {
    email: String,
    serial: String,
    restore: Zeroizing<String>,
    invalid_email: bool,
    invalid_serial: bool,
    invalid_restore: bool,
    fields: EntryFields,
    keep_email: bool,
    group: Uuid,
    work: Option<Work>,
    pub(super) error: String,
}

fn valid_email(email: &str) -> bool {
    email.len() <= EMAIL_LIMIT
        && email.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty()
                && !domain.is_empty()
                && !domain.contains(['@', ',', '，', ';', '；'])
                && !domain.contains("..")
                && !email.chars().any(|c| c.is_whitespace() || c.is_control())
        })
}

enum Work {
    Waiting {
        reply: Receiver<Reply>,
        deadline: Instant,
        // Dropping the pending job also tells its worker to stop consuming the response.
        #[cfg(not(test))]
        _active: Arc<()>,
        destination: RecoveryDestination,
        material: RecoveryMaterial,
    },
    Received(Box<Received>),
}

struct Received {
    preview: Result<ImportPreview, String>,
    code: PreviewCode,
    reveal_preview: bool,
}

impl Form {
    fn copy_email_to_note(&mut self) {
        self.fields.description.clear();
        self.fields
            .description
            .extend(self.email.trim().chars().take(MAX_ENTRY_CHARS));
    }

    pub(super) fn reply_deadline(&self) -> Option<Instant> {
        match &self.work {
            Some(Work::Waiting { deadline, .. }) => Some(*deadline),
            _ => None,
        }
    }

    pub(super) fn in_progress(&self) -> bool {
        self.work.is_some()
    }

    pub(super) fn start(
        &mut self,
        runtime: &crate::runtime::RuntimeState,
        serial: bnauth_core::SubmittedSerial,
        destination: RecoveryDestination,
    ) -> Result<(), String> {
        if runtime.close_requested || self.in_progress() {
            return Err("請先完成目前的恢復工作。".into());
        }
        destination.check_vault(runtime.vault_for_add()?)?;
        let material = RecoveryMaterial::from_submitted_serial(serial, &self.restore)?;
        let email = self.email.trim();
        let deadline = Instant::now() + REQUEST_LIMIT;
        #[cfg(not(test))]
        let active = Arc::new(());
        #[cfg(not(test))]
        let reply = start_battle_net_recovery(
            &runtime.ui_ctx,
            email,
            &self.serial,
            &material,
            deadline,
            Arc::downgrade(&active),
        )?;
        #[cfg(test)]
        let reply = runtime
            .recovery_dispatch
            .as_ref()
            .ok_or("測試未設定人工恢復回覆。")?(email, &material, deadline)?;
        self.work = Some(Work::Waiting {
            reply,
            deadline,
            #[cfg(not(test))]
            _active: active,
            destination,
            material,
        });
        Ok(())
    }

    pub(super) fn poll(&mut self, runtime: &crate::runtime::RuntimeState, model: &VaultModel) {
        let Some(Work::Waiting {
            reply, deadline, ..
        }) = &self.work
        else {
            return;
        };
        let reply = match reply.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) if Instant::now() < *deadline => return,
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                Err(ErrorCode::retry_connection().to_string())
            }
        };
        let Some(Work::Waiting {
            destination,
            material,
            ..
        }) = self.work.take()
        else {
            unreachable!("polled a waiting recovery")
        };
        match reply {
            Ok(secret) => {
                let preview = runtime
                    .app
                    .current
                    .as_ref()
                    .ok_or_else(|| "恢復時使用的資料庫已變更。".to_owned())
                    .and_then(|vault| {
                        crate::runtime::check_recovered_secret(model, &secret)?;
                        destination.preview(vault, material, secret)
                    });
                self.work = Some(Work::Received(Box::new(Received {
                    preview,
                    code: PreviewCode::default(),
                    reveal_preview: true,
                })));
            }
            Err(error) => self.error = error,
        }
    }
}

impl BnAuthApp {
    pub(super) fn open_email_recovery(&mut self, ctx: &egui::Context) {
        self.open_dialog(
            ctx,
            Dialog::EmailRecovery(Box::new(Form {
                group: self.group,
                keep_email: true,
                ..Form::default()
            })),
        );
    }

    pub(super) fn email_recovery_dialog(&mut self, ui: &mut egui::Ui, form: &mut Form) -> bool {
        let recovering = form.in_progress();
        let editable = !self.runtime.close_requested && self.runtime.add_check.is_none();
        ui.label("憑帳號 Email、序列號和還原碼，取回綁定於該帳號的驗證器。");
        let (email_field, serial_field, restore_field) = ui
            .add_enabled_ui(editable && !recovering, |ui| {
                ui.label("Email *");
                let paste = limited_edit::prepare_paste(
                    ui,
                    DialogEditor::RecoveryEmail.id(),
                    EMAIL_LIMIT,
                    |_| true,
                );
                let email = ui.add(
                    egui::TextEdit::singleline(&mut form.email)
                        .id(DialogEditor::RecoveryEmail.id())
                        .hint_text("example@mail.com")
                        .desired_width(f32::INFINITY)
                        .char_limit(EMAIL_LIMIT),
                );
                drop(paste);
                if email.changed() {
                    form.invalid_email = false;
                    if form.keep_email {
                        form.copy_email_to_note();
                    }
                }
                let (serial, restore) = app_runtime::show_serial_and_restore(
                    ui,
                    &mut form.serial,
                    &mut form.restore,
                    app_runtime::RecoveryFields::Email,
                );
                if serial.changed() {
                    form.invalid_serial = false;
                }
                if restore.changed() {
                    form.invalid_restore = false;
                }
                (email, serial, restore)
            })
            .inner;
        let (name_field, alias_field, metadata_changed) = ui
            .add_enabled_ui(editable, |ui| {
                let (name_field, note_field, alias_field) = form.fields.show(ui, None);
                let note_changed = note_field.changed();
                if note_changed {
                    form.keep_email = false;
                }
                let keep_changed = ui
                    .checkbox(&mut form.keep_email, "將 Email 存為備註")
                    .changed();
                if keep_changed {
                    if form.keep_email {
                        form.copy_email_to_note();
                    } else {
                        form.fields.description.clear();
                    }
                }
                let changed =
                    name_field.changed() || note_changed || alias_field.changed() || keep_changed;
                (name_field, alias_field, changed)
            })
            .inner;
        if recovering {
            return self.email_recovery_progress(
                ui,
                form,
                &name_field,
                &alias_field,
                metadata_changed,
            );
        }

        let submit = ui
            .add_enabled_ui(editable, |ui| {
                self.recovery_footer(
                    ui,
                    "恢復至",
                    &mut form.group,
                    app_runtime::ActionButtons::Single("開始恢復"),
                )
                .0
            })
            .inner;
        if submit {
            form.invalid_email = !valid_email(form.email.trim());
            let serial = bnauth_core::submit_serial_input(&mut form.serial, true);
            form.invalid_serial = serial.is_err();
            form.invalid_restore =
                bnauth_core::submit_restore_input(&mut form.restore, true).is_err();
            let target = form.fields.add_target(&self.model, form.group);
            form.error.clear();
            if !form.invalid_email
                && !form.invalid_restore
                && let Ok(Some(serial)) = serial
            {
                let result = target.and_then(|target| {
                    self.runtime.check_online_add(target, |destination| {
                        AddAction::Recover(serial, destination)
                    })
                });
                if !form.fields.invalid()
                    && let Err(error) = result
                {
                    form.error = error;
                }
            }
        }
        show_invalid_fields(
            ui,
            [
                (form.invalid_email, &email_field),
                (form.invalid_serial, &serial_field),
                (form.invalid_restore, &restore_field),
                (form.fields.invalid_name, &name_field),
                (form.fields.invalid_alias, &alias_field),
            ],
            submit,
        );
        if !form.error.is_empty() {
            ui.colored_label(RED, &form.error);
        }
        true
    }

    fn email_recovery_progress(
        &mut self,
        ui: &mut egui::Ui,
        form: &mut Form,
        name_field: &egui::Response,
        alias_field: &egui::Response,
        metadata_changed: bool,
    ) -> bool {
        let Some(Work::Received(received)) = &mut form.work else {
            ui.spinner();
            ui.label("正在等待恢復結果");
            return true;
        };
        let preview = match &received.preview {
            Ok(preview) => preview,
            Err(error) => {
                let hint = ui.colored_label(RED, error);
                if std::mem::take(&mut received.reveal_preview) {
                    hint.scroll_to_me(Some(egui::Align::Min));
                }
                return !ui.button("取消").clicked();
            }
        };
        ui.add_space(8.0);
        self.show_preview_code(ui, &mut received.code, &preview.secret);
        let reveal_preview = std::mem::take(&mut received.reveal_preview);
        let previous_group = form.group;
        let (save, cancel) = self.recovery_footer(
            ui,
            "恢復至",
            &mut form.group,
            app_runtime::ActionButtons::Confirm,
        );
        if cancel {
            return false;
        }
        if form.group != previous_group || metadata_changed {
            form.error.clear();
        }
        if save {
            match self.confirm_add(
                &mut form.fields,
                form.group,
                preview,
                crate::runtime::PendingImport::FromEmail,
            ) {
                Ok(()) => return false,
                Err(_) if form.fields.invalid() => form.error.clear(),
                Err(error) => form.error = error,
            }
        }
        let invalid = show_invalid_fields(
            ui,
            [
                (form.fields.invalid_name, name_field),
                (form.fields.invalid_alias, alias_field),
            ],
            save,
        );
        if !form.error.is_empty() {
            let error = ui.colored_label(RED, &form.error);
            if save && !invalid {
                error.scroll_to_me(None);
            }
        }
        if reveal_preview {
            ui.scroll_to_cursor(Some(egui::Align::Max));
        }
        true
    }
}

#[cfg(not(test))]
fn start_battle_net_recovery(
    ctx: &egui::Context,
    email: &str,
    formatted_serial: &str,
    material: &RecoveryMaterial,
    deadline: Instant,
    active: std::sync::Weak<()>,
) -> Result<Receiver<Reply>, String> {
    let email = Zeroizing::new(email.to_owned());
    let serial = formatted_serial.to_owned();
    let restore_code = Zeroizing::new(material.restore_code().to_owned());
    let (sender, receiver) = crate::runtime::worker_channel(ctx);
    std::thread::Builder::new()
        .name("bnauth-email-recovery".into())
        .spawn(move || {
            let result = bnauth_adapters::email_recovery::recover_existing(
                &email,
                &serial,
                &restore_code,
                deadline,
                || active.strong_count() == 0,
            );
            sender.send(result);
        })
        .map_err(|_| ErrorCode::retry_connection().to_string())?;
    Ok(receiver)
}
