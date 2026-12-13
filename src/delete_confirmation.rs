use super::*;

impl BnAuthApp {
    pub(super) fn delete_confirmation(&mut self, ui: &mut egui::Ui, ids: &mut Vec<Uuid>) -> bool {
        let count = ids.len();
        let summary = if let [id] = ids.as_slice() {
            let entry = self.model.entry(*id).expect("selected entry");
            let groups = self.model.group_names(entry, "／");
            format!("{} · {groups}", entry.record.name)
        } else if self.searching() {
            format!("刪除搜尋結果中選取的 {count} 個驗證器。")
        } else {
            let name = self.model.group_name(self.group).expect("current group");
            format!("刪除「{name}」分組內的 {count} 個驗證器。")
        };
        ui.add(egui::Label::new(summary).wrap());
        if ids.iter().any(|&id| {
            self.model
                .entry(id)
                .expect("selected entry")
                .memberships
                .len()
                > 1
        }) {
            ui.colored_label(
                RED,
                if count == 1 {
                    "刪除後，此驗證器會從所有分組中移除。"
                } else {
                    "刪除後，這些驗證器會從所有分組中移除。"
                },
            );
        }
        ui.colored_label(RED, "此操作無法復原。");
        let confirm = egui::Button::new(egui::RichText::new("確認").color(ON_ACCENT)).fill(DANGER);
        if !ui.add(confirm).clicked() {
            return true;
        }
        let candidate = self.model.snapshot_for_deletion(self.current_vault(), ids);
        if let Err(error) = self
            .runtime
            .queue_edit(ListEdit::Delete(std::mem::take(ids)), || candidate)
        {
            self.notify(error);
        }
        false
    }
}
