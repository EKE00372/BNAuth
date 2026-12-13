//! Full application frames for recovery and binding, including native window commands.
use super::*;
use crate::test_support::click_events;
use bnauth_core::{Authenticator, ErrorCode, Secret, Uuid, VaultSnapshot};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

pub(super) const SERIAL: &str = "US-1234-5678-9012";
pub(super) const RESTORE: &str = "ABCD123456";
pub(super) const SEED: [u8; 20] = *b"12345678901234567890"; // RFC 6238 example.

#[derive(Default)]
pub(super) struct FrameOutput {
    pub(super) viewport: Vec<egui::ViewportCommand>,
    pub(super) copied: Vec<String>,
}

impl FrameOutput {
    pub(super) fn extend(&mut self, other: Self) {
        self.viewport.extend(other.viewport);
        self.copied.extend(other.copied);
    }
}

pub(super) fn frame(ui: &mut GroupUi, closing: bool, events: Vec<egui::Event>) -> FrameOutput {
    let mut input = ui.input(ui.size, events);
    if closing {
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
    }
    let mut output = ui.app_frame(input);
    FrameOutput {
        viewport: output
            .viewport_output
            .remove(&egui::ViewportId::ROOT)
            .unwrap()
            .commands,
        copied: output
            .platform_output
            .commands
            .into_iter()
            .filter_map(|command| match command {
                egui::OutputCommand::CopyText(value) => Some(value),
                _ => None,
            })
            .collect(),
    }
}

pub(super) fn draw(ui: &mut GroupUi) {
    frame(ui, false, Vec::new());
}

pub(super) fn click(ui: &mut GroupUi, label: &str) -> FrameOutput {
    // Prefer the dialog button or popup option over the title or background tab.
    let point = ui
        .points(label)
        .into_iter()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| panic!("No visible text: {label}"));
    let mut result = click_at(ui, point);
    if matches!(label, "＋ 新增" | "開始恢復" | "建立並綁定") {
        result.extend(until(ui, |ui| ui.app.runtime.add_check.is_none()));
    }
    result
}

pub(super) fn click_at(ui: &mut GroupUi, point: Pos2) -> FrameOutput {
    let mut result = FrameOutput::default();
    for pressed in [true, false] {
        let events = click_events(point, egui::PointerButton::Primary, pressed);
        result.extend(frame(ui, false, events));
    }
    result.extend(frame(ui, false, Vec::new()));
    result
}

pub(super) fn until(ui: &mut GroupUi, done: impl Fn(&GroupUi) -> bool) -> FrameOutput {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut result = FrameOutput::default();
    loop {
        result.extend(frame(ui, false, Vec::new()));
        if done(ui) {
            return result;
        }
        assert!(Instant::now() < deadline, "add operation did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(super) fn ready(vault: VaultSnapshot) -> GroupUi {
    let mut ui = GroupUi::new();
    ui.use_memory_vault(vault);
    ui.app.dialog = None;
    for _ in 0..3 {
        draw(&mut ui);
    }
    ui
}

pub(super) fn open_add_menu(ui: &mut GroupUi) {
    click(ui, "＋ 新增");
    assert!(ui.app.dialog.is_none());
    for label in ["從密鑰恢復", "從 Email 恢復", "建立並綁定"] {
        assert_eq!(ui.points(label).len(), 1, "{label}");
    }
}

pub(super) fn target_vault(index: usize, name: &str, alias: &str) -> (VaultSnapshot, Uuid) {
    let mut original = list_vault(300);
    for group in &mut original.groups[1..] {
        group.name = "其他分組".into();
    }
    original.groups[index].name = name.into();
    original.authenticators[0].alias = alias.into();
    let target = original.groups[index].id;
    original.group_memberships[99].group_id = target;
    original.group_memberships[99].sort_order = 100;
    original.validate().unwrap();
    (original, target)
}

pub(super) fn assert_added<'a>(
    ui: &'a GroupUi,
    original: &VaultSnapshot,
    target: Uuid,
    order: u32,
) -> &'a Authenticator {
    let saved = ui.current();
    assert_eq!(saved.revision, original.revision + 1);
    let (entry, previous) = saved.authenticators.split_last().unwrap();
    assert_eq!(previous, original.authenticators.as_slice());
    assert_eq!(entry.secret, Secret::from_bytes(SEED));
    let membership = saved.group_memberships.last().unwrap();
    assert_eq!(membership.authenticator_id, entry.id);
    assert_eq!(membership.group_id, target);
    assert_eq!(membership.sort_order, order);
    entry
}

pub(super) fn choose_destination(ui: &mut GroupUi, target: &str) {
    let target_labels = ui.points(target).len();
    let other_labels = ui.points("其他分組").len();
    click(ui, "預設");
    assert_eq!(ui.points(target).len(), target_labels + 1);
    assert_eq!(ui.points("其他分組").len(), other_labels + 1);
    click(ui, target);
}

pub(super) fn logical_key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

pub(super) fn clear_events() -> Vec<egui::Event> {
    vec![
        logical_key(egui::Key::A, egui::Modifiers::COMMAND),
        logical_key(egui::Key::Backspace, egui::Modifiers::NONE),
    ]
}

pub(super) fn replace(ui: &mut GroupUi, editor: DialogEditor, value: &str) {
    ui.ctx
        .memory_mut(|memory| memory.request_focus(editor.id()));
    let mut events = clear_events();
    if !value.is_empty() {
        events.push(egui::Event::Paste(value.to_owned()));
    }
    frame(ui, false, events);
}

// Only the add flows need independent control of each cleanup and each write.
const RESIDUE_PATH: &str =
    r"D:\BNAuth-fixture\.BNAuth.bnauth.00000000-0000-0000-0000-000000000001.tmp";

#[derive(Clone, Copy)]
pub(super) enum AddFailure {
    Write,
    Blocked,
    Residue(ErrorCode),
}

pub(super) struct AddSave {
    original: VaultSnapshot,
    failure: AddFailure,
    records: Mutex<Vec<Authenticator>>,
    cleanups: AtomicUsize,
    release: mpsc::Sender<Result<(), String>>,
    gate: Mutex<mpsc::Receiver<Result<(), String>>>,
}

struct AddRepository {
    save: Arc<AddSave>,
    state: bnauth_app::RepositoryState,
}

impl bnauth_app::Repository for AddRepository {
    fn commit(&mut self, candidate: &VaultSnapshot) -> Result<bnauth_app::CommitOutcome, String> {
        assert!(!self.state.needs_attention());
        assert_eq!(candidate.authenticators.len(), 1);
        let entry = &candidate.authenticators[0];
        {
            let mut records = self.save.records.lock().unwrap();
            if let Some(first) = records.first() {
                assert_eq!(first, entry);
            }
            records.push(entry.clone());
        }
        if let Err(error) = self.save.wait() {
            self.state.cleanup_required = matches!(self.save.failure, AddFailure::Residue(_));
            self.state.blocked = matches!(self.save.failure, AddFailure::Blocked);
            return Err(error);
        }
        crate::test_support::saved_snapshot(candidate)
    }

    fn retry_cleanup(&mut self) -> Result<(), String> {
        assert!(self.state.cleanup_required && !self.state.blocked);
        self.save.cleanups.fetch_add(1, Ordering::SeqCst);
        self.save.wait()?;
        self.state.cleanup_required = false;
        Ok(())
    }

    fn defer_cleanup(&mut self) {
        self.state.cleanup_required = false;
    }

    fn state(&self) -> bnauth_app::RepositoryState {
        self.state
    }
}

pub(super) fn failing_save(ui: &mut GroupUi, failure: AddFailure) -> Arc<AddSave> {
    let (release, gate) = mpsc::channel();
    let save = Arc::new(AddSave {
        original: ui.current().clone(),
        failure,
        records: Mutex::default(),
        cleanups: AtomicUsize::new(0),
        release,
        gate: Mutex::new(gate),
    });
    let worker = save.clone();
    ui.app.runtime.app = bnauth_app::Application::start(Box::new(move || {
        let repo = AddRepository {
            save: worker.clone(),
            state: Default::default(),
        };
        Ok((Box::new(repo), Some(worker.original.clone())))
    }));
    until(ui, |ui| {
        ui.app.runtime.app.phase == bnauth_app::Phase::Ready
    });
    save
}

impl AddSave {
    fn wait(&self) -> Result<(), String> {
        self.gate
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .expect("the test must release each save or cleanup")
    }

    pub(super) fn assert_counts(&self, writes: usize, cleanups: usize) {
        assert_eq!(self.records.lock().unwrap().len(), writes);
        assert_eq!(self.cleanups.load(Ordering::SeqCst), cleanups);
    }

    pub(super) fn first_record(&self) -> Authenticator {
        self.records.lock().unwrap()[0].clone()
    }

    pub(super) fn fail_write(&self, ui: &mut GroupUi) {
        self.release
            .send(Err(ErrorCode::WriteFailed.notice().to_string()))
            .unwrap();
        until(ui, |ui| ui.app.runtime.app.error.is_some());
        let app = &ui.app.runtime.app;
        assert!(app.has_pending());
        assert_eq!(ui.current(), &self.original);
        assert_eq!(
            app.repository_state.blocked,
            matches!(self.failure, AddFailure::Blocked)
        );
        assert_eq!(
            app.repository_state.cleanup_required,
            matches!(self.failure, AddFailure::Residue(_))
        );
        self.assert_counts(1, 0);
    }

    pub(super) fn fail_cleanups(
        &self,
        ui: &mut GroupUi,
        during: impl Fn(&GroupUi),
        after: impl Fn(&mut GroupUi),
    ) -> usize {
        let AddFailure::Residue(code) = self.failure else {
            return 0;
        };
        let failures = if code == ErrorCode::DeleteFailed {
            2
        } else {
            1
        };
        let notice = code.manual_delete(RESIDUE_PATH).to_string();
        for attempt in 1..=failures {
            click(ui, "重試");
            assert!(ui.app.runtime.app.cleaning);
            during(ui);
            self.release.send(Err(notice.clone())).unwrap();
            until(ui, |ui| {
                !ui.app.runtime.app.cleaning
                    && ui.app.runtime.app.error.as_deref() == Some(notice.as_str())
            });
            let app = &ui.app.runtime.app;
            assert!(app.has_pending());
            assert!(app.repository_state.cleanup_required && !app.repository_state.blocked);
            assert!(ui.app.runtime.close_blocked());
            assert!(!ui.points(code.description()).is_empty());
            assert!(
                !ui.points(&format!("請手動刪除下列檔案：\n{RESIDUE_PATH}"))
                    .is_empty()
            );
            assert_eq!(ui.current(), &self.original);
            self.assert_counts(1, attempt);
            after(ui);
        }
        failures
    }

    pub(super) fn complete(&self, ui: &mut GroupUi) -> FrameOutput {
        self.release.send(Ok(())).unwrap();
        let output = until(ui, |ui| !ui.app.runtime.close_blocked());
        assert_eq!(ui.current().revision, self.original.revision + 1);
        output
    }

    pub(super) fn retry(&self, ui: &mut GroupUi, during: impl Fn(&GroupUi)) -> FrameOutput {
        let mut output = click(ui, "重試");
        if matches!(self.failure, AddFailure::Residue(_)) {
            assert!(ui.app.runtime.app.cleaning);
            during(ui);
            self.release.send(Ok(())).unwrap();
            output.extend(until(ui, |ui| ui.app.runtime.app.saving));
        }
        assert!(ui.app.runtime.app.saving);
        during(ui);
        output.extend(self.complete(ui));
        output
    }
}
