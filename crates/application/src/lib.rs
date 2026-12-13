//! Serialized background commits. The UI sees only acknowledged snapshots.
use bnauth_core::{ErrorCode, ValidatedBackup, VaultIndex, VaultSnapshot};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::thread::{self, JoinHandle};

pub struct CommitOutcome {
    pub snapshot: VaultSnapshot,
    pub warning: Option<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RepositoryState {
    pub cleanup_required: bool,
    pub blocked: bool,
    pub read_only: bool,
    pub growth_limited: bool,
}
impl RepositoryState {
    pub fn needs_attention(self) -> bool {
        self.cleanup_required || self.blocked
    }

    pub fn allows_writes(self) -> bool {
        !self.read_only && !self.needs_attention()
    }

    pub fn allows_growth(&self) -> bool {
        self.allows_writes() && !self.growth_limited
    }
}
pub trait Repository {
    /// Check current permissions without opening the vault again or staging a write.
    fn check_write_access(&self) -> Result<bool, String> {
        Ok(self.state().allows_writes())
    }

    /// Validate the complete candidate before writing; failure must retain the
    /// last acknowledged snapshot and report any unresolved transaction state.
    fn commit(&mut self, candidate: &VaultSnapshot) -> Result<CommitOutcome, String>;
    /// Leave ordinary save residue for startup cleanup without touching the files now.
    fn defer_cleanup(&mut self) {}
    /// Retry residue removal only. This must never commit or advance a revision.
    fn retry_cleanup(&mut self) -> Result<(), String>;
    /// Report retained files or an uncertain transaction even when an operation fails.
    fn state(&self) -> RepositoryState {
        RepositoryState::default()
    }
}
pub type OpenResult<T = VaultSnapshot> = Result<(Box<dyn Repository>, Option<T>), String>;
pub type Factory<T = VaultSnapshot> = Box<dyn Fn() -> OpenResult<T> + Send>;
type OpenedVault = (VaultSnapshot, Box<VaultIndex>);

enum Command {
    Open,
    CheckWriteAccess(Sender<Result<bool, String>>),
    Save(Arc<VaultSnapshot>),
    DeferCleanup,
    Cleanup,
    Stop,
}
enum Response {
    Opened(Result<(Option<OpenedVault>, RepositoryState), String>),
    Saved(Result<CommitOutcome, String>, RepositoryState),
    Cleaned(Result<(), String>, RepositoryState),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Loading,
    Missing,
    Ready,
    Error,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Loaded(Option<Box<VaultIndex>>),
    Committed,
    Cleaned,
    Failed,
}

pub struct Application {
    tx: Sender<Command>,
    rx: Receiver<Response>,
    worker: Option<JoinHandle<()>>,
    pub current: Option<Arc<VaultSnapshot>>,
    pub phase: Phase,
    pub saving: bool,
    pub cleaning: bool,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub repository_state: RepositoryState,
    /// The worker borrows this snapshot through a shared handle for each save attempt.
    pending: Option<Arc<VaultSnapshot>>,
}
impl Application {
    pub fn start(factory: Factory) -> Self {
        Self::start_with_notify(
            Box::new(move || {
                let (repository, snapshot) = factory()?;
                let loaded = snapshot
                    .map(|v| ValidatedBackup::new(v, false))
                    .transpose()?;
                Ok((repository, loaded))
            }),
            || {},
        )
    }

    pub fn start_with_notify(
        factory: Factory<ValidatedBackup>,
        notify: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, requests) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut repository: Option<Box<dyn Repository>> = None;
            while let Ok(command) = requests.recv() {
                let response = match command {
                    Command::Open => {
                        repository = None;
                        Response::Opened(factory().and_then(|(repo, snapshot)| {
                            let loaded =
                                snapshot.map(ValidatedBackup::into_full_parts).transpose()?;
                            let state = repo.state();
                            repository = Some(repo);
                            Ok((loaded, state))
                        }))
                    }
                    Command::CheckWriteAccess(reply) => {
                        let repo = repository
                            .as_ref()
                            .expect("Access check follows a successful Open");
                        // A dismissed menu or form no longer needs this answer.
                        if reply.send(repo.check_write_access()).is_ok() {
                            notify();
                        }
                        continue;
                    }
                    Command::Save(candidate) => {
                        let repo = repository.as_mut().expect("Save follows a successful Open");
                        let result = repo.commit(&candidate);
                        Response::Saved(result, repo.state())
                    }
                    Command::DeferCleanup => {
                        let repo = repository.as_mut().expect("Discard follows a failed save");
                        repo.defer_cleanup();
                        continue;
                    }
                    Command::Cleanup => {
                        let repo = repository
                            .as_mut()
                            .expect("Cleanup follows a successful Open");
                        let result = repo.retry_cleanup();
                        Response::Cleaned(result, repo.state())
                    }
                    Command::Stop => break,
                };
                if results.send(response).is_err() {
                    break;
                }
                notify();
            }
            // Release the native path mutex on the thread that acquired it.
            drop(repository);
        });
        let mut app = Self {
            tx,
            rx,
            worker: Some(worker),
            current: None,
            phase: Phase::Loading,
            saving: false,
            cleaning: false,
            error: None,
            warning: None,
            repository_state: RepositoryState::default(),
            pending: None,
        };
        if let Err(error) = app.send(Command::Open) {
            app.phase = Phase::Error;
            app.error = Some(error);
        }
        app
    }
    pub fn check_write_access(&self) -> Result<Receiver<Result<bool, String>>, String> {
        self.require_repository()?;
        let (reply, result) = mpsc::channel();
        self.send(Command::CheckWriteAccess(reply))?;
        Ok(result)
    }

    /// On `Err`, preflight rejected the save before calling `take_candidate`.
    /// On `Ok`, the application owns the draft and keeps any send error for retry.
    /// Only `poll` can confirm that the worker saved it.
    pub fn commit(&mut self, take_candidate: impl FnOnce() -> VaultSnapshot) -> Result<(), String> {
        if self.phase == Phase::Loading || self.shows_save_status() {
            return Err("前一次保存或暫存檔移除尚未完成。".into());
        }
        self.require_repository()?;
        self.require_writable()?;
        if self.repository_state.read_only {
            return Err(ErrorCode::PermissionDenied.notice().to_string());
        }
        self.pending = Some(Arc::new(take_candidate()));
        self.error = self.retry().err();
        Ok(())
    }
    pub fn retry(&mut self) -> Result<(), String> {
        self.retry_pending(|_| {})
    }

    /// Borrow the candidate retained until saving succeeds or it is discarded.
    pub fn pending_snapshot(&self) -> Option<&VaultSnapshot> {
        self.pending.as_deref()
    }

    pub fn pending_time_sync(&self) -> Option<&bnauth_core::TimeSyncRecord> {
        self.pending_snapshot()
            .and_then(|snapshot| snapshot.service_time_sync.battlenet.as_ref())
    }

    /// Refresh the calibration in a pending save before retrying.
    pub fn retry_with_clock(
        &mut self,
        record: Option<bnauth_core::TimeSyncRecord>,
    ) -> Result<(), String> {
        self.retry_pending(|snapshot| Arc::make_mut(snapshot).service_time_sync.battlenet = record)
    }

    fn retry_pending(
        &mut self,
        update: impl FnOnce(&mut Arc<VaultSnapshot>),
    ) -> Result<(), String> {
        if self.save_in_progress() {
            return Err("正在保存資料或移除暫存檔，請稍候。".into());
        }
        self.require_repository()?;
        // A retained candidate can retry after the file's read-only attribute
        // changes. Let the repository check the live attribute on each attempt.
        self.require_writable()?;
        let snapshot = self.pending.as_mut().ok_or("沒有需要保存的變更。")?;
        update(snapshot);
        let command = Command::Save(Arc::clone(snapshot));
        self.send(command)?;
        self.error = None;
        self.saving = true;
        Ok(())
    }
    pub fn retry_cleanup(&mut self) -> Result<(), String> {
        if self.save_in_progress() {
            return Err("正在保存資料或移除暫存檔，請稍候。".into());
        }
        self.require_repository()?;
        if self.repository_state.blocked {
            return Err("無法確認資料檔的目前狀態，已停止自動移除暫存檔。請保留現有檔案，關閉程式後再處理。".into());
        }
        // A failed save may also leave temporary files. Preserve its candidate and
        // let the caller separately retry the save after cleanup succeeds.
        self.send(Command::Cleanup)?;
        self.error = None;
        self.cleaning = true;
        Ok(())
    }
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn save_in_progress(&self) -> bool {
        self.saving || self.cleaning
    }

    pub fn shows_save_status(&self) -> bool {
        self.save_in_progress() || self.has_pending()
    }

    pub fn discard(&mut self) {
        if self.save_in_progress() {
            return;
        }
        let pending = self.pending.take();
        if pending.is_some() || !self.repository_state.blocked {
            self.error = None;
        }
        if pending.is_some()
            && self.repository_state.cleanup_required
            && !self.repository_state.blocked
        {
            let _ = self.tx.send(Command::DeferCleanup);
            self.repository_state.cleanup_required = false;
        }
    }
    pub fn reload(&mut self) -> Result<(), String> {
        if self.shows_save_status() {
            return Err("請先處理尚未保存的變更或尚未完成的暫存檔移除，再重新載入。".into());
        }
        if self.phase == Phase::Loading {
            return Err("仍在載入中。".into());
        }
        if self.repository_state.cleanup_required {
            return Err(
                "仍有暫存檔尚未移除。請先清理暫存檔，或保留現有檔案，關閉程式後再處理。".into(),
            );
        }
        self.send(Command::Open)?;
        self.phase = Phase::Loading;
        self.error = None;
        Ok(())
    }
    fn require_repository(&self) -> Result<(), String> {
        match self.phase {
            Phase::Loading => Err("資料檔仍在載入中。".into()),
            Phase::Error => Err("請先重新載入資料檔。".into()),
            Phase::Missing | Phase::Ready => Ok(()),
        }
    }
    fn require_writable(&self) -> Result<(), String> {
        if self.repository_state.blocked {
            Err("無法確認資料檔的目前狀態，已停止保存。請保留現有檔案，重新載入或關閉程式後再處理。".into())
        } else if self.repository_state.cleanup_required {
            Err("上次保存留下的暫存檔尚未移除。請先清理暫存檔；移除時不會重新保存資料。".into())
        } else {
            Ok(())
        }
    }
    fn send(&self, command: Command) -> Result<(), String> {
        self.tx.send(command).map_err(|error| {
            let code = match error.0 {
                Command::Open | Command::CheckWriteAccess(_) => ErrorCode::ReadFailed,
                Command::Cleanup => ErrorCode::DeleteFailed,
                _ => ErrorCode::WriteFailed,
            };
            code.notice().to_string()
        })
    }
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(response) = self.rx.try_recv() {
            match response {
                Response::Opened(Ok((snapshot, state))) => {
                    self.phase = if snapshot.is_some() {
                        Phase::Ready
                    } else {
                        Phase::Missing
                    };
                    let (snapshot, index) = snapshot.unzip();
                    self.current = snapshot.map(Arc::new);
                    self.error = None;
                    self.warning = None;
                    self.repository_state = state;
                    events.push(Event::Loaded(index));
                }
                Response::Opened(Err(error)) => {
                    self.phase = Phase::Error;
                    self.error = Some(error);
                    // A failed reopen cannot resolve a previously blocked transaction.
                    // Only a successful open replaces that state with a fresh repository.
                    events.push(Event::Failed);
                }
                Response::Saved(Ok(result), state) => {
                    self.current = Some(Arc::new(result.snapshot));
                    self.warning = result.warning;
                    self.pending = None;
                    self.saving = false;
                    self.error = None;
                    self.phase = Phase::Ready;
                    self.repository_state = state;
                    events.push(Event::Committed);
                }
                Response::Saved(Err(error), state) => {
                    self.saving = false;
                    self.error = Some(error);
                    self.repository_state = state;
                    events.push(Event::Failed);
                }
                Response::Cleaned(Ok(()), state) => {
                    self.cleaning = false;
                    self.warning = None;
                    self.error = None;
                    self.repository_state = state;
                    events.push(Event::Cleaned);
                }
                Response::Cleaned(Err(error), state) => {
                    self.cleaning = false;
                    self.error = Some(error);
                    self.repository_state = state;
                    events.push(Event::Failed);
                }
            }
        }
        events
    }
}
impl Drop for Application {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    #[derive(Default)]
    pub(super) struct Behavior {
        fail_open: bool,
        pub(super) fail_commit: Option<RepositoryState>,
        pub(super) limit_after_save: bool,
        state: RepositoryState,
        pub(super) commits: Vec<VaultSnapshot>,
        cleanups: usize,
    }
    struct MemoryRepo(Arc<Mutex<Behavior>>);
    impl Repository for MemoryRepo {
        fn commit(&mut self, candidate: &VaultSnapshot) -> Result<CommitOutcome, String> {
            let mut behavior = self.0.lock().unwrap();
            behavior.commits.push(candidate.clone());
            if let Some(state) = behavior.fail_commit {
                behavior.state = state;
                return Err("injected disk failure".into());
            }
            behavior.state.growth_limited = behavior.limit_after_save;
            let mut snapshot = candidate.clone();
            snapshot.revision += 1;
            Ok(CommitOutcome {
                snapshot,
                warning: None,
            })
        }
        fn retry_cleanup(&mut self) -> Result<(), String> {
            let mut behavior = self.0.lock().unwrap();
            behavior.cleanups += 1;
            behavior.state.cleanup_required = false;
            Ok(())
        }
        fn defer_cleanup(&mut self) {
            self.0.lock().unwrap().state.cleanup_required = false;
        }
        fn state(&self) -> RepositoryState {
            self.0.lock().unwrap().state
        }
    }
    pub(super) fn start_memory(
        original: &VaultSnapshot,
        failure: RepositoryState,
    ) -> (Application, Arc<Mutex<Behavior>>) {
        let behavior = Arc::new(Mutex::new(Behavior {
            fail_commit: Some(failure),
            ..Behavior::default()
        }));
        let shared = behavior.clone();
        let opened = original.clone();
        let mut app = Application::start(Box::new(move || {
            if shared.lock().unwrap().fail_open {
                return Err("injected open failure".into());
            }
            Ok((Box::new(MemoryRepo(shared.clone())), Some(opened.clone())))
        }));
        drain(&mut app);
        (app, behavior)
    }
    pub(super) fn add_group(original: &VaultSnapshot, name: &str) -> VaultSnapshot {
        let mut candidate = original.clone();
        candidate.groups.push(bnauth_core::Group {
            id: bnauth_core::Uuid::new_v4(),
            name: name.into(),
            sort_order: original.groups.len() as u32,
            is_ungrouped: false,
        });
        candidate
    }
    pub(super) fn drain(app: &mut Application) -> Vec<Event> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut events = Vec::new();
        loop {
            events.extend(app.poll());
            if app.phase != Phase::Loading && !app.saving && !app.cleaning {
                return events;
            }
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
    }
    #[test]
    fn open_failure_never_becomes_an_empty_writable_vault() {
        let mut app = Application::start(Box::new(|| Err("damaged file".into())));
        drain(&mut app);
        assert_eq!(app.phase, Phase::Error);
        assert!(app.current.is_none());
        assert!(app.commit(VaultSnapshot::new_empty).is_err());
        assert!(app.retry_cleanup().is_err());
    }
    #[test]
    fn cleanup_after_failed_import_keeps_candidate_until_save_resumes() {
        let original = VaultSnapshot::new_empty();
        let (mut app, behavior) = start_memory(
            &original,
            RepositoryState {
                cleanup_required: true,
                ..RepositoryState::default()
            },
        );
        let mut candidate = bnauth_core::prepare_import(
            &original,
            "測試驗證器",
            "",
            original.groups[0].id,
            bnauth_core::parse_manual("3132333435363738393031323334353637383930", "", "").unwrap(),
        )
        .unwrap()
        .candidate(&original)
        .unwrap();
        app.commit(|| candidate.clone()).unwrap();
        assert_eq!(drain(&mut app), [Event::Failed]);
        assert!(app.repository_state.cleanup_required);
        app.retry_cleanup().unwrap();
        app.discard();
        assert!(app.has_pending());
        assert!(app.retry().is_err());
        let mut draft = Some(add_group(&original, "另一組"));
        assert!(app.commit(|| draft.take().unwrap()).is_err());
        assert!(draft.is_some());
        assert_eq!(drain(&mut app), [Event::Cleaned]);
        assert!(!app.repository_state.cleanup_required);
        assert_eq!(app.current.as_deref(), Some(&original));
        assert!(app.has_pending());
        assert_eq!(app.pending_snapshot(), Some(&candidate));
        assert_eq!(behavior.lock().unwrap().commits.len(), 1);
        assert_eq!(behavior.lock().unwrap().cleanups, 1);
        behavior.lock().unwrap().fail_commit = None;
        app.retry().unwrap();
        assert_eq!(drain(&mut app), [Event::Committed]);
        candidate.revision += 1;
        assert_eq!(app.current.as_deref(), Some(&candidate));
        assert!(!app.has_pending());
        assert_eq!(behavior.lock().unwrap().commits.len(), 2);
    }
    #[test]
    fn discard_defers_failed_commit_cleanup_and_allows_another_save() {
        let original = VaultSnapshot::new_empty();
        let (mut app, behavior) = start_memory(
            &original,
            RepositoryState {
                cleanup_required: true,
                ..RepositoryState::default()
            },
        );
        app.commit(|| add_group(&original, "放棄的分組")).unwrap();
        assert_eq!(drain(&mut app), [Event::Failed]);
        assert!(app.repository_state.cleanup_required);
        app.discard();
        assert!(!app.has_pending());
        assert!(!app.repository_state.needs_attention());
        assert!(app.error.is_none() && app.warning.is_none());
        assert_eq!(app.current.as_deref(), Some(&original));
        assert_eq!(behavior.lock().unwrap().commits.len(), 1);

        behavior.lock().unwrap().fail_commit = None;
        let mut saved = add_group(&original, "重新新增的分組");
        app.commit(|| saved.clone()).unwrap();
        assert_eq!(drain(&mut app), [Event::Committed]);
        saved.revision += 1;
        assert_eq!(app.current.as_deref(), Some(&saved));
        let behavior = behavior.lock().unwrap();
        assert!(!behavior.state.cleanup_required);
        assert_eq!(behavior.commits.len(), 2);
        assert_eq!(behavior.cleanups, 0);
    }
    #[test]
    fn blocked_failure_survives_discard_and_failed_reload_until_successful_reload() {
        let original = VaultSnapshot::new_empty();
        let (mut app, behavior) = start_memory(
            &original,
            RepositoryState {
                blocked: true,
                ..RepositoryState::default()
            },
        );
        app.commit(|| add_group(&original, "未確認的分組")).unwrap();
        assert_eq!(drain(&mut app), [Event::Failed]);
        app.discard();
        assert!(!app.has_pending());
        assert!(app.error.is_none());
        assert!(app.repository_state.blocked);
        assert!(!app.repository_state.cleanup_required);
        assert!(app.retry_cleanup().is_err());
        assert!(app.commit(|| add_group(&original, "另一組")).is_err());
        behavior.lock().unwrap().fail_open = true;
        app.reload().unwrap();
        assert_eq!(drain(&mut app), [Event::Failed]);
        assert_eq!(app.phase, Phase::Error);
        assert!(app.repository_state.blocked);
        assert!(!app.repository_state.cleanup_required);
        assert_eq!(app.error.as_deref(), Some("injected open failure"));
        app.discard();
        assert!(app.repository_state.needs_attention());
        assert!(app.error.is_some());
        assert_eq!(app.current.as_deref(), Some(&original));
        {
            let mut behavior = behavior.lock().unwrap();
            // Simulate a new repository opened after the external state was repaired.
            behavior.fail_open = false;
            behavior.state.blocked = false;
            behavior.fail_commit = None;
        }
        app.reload().unwrap();
        assert!(matches!(
            drain(&mut app).as_slice(),
            [Event::Loaded(Some(_))]
        ));
        assert_eq!(app.phase, Phase::Ready);
        assert!(!app.repository_state.needs_attention());
        assert!(app.error.is_none());
        assert_eq!(app.current.as_deref(), Some(&original));
        assert_eq!(behavior.lock().unwrap().commits.len(), 1);
        assert_eq!(behavior.lock().unwrap().cleanups, 0);
    }
}

#[cfg(test)]
mod application_restore_tests;
