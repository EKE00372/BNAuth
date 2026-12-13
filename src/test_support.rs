//! In-memory runtime used by UI tests; all records follow the production snapshot format.
use bnauth_core::{Authenticator, Uuid, VaultSnapshot, parse_manual, prepare_import};
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, Vec2};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

pub fn key_event(key: egui::Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    }
}

pub fn pointer_button(
    pos: Pos2,
    button: PointerButton,
    pressed: bool,
    modifiers: Modifiers,
) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    }
}

pub fn click_events(pos: Pos2, button: PointerButton, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        pointer_button(pos, button, pressed, Modifiers::NONE),
    ]
}

pub fn wheel_events(pos: Pos2, delta: f32) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, delta),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        },
    ]
}

pub fn sample(offset: i64) -> bnauth_core::clock::SyncSample {
    let instant = Instant::now();
    let wall = bnauth_core::now_ms();
    bnauth_core::clock::validate_sample(wall + offset, wall, wall, instant, instant).unwrap()
}

pub fn add_group(vault: &mut VaultSnapshot, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    let sort_order = vault.groups.len() as u32;
    vault.groups.push(bnauth_core::Group {
        id,
        name: name.into(),
        sort_order,
        is_ungrouped: false,
    });
    id
}

pub fn record(name: &str, description: &str, secret_hex: &str) -> Authenticator {
    credential_record(name, description, secret_hex, "", "")
}

pub fn add_sample(vault: &mut VaultSnapshot, group: usize, name: &str, note: &str) -> Uuid {
    let key = format!("{:040x}", Uuid::new_v4().as_u128());
    add_entry(vault, group, name, note, &key)
}

pub fn add_entry(
    vault: &mut VaultSnapshot,
    group: usize,
    name: &str,
    description: &str,
    secret_hex: &str,
) -> Uuid {
    let material = parse_manual(secret_hex, "", "").unwrap();
    let entry = prepare_import(vault, name, description, vault.groups[group].id, material).unwrap();
    *vault = entry.candidate(vault).unwrap();
    vault.authenticators.last().unwrap().id
}

pub fn credential_record(
    name: &str,
    note: &str,
    secret: &str,
    serial: &str,
    restore: &str,
) -> Authenticator {
    let empty = VaultSnapshot::new_empty();
    let material = parse_manual(secret, serial, restore).unwrap();
    prepare_import(&empty, name, note, empty.groups[0].id, material)
        .unwrap()
        .record()
}

pub fn with_credentials(
    name: &str,
    note: &str,
    secret: &str,
    serial: &str,
    restore: &str,
) -> VaultSnapshot {
    let mut vault = VaultSnapshot::new_empty();
    let entry = credential_record(name, note, secret, serial, restore);
    vault.append_authenticator(entry, vault.groups[0].id, 0);
    vault
}

pub fn saved_snapshot(
    candidate: &bnauth_core::VaultSnapshot,
) -> Result<bnauth_app::CommitOutcome, String> {
    candidate.validate()?;
    let mut snapshot = candidate.clone();
    snapshot.revision += 1;
    Ok(bnauth_app::CommitOutcome {
        snapshot,
        warning: None,
    })
}

struct DialogMemoryRepository(Arc<AtomicUsize>);

impl bnauth_app::Repository for DialogMemoryRepository {
    fn commit(
        &mut self,
        candidate: &bnauth_core::VaultSnapshot,
    ) -> Result<bnauth_app::CommitOutcome, String> {
        self.0.fetch_add(1, Ordering::Relaxed);
        saved_snapshot(candidate)
    }

    fn retry_cleanup(&mut self) -> Result<(), String> {
        Ok(())
    }
}

pub fn drain_memory_app(app: &mut bnauth_app::Application) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.poll();
        if app.phase != bnauth_app::Phase::Loading && !app.saving {
            assert!(app.error.is_none(), "{:?}", app.error);
            return;
        }
        assert!(
            Instant::now() < deadline,
            "memory repository did not finish"
        );
        std::thread::yield_now();
    }
}

pub fn runtime(vault: bnauth_core::VaultSnapshot, frame_time: i64) -> crate::runtime::RuntimeState {
    counted_runtime(vault, frame_time).0
}

pub fn counted_runtime(
    vault: VaultSnapshot,
    frame_time: i64,
) -> (crate::runtime::RuntimeState, Arc<AtomicUsize>) {
    vault.validate().unwrap();
    let commits = Arc::new(AtomicUsize::new(0));
    let counter = commits.clone();
    let mut app = bnauth_app::Application::start(Box::new(move || {
        Ok((
            Box::new(DialogMemoryRepository(counter.clone())),
            Some(vault.clone()),
        ))
    }));
    drain_memory_app(&mut app);
    let runtime = crate::runtime::RuntimeState {
        ui_ctx: Default::default(),
        app,
        add_check: None,
        recovery_dispatch: None,
        bind_dispatch: None,
        path: Default::default(),
        clock: bnauth_core::clock::RuntimeClock::new(),
        frame_time,
        sync_rx: None,
        sync_manual: false,
        sync_requests: 0,
        export_job: None,
        export_cleanup: Default::default(),
        group_import_rx: None,
        full_restore_rx: None,
        pending_save: None,
        pending_clock_record: None,
        clock_save_inflight: None,
        pending_clock_manual: false,
        clock_save_manual: false,
        close_requested: false,
        clock_notices: Default::default(),
    };
    (runtime, commits)
}
