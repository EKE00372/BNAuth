use super::{DialogEditor, EntryFields};
use bnauth_core::{MAX_ALIAS_CHARS, MAX_ENTRY_CHARS};
use eframe::egui::{self, Event, Id};

impl EntryFields {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        name_hint: Option<&str>,
    ) -> (egui::Response, egui::Response, egui::Response) {
        ui.label("名稱 *");
        let name = show(
            ui,
            &mut self.name,
            DialogEditor::Name.id(),
            MAX_ENTRY_CHARS,
            name_hint,
        );
        ui.label("備註");
        let note = show(
            ui,
            &mut self.description,
            DialogEditor::Description.id(),
            MAX_ENTRY_CHARS,
            None,
        );
        ui.label("別名");
        let alias = show(
            ui,
            &mut self.alias,
            DialogEditor::Alias.id(),
            MAX_ALIAS_CHARS,
            None,
        );
        if name.changed() {
            self.invalid_name = false;
        }
        if alias.changed() {
            self.invalid_alias = false;
        }
        (name, note, alias)
    }
}

pub(super) fn group_name(
    ui: &mut egui::Ui,
    text: &mut String,
    rename_width: Option<f32>,
) -> egui::text_edit::TextEditOutput {
    let mut buffer = InputBuffer {
        text,
        rule: Rule::Group,
    };
    let edit = egui::TextEdit::singleline(&mut buffer);
    let (id, edit) = if let Some(width) = rename_width {
        (
            DialogEditor::GroupRename.id(),
            edit.font(egui::FontId::proportional(13.0))
                .align(egui::Align2::LEFT_CENTER)
                .margin(egui::Margin::symmetric(6, 4))
                .desired_width(width)
                .min_size(egui::vec2(width, 28.0)),
        )
    } else {
        (
            DialogEditor::NewGroupName.id(),
            edit.desired_width(f32::INFINITY)
                .hint_text("輸入名稱後按 Enter 新增"),
        )
    };
    let _paste = prepare_paste(ui, id, bnauth_core::GROUP_NAME_UNITS, |_| true);
    edit.id(id).show(ui)
}

pub(super) enum Rule {
    Group,
    Ascii { uppercase: bool },
}

pub(super) struct InputBuffer<'a> {
    pub text: &'a mut String,
    pub rule: Rule,
}

impl egui::TextBuffer for InputBuffer<'_> {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.text
    }

    fn insert_text(&mut self, text: &str, char_index: egui::text::CharIndex) -> usize {
        let Rule::Ascii { uppercase } = self.rule else {
            let prefix = bnauth_core::group_name_prefix(text, self.text);
            return egui::TextBuffer::insert_text(self.text, prefix, char_index);
        };
        // Keep extra characters so submission cannot accept a valid prefix by mistake.
        let mut accepted: String = text.chars().filter(char::is_ascii_graphic).collect();
        if uppercase {
            accepted.make_ascii_uppercase();
        }
        egui::TextBuffer::insert_text(self.text, &accepted, char_index)
    }

    fn delete_char_range(&mut self, range: std::ops::Range<egui::text::CharIndex>) {
        egui::TextBuffer::delete_char_range(self.text, range);
    }

    fn replace_with(&mut self, text: &str) {
        // egui uses replacement for Undo/Redo. Restore the exact snapshot rather
        // than filtering a previous value or changing its cursor coordinates.
        text.clone_into(self.text);
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<InputBuffer<'static>>()
    }
}

#[must_use]
pub(super) struct FieldPaste(Option<(egui::Context, Vec<(usize, String)>)>);

impl Drop for FieldPaste {
    fn drop(&mut self) {
        if let Some((ctx, originals)) = self.0.take() {
            ctx.input_mut(|input| {
                for (index, text) in originals {
                    input.events[index] = Event::Paste(text);
                }
            });
        }
    }
}

pub(super) fn prepare_paste(
    ui: &egui::Ui,
    id: Id,
    limit: usize,
    keep: impl Fn(char) -> bool,
) -> FieldPaste {
    let mut originals = Vec::new();
    if ui.memory(|memory| memory.has_focus(id)) {
        // The focused editor sees a bounded paste. Another field receiving focus
        // later in the same frame can still process the original clipboard text.
        ui.input_mut(|input| {
            for (index, event) in input.events.iter_mut().enumerate() {
                if let Event::Paste(pasted) = event {
                    if pasted.len() <= limit && pasted.chars().all(&keep) {
                        continue;
                    }
                    let accepted: String =
                        pasted.chars().filter(|ch| keep(*ch)).take(limit).collect();
                    if accepted.len() != pasted.len() {
                        originals.push((index, std::mem::replace(pasted, accepted)));
                    }
                }
            }
        });
    }
    FieldPaste((!originals.is_empty()).then(|| (ui.ctx().clone(), originals)))
}

fn show(
    ui: &mut egui::Ui,
    text: &mut String,
    id: Id,
    limit: usize,
    hint: Option<&str>,
) -> egui::Response {
    let _paste = prepare_paste(ui, id, limit, |ch| ch > '\u{001f}');
    let mut edit = egui::TextEdit::singleline(text)
        .id(id)
        .char_limit(limit)
        .desired_width(f32::INFINITY);
    if let Some(hint) = hint {
        edit = edit.hint_text(hint);
    }
    ui.add(edit)
}
