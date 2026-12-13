use super::*;
use crate::runtime::{GroupImportFile, GroupImportForm, poll_backup, start_file_job};
use bnauth_adapters::{export_file, native};
use bnauth_core::{ErrorCode, ValidatedBackup};
use std::path::PathBuf;

pub(super) use export_file::GROUP_IMPORT_TITLE as TITLE;

impl BnAuthApp {
    pub(super) fn group_import_menu(&mut self, ui: &mut egui::Ui) {
        let state = self.runtime.app.repository_state;
        let response = ui.add_enabled(state.allows_growth(), egui::Button::new(TITLE));
        if !state.allows_writes() {
            response.on_disabled_hover_text(READ_ONLY_UPDATE_NOTICE);
        } else if response.clicked() {
            self.open_group_import(ui.ctx());
            ui.close();
        }
    }

    pub(super) fn open_group_import(&mut self, ctx: &egui::Context) {
        if !self.runtime.can_open_file_dialog() {
            return;
        }
        self.open_dialog(ctx, Dialog::GroupImport(Box::default()));
    }

    fn begin_group_import(&mut self) -> Result<(), String> {
        let directory = self
            .runtime
            .path
            .parent()
            .ok_or_else(|| ErrorCode::ReadFailed.notice().to_string())?
            .to_path_buf();
        let owner = export_file::active_window();
        self.start_group_import_job(move || {
            let Some(path) = export_file::choose_group_import_path(&directory, owner)? else {
                return Ok(None);
            };
            let source = native::read_group_for_import(&path)?;
            Ok(Some((path, source)))
        })
    }

    pub(super) fn start_group_import_job(
        &mut self,
        select: impl FnOnce() -> Result<Option<(PathBuf, ValidatedBackup)>, String> + Send + 'static,
    ) -> Result<(), String> {
        let target = self
            .runtime
            .app
            .current
            .clone()
            .ok_or("請先建立或開啟資料庫。")?;
        let prepare = move || {
            let Some((path, source)) = select()? else {
                return Ok(None);
            };
            let preview = bnauth_core::prepare_group_import_from_validated(
                Arc::unwrap_or_clone(target),
                source,
            )?;
            Ok(Some(GroupImportFile {
                path,
                preview,
                preview_code: Default::default(),
            }))
        };
        self.runtime.group_import_rx = Some(start_file_job(
            &self.runtime.ui_ctx,
            "bnauth-group-import",
            ErrorCode::ReadFailed,
            prepare,
        )?);
        Ok(())
    }

    pub(super) fn poll_group_import(&mut self) {
        let Some((loaded, error)) = poll_backup(&mut self.runtime.group_import_rx) else {
            return;
        };
        if let Some(Dialog::GroupImport(form)) = &mut self.dialog {
            form.loaded = loaded;
            form.error = error;
        } else if !error.is_empty() {
            self.warn(error);
        }
    }

    pub(super) fn group_import_dialog(
        &mut self,
        ui: &mut egui::Ui,
        form: &mut GroupImportForm,
    ) -> bool {
        ui.add_space(8.0);
        ui.label("選擇單個分組的 .bnauth 備份檔案，匯入該分組名稱、驗證器資料及排序。");
        ui.add_space(8.0);
        let busy = self.runtime.group_import_rx.is_some();
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("正在準備分組匯入");
            });
        }
        if ui
            .add_enabled(!busy, egui::Button::new("選擇檔案"))
            .clicked()
            && let Err(error) = self.begin_group_import()
        {
            form.error = error;
        }
        if let Some(loaded) = &mut form.loaded {
            ui.add_space(8.0);
            ui.label(format!(
                "檔案：{}",
                loaded
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            ));
            let preview = &loaded.preview;
            ui.label(format!(
                "匯入「{}」分組，內有 {} 個驗證器。",
                preview.group_name(),
                preview.source_count
            ));
            if preview.reused_count > 0 {
                ui.label(format!(
                    "有 {} 個密鑰已存在，將沿用本機資料。",
                    preview.reused_count
                ));
            }
            if preview.cleared_alias_count > 0 {
                ui.label(format!(
                    "有 {} 個別名重複，匯入時將留空。",
                    preview.cleared_alias_count
                ));
            }
            let first = preview.first_record();
            ui.add_space(6.0);
            ui.label(format!("第一筆驗證器：{}", first.name));
            ui.label("目前驗證碼")
                .on_hover_text(crate::runtime::clock_status_tooltip(
                    &self.runtime.clock,
                    self.runtime.sync_rx.is_some(),
                    ui.style(),
                    RED,
                ));
            self.show_preview_code(ui, &mut loaded.preview_code, &first.secret);
            ui.add_space(12.0);
            if ui
                .add_enabled(
                    !busy && self.runtime.app.repository_state.allows_growth(),
                    egui::Button::new(egui::RichText::new("匯入").color(ON_ACCENT)).fill(BLUE),
                )
                .clicked()
            {
                let runtime = &mut self.runtime;
                if runtime
                    .app
                    .current
                    .as_ref()
                    .map(|v| (v.vault_id, v.revision))
                    != Some((preview.base_vault_id, preview.base_revision))
                {
                    form.error = "資料庫已變更，請重新選擇檔案並預覽。".into();
                } else {
                    let import = crate::runtime::PendingImport::Group;
                    match runtime.queue_edit(ListEdit::Import(import), || {
                        form.loaded
                            .take()
                            .expect("confirmed group preview")
                            .preview
                            .into_candidate()
                    }) {
                        Ok(()) => return false,
                        Err(error) => form.error = error,
                    }
                }
            }
        }
        if !form.error.is_empty() {
            ui.add_space(8.0);
            ui.colored_label(RED, &form.error);
        }
        true
    }
}
