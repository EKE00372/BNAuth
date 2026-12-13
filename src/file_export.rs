use super::*;
use crate::runtime::{RuntimeState, poll_file_job, start_file_job};
use bnauth_adapters::{export_file, native, winauth2};
use bnauth_core::ErrorCode;
use export_file::Format;
use std::sync::Arc;

pub(super) fn display_file_path(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let ordinary = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        Some(format!(r"\\{unc}"))
    } else if let Some(dos) = text.strip_prefix(r"\\?\")
        && dos.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && dos.as_bytes().get(1) == Some(&b':')
        && dos.as_bytes().get(2) == Some(&b'\\')
    {
        Some(dos.to_owned())
    } else {
        None
    };
    // Keep verbatim syntax when removing it could change how the displayed
    // location is interpreted. The actual PathBuf always retains this syntax.
    if let Some(ordinary) = ordinary
        && ordinary.encode_utf16().count() < 260
        && !ordinary
            .split('\\')
            .any(|part| part.ends_with(['.', ' ']) || export_file::is_reserved_filename(part))
    {
        return ordinary;
    }
    text.into_owned()
}

#[derive(Clone, Copy)]
pub(super) enum ExportTarget {
    Xml(Uuid),
    Group(Uuid),
    Full,
    Aliases,
}

pub(super) struct ExportForm {
    target: ExportTarget,
    stem: String,
    error: String,
}

impl ExportForm {
    pub(super) fn format(&self) -> Format {
        match self.target {
            ExportTarget::Xml(_) => Format::WinAuth2Xml,
            ExportTarget::Group(_) => Format::Group,
            ExportTarget::Full => Format::Full,
            ExportTarget::Aliases => Format::AliasJson,
        }
    }

    pub(super) fn name<'a>(&self, model: &'a VaultModel) -> &'a str {
        match self.target {
            ExportTarget::Xml(id) => model.entry(id).map_or("", |entry| &entry.record.name),
            ExportTarget::Group(id) => model.group_name(id).unwrap_or_default(),
            ExportTarget::Full => "BNAuth",
            ExportTarget::Aliases => export_file::ALIAS_FILENAME,
        }
    }
}

impl BnAuthApp {
    pub(super) fn open_export(&mut self, ctx: &egui::Context, target: ExportTarget) {
        if !self.runtime.can_open_file_dialog() || self.runtime.app.current.is_none() {
            return;
        }
        let mut form = ExportForm {
            target,
            stem: String::new(),
            error: String::new(),
        };
        match target {
            ExportTarget::Xml(id) => {
                let Some(entry) = self.model.entry(id) else {
                    return;
                };
                if let Err(error) = winauth2::validate(&entry.record) {
                    form.error = error;
                }
            }
            ExportTarget::Group(id) if self.model.group_count(id) == 0 => return,
            ExportTarget::Aliases if self.model.alias_count() == 0 => return,
            _ => {}
        }
        let name = match target {
            ExportTarget::Group(id) if id == self.model.default_group() => "Default",
            _ => form.name(&self.model),
        };
        form.stem = export_file::suggested_stem(form.format(), name);
        self.open_dialog(ctx, Dialog::Export(form));
    }

    pub(super) fn file_export_dialog(&mut self, ui: &mut egui::Ui, form: &mut ExportForm) {
        let format = form.format();
        ui.add_space(8.0);
        ui.label(egui::RichText::new(form.name(&self.model)).size(18.0));
        ui.add_space(6.0);
        match form.target {
            ExportTarget::Full => {
                let groups = self.model.groups.len();
                let authenticators = self.model.entries.len();
                ui.label(format!(
                    "匯出所有資料，共 {groups} 個分組、{authenticators} 個驗證器。"
                ));
                ui.label("保留所有分組名稱、完整驗證器資料、分頁順序及組內排序，包含空分組。");
            }
            ExportTarget::Xml(_) => {
                ui.label("生成可用於 WinAuth2 的 XML 檔案。");
                ui.label("名稱、備註、序號與還原碼會以附加資料的形式一併寫入，明文儲存。");
                ui.add_space(8.0);
                ui.colored_label(MUTED, "WinAuth2 無法讀取附加資料，僅作為備份使用。用 WinAuth2 重新保存後，這些附加資料會丟失，請保留原匯出檔。");
                ui.label(
                    egui::RichText::new(
                        "WinAuth2 顯示的還原碼由它自行推算，可能與 XML 保存的值不同。",
                    )
                    .size(12.0)
                    .color(RED),
                );
            }
            ExportTarget::Group(id) => {
                let authenticators = self.model.group_count(id);
                ui.label(format!("匯出此分組的驗證器，共 {authenticators} 個。"));
                ui.label("分組名稱及組內排序會一併保存。");
            }
            ExportTarget::Aliases => {
                let authenticators = self.model.alias_count();
                ui.label(format!("匯出全庫有別名的驗證器，共 {authenticators} 個。"));
                ui.label("檔案開頭是共用校時資料，每筆只包含密鑰、名稱和別名。");
                ui.label("檔案會存到 BNAuth.exe 所在的資料夾，並取代同名檔案。");
            }
        }
        if format != Format::WinAuth2Xml {
            ui.add_space(8.0);
            ui.colored_label(RED, "檔案以明文儲存。");
        }
        let busy = self.runtime.export_job.is_some();
        if format != Format::AliasJson {
            ui.add_space(8.0);
            ui.label("檔名");
            egui::containers::Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut form.stem)
                            .id(DialogEditor::ExportFilename.id())
                            .desired_width(f32::INFINITY),
                    );
                },
                |ui| ui.label(format!(".{}", format.extension())),
            );
            ui.label("檔案會存到 BNAuth.exe 所在的資料夾，同名檔案會自動編號。");
        }
        if !form.error.is_empty() {
            ui.add_space(8.0);
            ui.colored_label(RED, &form.error);
        }
        ui.add_space(12.0);
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                if self.runtime.close_requested {
                    ui.label("將在檔案匯出結束後關閉。");
                } else {
                    ui.label(format!("正在寫入{}", format.label()));
                }
            });
            return;
        }
        if ui
            .add(egui::Button::new(egui::RichText::new("匯出").color(ON_ACCENT)).fill(BLUE))
            .clicked()
            && let Err(error) = self.runtime.write_export(form)
        {
            form.error = error;
        }
    }
}

impl RuntimeState {
    fn write_export(&mut self, form: &mut ExportForm) -> Result<(), String> {
        form.error.clear();
        let format = form.format();
        let current = self.app.current.as_ref().ok_or("請先建立或開啟資料庫。")?;
        let clock = self.clock.last_success();
        let group = match form.target {
            ExportTarget::Xml(id) => {
                let record = current
                    .authenticators
                    .iter()
                    .find(|entry| entry.id == id)
                    .ok_or("找不到要匯出的驗證器。")?
                    .clone();
                winauth2::validate(&record)?;
                let offset = clock.map(|record| record.offset_ms);
                return self.start_export_write(form.stem.clone(), format, move || {
                    Ok(winauth2::encode_from_validated(&record, offset))
                });
            }
            ExportTarget::Group(id) => Some(id),
            ExportTarget::Full | ExportTarget::Aliases => None,
        };
        let current = Arc::clone(current);
        let service_time_sync = bnauth_core::ServiceTimeSync {
            battlenet: clock.cloned(),
        };
        self.start_export_write(form.stem.clone(), format, move || {
            if format == Format::AliasJson {
                return native::encode_aliases_from_validated(
                    &current.authenticators,
                    &service_time_sync,
                );
            }
            let mut file = match group {
                Some(id) => current.export_group(id)?,
                None => current.as_ref().clone(),
            };
            file.service_time_sync = service_time_sync;
            native::encode_backup_from_validated(&file)
        })
    }

    fn start_export_write<B: AsRef<[u8]>>(
        &mut self,
        stem: String,
        format: Format,
        encode: impl FnOnce() -> Result<B, String> + Send + 'static,
    ) -> Result<(), String> {
        let primary = self.path.clone();
        let cleanup = Arc::clone(&self.export_cleanup);
        self.export_job = Some(start_file_job(
            &self.ui_ctx,
            "bnauth-file-export",
            ErrorCode::WriteFailed,
            move || {
                let mut cleanup = cleanup
                    .lock()
                    .map_err(|_| ErrorCode::WriteFailed.notice().to_string())?;
                export_file::write_with_cleanup(&mut cleanup, &primary, &stem, format, encode)
                    .map(Some)
            },
        )?);
        Ok(())
    }
}

impl BnAuthApp {
    pub(super) fn poll_file_export(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.runtime.export_job else {
            return;
        };
        let Some(result) = poll_file_job(job, ErrorCode::WriteFailed) else {
            return;
        };
        self.runtime.export_job = None;
        match result {
            Ok(Some(path)) => {
                let label = if let Some(Dialog::Export(form)) = &self.dialog {
                    form.format().label()
                } else {
                    "檔案"
                };
                if matches!(self.dialog, Some(Dialog::Export(_))) {
                    self.dialog = None;
                    DialogEditor::ExportFilename.reset(ctx);
                }
                self.notify(format!("已匯出{label}：{}", display_file_path(&path)));
            }
            Ok(None) => {}
            Err(error) => {
                if self.runtime.close_requested {
                    self.runtime.close_requested = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                }
                if let Some(Dialog::Export(form)) = &mut self.dialog {
                    form.error = error;
                } else {
                    self.warn(error);
                }
            }
        }
    }
}
