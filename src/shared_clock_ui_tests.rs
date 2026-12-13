use super::lifecycle_ui_tests::{SaveGate, SaveMode};
use super::*;
use crate::test_support::{add_entry, add_group, sample};
use bnauth_core::clock::{ClockObservation, RuntimeClock};
use bnauth_core::{TimeSyncRecord, VaultSnapshot, clock::SyncSample};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

fn ready(released: bool, failures: usize) -> (GroupUi, SaveGate) {
    let mut ui = GroupUi::new();
    let vault = VaultSnapshot::new_empty();
    ui.use_memory_vault(vault.clone());
    ui.app.dialog = None;
    let gate = SaveGate::default();
    gate.load(&mut ui, Some(vault));
    gate.fail_next(failures);
    if released {
        gate.release();
    }
    (ui, gate)
}
type SyncReply =
    std::sync::mpsc::Sender<Result<SyncSample, bnauth_adapters::time_sync::SyncFailure>>;

impl GroupUi {
    pub(super) fn start_manual_sync(&mut self) -> SyncReply {
        let before = self.app.runtime.sync_requests;
        self.app.begin_time_sync();
        assert_eq!(self.app.runtime.sync_requests, before + 1);
        // Offline builds count the request instead of spawning a network worker.
        let (tx, rx) = std::sync::mpsc::channel();
        self.app.runtime.sync_rx = Some(rx);
        self.app.runtime.sync_manual = true;
        tx
    }
}

fn receive(ui: &mut GroupUi, tx: SyncReply, sample: SyncSample) {
    tx.send(Ok(sample)).unwrap();
    ui.app.poll_runtime(&ui.ctx);
}

#[test]
fn acknowledged_import_starts_auto_sync_at_31_mib_but_not_at_32_mib() {
    use super::lifecycle_ui_tests::interactive_frame;
    for read_only in [false, true] {
        let (mut ui, control) = ready(false, 0);
        ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
        ui.click(ui.point("預覽匯入"));
        ui.click(ui.point("確認"));
        assert!(ui.app.runtime.app.saving);
        // The disk repository returns the new primary's size state only after verification.
        *control.state() = bnauth_app::RepositoryState {
            growth_limited: true,
            read_only,
            ..Default::default()
        };
        control.release();
        wait_runtime(&mut ui);
        assert_eq!(ui.app.model.entries.len(), 1);
        assert_eq!(ui.current().revision, 1);
        assert!(!ui.app.runtime.app.repository_state.allows_growth());
        assert_eq!(ui.app.runtime.sync_requests, usize::from(!read_only));
        interactive_frame(&mut ui, Vec::new());
        assert_eq!(!ui.points(READ_ONLY_UPDATE_NOTICE).is_empty(), read_only);
        assert_eq!(!ui.points("重新讀取").is_empty(), read_only);
        if read_only {
            ui.app.begin_time_sync();
            assert_eq!(ui.app.runtime.sync_requests, 0);
            ui.app.runtime.close_requested = true;
            ui.app.poll_runtime(&ui.ctx);
            assert!(!ui.app.runtime.close_blocked());
        }
        assert_eq!(control.commits(), 1);
    }
}

#[test]
fn restore_at_32_mib_keeps_the_saved_clock_and_drops_a_late_manual_reply() {
    for reply_during_save in [false, true] {
        let (mut ui, control, original, _) = with_saved_clock(false);
        let sender = ui.start_manual_sync();
        let mut source = full_restore_ui_tests::source();
        let restored_clock = sample(250).record;
        source.service_time_sync.battlenet = Some(restored_clock.clone());
        full_restore_ui_tests::load_preview(&mut ui, &source);
        ui.click(ui.point("我已知曉目前資料將被全部取代。"));
        ui.click(ui.point("還原"));
        assert!(ui.app.runtime.app.saving);
        let expected = ui.assert_pending_restore(&original, source);
        if reply_during_save {
            sender.send(Ok(sample(900))).unwrap();
            ui.app.poll_runtime(&ui.ctx);
            assert!(ui.app.runtime.pending_clock_record.is_some());
        }
        *control.state() = bnauth_app::RepositoryState {
            growth_limited: true,
            read_only: true,
            ..Default::default()
        };
        control.release();
        wait_runtime(&mut ui);
        if !reply_during_save {
            assert!(sender.send(Ok(sample(900))).is_err());
        }
        ui.app.poll_runtime(&ui.ctx);
        let runtime = &ui.app.runtime;
        ui.assert_committed(expected);
        assert_eq!(runtime.clock.last_success(), Some(&restored_clock));
        assert_eq!(runtime.sync_requests, 1);
        assert!(runtime.sync_rx.is_none() && runtime.pending_clock_record.is_none());
        assert!(runtime.clock_save_inflight.is_none() && !runtime.app.has_pending());
        assert_eq!(
            ui.app.notifications.visible(Instant::now()),
            ["已還原完整資料庫"]
        );
        ui.app.runtime.close_requested = true;
        ui.app.poll_runtime(&ui.ctx);
        assert!(!ui.app.runtime.close_blocked());
        assert_eq!(control.commits(), 1);
    }
}

#[test]
fn manual_calibration_joins_an_active_automatic_request_and_saves_once() {
    let (mut ui, control) = ready(false, 0);
    let original = ui.current().clone();
    let result = sample(-1234);
    let record = result.record.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    ui.app.runtime.sync_rx = Some(receiver);
    ui.app.runtime.sync_manual = false;
    ui.app.begin_time_sync();
    assert!(ui.app.runtime.sync_manual);
    assert_eq!(ui.app.runtime.sync_requests, 0);
    assert_eq!(ui.app.notifications.visible(Instant::now()), ["正在校時"]);
    sender.send(Ok(result)).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert!(ui.app.runtime.app.saving);
    assert_eq!(ui.app.runtime.clock_save_inflight.as_ref(), Some(&record));
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
    assert!(ui.app.notifications.visible(Instant::now()).is_empty());

    control.release();
    wait_runtime(&mut ui);
    let runtime = &ui.app.runtime;
    let current = runtime.app.current.as_deref().unwrap();
    assert_eq!(current.revision, original.revision + 1);
    assert_eq!(current.service_time_sync.battlenet.as_ref(), Some(&record));
    assert_eq!(runtime.clock.last_success(), Some(&record));
    assert!(runtime.pending_clock_record.is_none() && runtime.clock_save_inflight.is_none());
    let candidates = control.candidates();
    assert_eq!(candidates.len(), 1);
    assert_eq!(
        candidates[0].service_time_sync.battlenet.as_ref(),
        Some(&record)
    );
    assert_eq!(current.groups, original.groups);
    assert_eq!(ui.app.notifications.visible(Instant::now()), ["校時成功"]);
}

#[test]
fn a_failed_clock_save_keeps_the_sample_and_retry_saves_it_without_another_network_round() {
    for (clock_jump, became_read_only) in [(false, false), (true, false), (false, true)] {
        let (mut ui, control) = ready(true, 1);
        let original = ui.current().clone();
        let reply = ui.start_manual_sync();
        // A read-only attribute set after opening causes a failed save, not a
        // successful transition to a primary that has reached its size limit.
        control.state().read_only = became_read_only;
        let fresh = sample(2345);
        let expected = fresh.record.clone();
        receive(&mut ui, reply, fresh);
        wait_runtime(&mut ui);
        assert!(ui.app.runtime.app.has_pending());
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
        assert_eq!(ui.app.runtime.clock_save_inflight.as_ref(), Some(&expected));

        if clock_jump {
            let reading = ClockObservation::at(bnauth_core::now_ms() + 3_600_000, Instant::now());
            ui.app.poll_runtime_with_clock(&ui.ctx, || reading);
            assert_eq!(
                ui.app.runtime.pending_clock_record.as_ref(),
                Some(&expected)
            );
        }

        ui.view = TestView::Saving;
        ui.frame(Vec::new());
        control.state().read_only = false;
        ui.click(ui.point("重試"));
        wait_runtime(&mut ui);
        let runtime = &ui.app.runtime;
        let current = runtime.app.current.as_deref().unwrap();
        assert_eq!(current.revision, original.revision + 1);
        assert_eq!(
            current.service_time_sync.battlenet.as_ref(),
            Some(&expected)
        );
        assert!(runtime.pending_clock_record.is_none() && runtime.clock_save_inflight.is_none());
        assert!(!runtime.app.has_pending() && runtime.sync_rx.is_none());
        assert_eq!(runtime.sync_requests, 1);
        let messages = ui.app.notifications.visible(Instant::now());
        assert_eq!(messages.last(), Some(&"校時成功"));
        if clock_jump {
            assert!(messages.contains(&"E13：時間偏差過大，請重新校時"));
        }
        let candidates = control.candidates();
        assert_eq!(candidates.len(), 2);
        for candidate in candidates.iter() {
            assert_eq!(
                candidate.service_time_sync.battlenet.as_ref(),
                Some(&expected)
            );
        }
    }
}

#[test]
fn discarding_a_failed_clock_write_restores_the_saved_clock_and_does_not_requeue_it() {
    let (mut ui, control, original, old) = with_saved_clock(true);
    let token = ui.app.model.change_token();
    control.fail_next(1);
    let reply = ui.start_manual_sync();
    receive(&mut ui, reply, sample(800));
    wait_runtime(&mut ui);
    assert!(ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.runtime.clock.offset_ms(), Some(800));
    ui.view = TestView::Saving;
    ui.frame(Vec::new());
    ui.discard_unchanged(&original);
    let calculations = ui.app.otp_cache.calculations;
    assert_eq!(ui.app.model.change_token(), token);
    assert_eq!(ui.app.runtime.clock.last_success(), Some(&old));
    assert_eq!(ui.app.runtime.clock.offset_ms(), Some(old.offset_ms));
    assert!(
        ui.app.runtime.pending_clock_record.is_none()
            && ui.app.runtime.clock_save_inflight.is_none()
    );
    assert_eq!(control.commits(), 1);
    let entry = &ui.app.model.entries[0].record;
    let next_step = IMPORT_TEST_TIME + 30_000;
    assert_eq!(
        ui.app.otp_cache.code(entry, next_step),
        bnauth_core::totp(&entry.secret, next_step).unwrap()
    );
    assert_eq!(ui.app.otp_cache.calculations, calculations + 1);
}

#[test]
fn discarding_failed_user_data_keeps_the_independent_successful_calibration_for_saving() {
    let (mut ui, control) = ready(false, 1);
    let original = ui.current().clone();
    let reply = ui.start_manual_sync();
    ui.submit_group("將捨棄的分組");
    let fresh = sample(123);
    let record = fresh.record.clone();
    receive(&mut ui, reply, fresh);
    control.release();
    wait_runtime(&mut ui);
    assert!(ui.app.runtime.app.has_pending() && ui.app.runtime.clock_save_inflight.is_none());
    ui.view = TestView::Saving;
    ui.frame(Vec::new());
    ui.click(ui.point("放棄"));
    wait_runtime(&mut ui);
    assert!(ui.app.runtime.pending_save.is_none());
    let current = ui.current();
    assert_eq!(current.groups, original.groups);
    assert_eq!(current.authenticators, original.authenticators);
    assert_eq!(current.service_time_sync.battlenet.as_ref(), Some(&record));
    assert_eq!(current.revision, original.revision + 1);
    assert_eq!(control.commits(), 2);
}

#[test]
fn retry_or_discard_after_a_manual_import_and_clock_save_fails() {
    for (discard, clock_jump) in [(false, false), (true, false), (false, true)] {
        let (mut ui, control) = ready(true, 1);
        let original = ui.current().clone();
        let reply = ui.start_manual_sync();
        ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
        ui.click(ui.point("預覽匯入"));

        let fresh = sample(150);
        let record = fresh.record.clone();
        receive(&mut ui, reply, fresh);
        assert!(control.candidates().is_empty());

        ui.click(ui.point("確認"));
        wait_runtime(&mut ui);
        assert!(ui.app.runtime.app.has_pending());
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
        assert!(ui.app.model.entries.is_empty());

        if clock_jump {
            let reading = ClockObservation::at(bnauth_core::now_ms() + 3_600_000, Instant::now());
            ui.app.poll_runtime_with_clock(&ui.ctx, || reading);
            assert_eq!(ui.app.runtime.clock.last_success(), Some(&record));
        }
        ui.view = TestView::Saving;
        ui.frame(Vec::new());
        let button = if discard { "放棄" } else { "重試" };
        ui.click(ui.point(button));
        wait_runtime(&mut ui);

        let expected_count = usize::from(!discard);
        let current = ui.current();
        assert_eq!(current.revision, original.revision + 1);
        assert_eq!(current.authenticators.len(), expected_count);
        assert_eq!(ui.app.model.entries.len(), expected_count);
        assert_eq!(current.service_time_sync.battlenet.as_ref(), Some(&record));
        assert_eq!(ui.app.runtime.sync_requests, 1);
        let candidates = control.candidates();
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].authenticators.len(), 1);
        assert_eq!(
            candidates[0].service_time_sync.battlenet.as_ref(),
            Some(&record)
        );
        assert_eq!(candidates[1].authenticators.len(), expected_count);
        assert_eq!(
            candidates[1].service_time_sync.battlenet.as_ref(),
            Some(&record)
        );
    }
}

#[test]
fn retry_saves_a_recovered_authenticator_with_a_late_clock_result() {
    let (mut ui, control) = ready(true, 1);
    let original = ui.current().clone();
    let reply = ui.start_manual_sync();

    ui.open(Dialog::Import(Box::new(import_draft(ui.app.group))));
    ui.click(ui.point("預覽匯入"));
    assert!(control.candidates().is_empty());
    ui.click(ui.point("確認"));
    wait_runtime(&mut ui);
    assert!(ui.app.runtime.app.has_pending());
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));

    let fresh = sample(150);
    let record = fresh.record.clone();
    receive(&mut ui, reply, fresh);
    assert_eq!(ui.app.runtime.pending_clock_record.as_ref(), Some(&record));
    assert_eq!(control.commits(), 1);

    ui.view = TestView::Saving;
    ui.frame(Vec::new());
    ui.click(ui.point("重試"));
    wait_runtime(&mut ui);

    let current = ui.current();
    let candidates = control.candidates();
    assert_eq!(current.revision, original.revision + 1);
    assert_eq!(candidates.len(), 2);
    assert!(candidates[0].service_time_sync.battlenet.is_none());
    assert_eq!(
        candidates[1].service_time_sync.battlenet.as_ref(),
        Some(&record)
    );
    assert_eq!(current.service_time_sync.battlenet.as_ref(), Some(&record));
    assert_eq!(current.authenticators.len(), 1);
    assert_eq!(current.authenticators, candidates[0].authenticators);
    assert_eq!(ui.app.model.entries.len(), 1);
    assert!(ui.app.runtime.pending_clock_record.is_none());
    assert_eq!(ui.app.runtime.sync_requests, 1);
}

#[test]
fn a_failed_explicit_reload_cancels_clock_work_and_late_replies_cannot_block_closing() {
    use super::lifecycle_ui_tests::{click_label, interactive_frame};

    for reply_before_reload in [false, true] {
        let mut ui = GroupUi::new();
        ui.use_memory_vault(VaultSnapshot::new_empty());
        ui.app.dialog = None;
        let control = SaveGate::default();
        let original = ui.current().clone();
        let opens = Arc::new(AtomicUsize::new(0));
        let worker_opens = opens.clone();
        let worker_vault = original.clone();
        ui.app.runtime.app = control.start(SaveMode::Unverified, move || {
            if worker_opens.fetch_add(1, Ordering::SeqCst) > 0 {
                return Err("人工重新讀取失敗".into());
            }
            Ok(Some(worker_vault.clone()))
        });
        wait_runtime(&mut ui);

        // A manual calibration is still running when an independent user edit
        // fails to save. Its reply may arrive before or after explicit reload.
        let sender = ui.start_manual_sync();
        ui.submit_group("尚未保存的使用者分組");
        wait_runtime(&mut ui);
        assert!(ui.app.runtime.app.has_pending());
        assert!(ui.app.runtime.clock_save_inflight.is_none());
        if reply_before_reload {
            sender.send(Ok(sample(700))).unwrap();
            ui.app.poll_runtime(&ui.ctx);
            assert!(ui.app.runtime.pending_clock_record.is_some());
        }
        interactive_frame(&mut ui, Vec::new());
        click_label(&mut ui, "放棄");
        assert!(!ui.app.runtime.app.has_pending());
        assert_eq!(opens.load(Ordering::SeqCst), 1);
        assert!(!ui.points("根據名稱或別名查找").is_empty());
        click_label(&mut ui, "重新讀取");
        wait_runtime(&mut ui);
        assert_eq!(opens.load(Ordering::SeqCst), 2);
        assert_eq!(ui.app.runtime.app.phase, bnauth_app::Phase::Error);
        assert_eq!(
            ui.app.runtime.app.error.as_deref(),
            Some("人工重新讀取失敗")
        );
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
        assert!(!ui.app.runtime.app.has_pending());
        assert!(ui.app.runtime.app.repository_state.blocked);
        assert!(ui.app.runtime.sync_rx.is_none());
        assert!(ui.app.runtime.pending_clock_record.is_none());
        assert!(ui.app.runtime.clock_save_inflight.is_none());
        assert!(
            !ui.app.runtime.sync_manual
                && !ui.app.runtime.pending_clock_manual
                && !ui.app.runtime.clock_save_manual
        );
        if !reply_before_reload {
            assert!(
                sender.send(Ok(sample(900))).is_err(),
                "a late pre-reload result must have no receiver in the failed session"
            );
        }
        ui.app.runtime.close_requested = true;
        ui.app.poll_runtime(&ui.ctx);
        assert!(!ui.app.runtime.close_blocked());
        assert_eq!(control.commits(), 1);
    }
}

fn with_saved_clock(released: bool) -> (GroupUi, SaveGate, VaultSnapshot, TimeSyncRecord) {
    let (mut ui, control) = ready(released, 0);
    let old_record = sample(-350).record;
    let mut saved = ui.current().clone();
    add_entry(
        &mut saved,
        0,
        "原有驗證器",
        "",
        "3132333435363738393031323334353637383930",
    );
    saved.service_time_sync.battlenet = Some(old_record.clone());
    add_group(&mut saved, "原有分組");
    control.load(&mut ui, Some(saved.clone()));
    assert_eq!(ui.app.runtime.clock.offset_ms(), Some(old_record.offset_ms));
    (ui, control, saved, old_record)
}

#[test]
fn clock_ack_keeps_the_projection_and_cache_while_rebasing_later_edits() {
    let (mut ui, control, original, _) = with_saved_clock(true);
    let entry_id = ui.app.model.entries[0].record.id;
    let token = ui.app.model.change_token();
    let cached = ui.first_code();

    let reply = ui.start_manual_sync();
    let fresh = sample(350);
    let record = fresh.record.clone();
    receive(&mut ui, reply, fresh);
    wait_runtime(&mut ui);
    let saved = ui.saved_vault();
    assert_eq!(saved.revision, original.revision + 1);
    assert_eq!(saved.service_time_sync.battlenet.as_ref(), Some(&record));
    assert!(std::ptr::eq(&*saved.groups, &*original.groups));
    assert!(std::ptr::eq(
        &*saved.authenticators,
        &*original.authenticators
    ));
    assert!(std::ptr::eq(
        &*saved.group_memberships,
        &*original.group_memberships
    ));
    assert_eq!(ui.app.model.change_token(), token);
    assert_eq!(ui.first_code(), cached);

    let reply = ui.start_manual_sync();
    ui.app.edit(&ui.ctx, Some(entry_id));
    let latest = sample(800);
    let latest_record = latest.record.clone();
    receive(&mut ui, reply, latest);
    assert!(!ui.app.runtime.app.saving);
    assert_eq!(control.commits(), 1);

    let Some(Dialog::Edit {
        fields: EntryFields { name, .. },
        ..
    }) = ui.app.dialog.as_mut()
    else {
        unreachable!()
    };
    *name = "修改名稱".into();
    ui.advance(3);
    ui.click(ui.point("套用"));
    assert_eq!(ui.app.model.change_token(), token);
    wait_runtime(&mut ui);
    let candidates = control.candidates();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[1].revision, original.revision + 1);
    assert_eq!(
        candidates[1].service_time_sync.battlenet.as_ref(),
        Some(&latest_record)
    );
    let saved = ui.saved_vault();
    assert_eq!(saved.revision, original.revision + 2);
    assert_eq!(
        saved.service_time_sync.battlenet.as_ref(),
        Some(&latest_record)
    );
    assert!(ui.app.runtime.pending_clock_record.is_none());
    assert_eq!(ui.app.runtime.sync_requests, 2);
    let saved_entry = &saved.authenticators[0];
    assert_eq!(saved_entry.name, "修改名稱");
    let live_entry = &ui.app.model.entries[0].record;
    assert_eq!(live_entry, saved_entry);
    assert_eq!(ui.first_code(), cached);
    assert_eq!(ui.app.model.change_token(), token + 1);
}

#[test]
fn a_system_time_change_keeps_the_saved_offset_and_does_not_start_a_save_or_sync() {
    let (mut ui, control, original, saved) = with_saved_clock(true);
    let now = Instant::now();
    let wall = bnauth_core::now_ms();
    for (elapsed, adjustment, expect_warning) in [
        (0, 60_000, true),
        (30_000, 60_000, false),
        (30_001, 60_000, false),
        (31_000, 0, true),
        (61_000, 0, false),
    ] {
        let instant = now + Duration::from_millis(elapsed as u64);
        let changed_wall = wall + elapsed + adjustment;
        let reading = ClockObservation::at(changed_wall, instant);
        ui.app.poll_runtime_with_clock(&ui.ctx, || reading);
        assert_eq!(ui.app.runtime.frame_time, changed_wall + saved.offset_ms);
        assert_eq!(ui.app.runtime.clock.last_success(), Some(&saved));
        let messages = ui.app.notifications.visible(instant);
        if expect_warning {
            assert_eq!(messages, ["E13：時間偏差過大，請重新校時"]);
        } else {
            assert!(messages.is_empty());
        }
    }
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
    assert!(ui.app.runtime.pending_clock_record.is_none());
    assert_eq!(ui.app.runtime.sync_requests, 0);
    assert!(control.candidates().is_empty());
    assert!(!ui.app.runtime.close_blocked());
}

#[test]
fn full_restore_confirmation_replaces_only_invalid_source_calibration() {
    for (invalid_backup, pending_calibration, reply_after_restore) in [
        (false, false, None),
        (true, false, None),
        (true, true, None),
        (true, false, Some(false)),
        (true, false, Some(true)),
    ] {
        let (mut ui, control, original, saved) = with_saved_clock(reply_after_restore.is_none());
        let mut source = full_restore_ui_tests::source();
        let server_time = bnauth_core::now_ms();
        let old_wall = if invalid_backup {
            // This backup was calibrated on a PC whose calendar was 100 years ahead.
            server_time + 100 * 365 * 86_400_000_i64
        } else {
            server_time - 250
        };
        let at = Instant::now();
        source.service_time_sync.battlenet = Some(
            bnauth_core::clock::validate_sample(server_time, old_wall, old_wall, at, at)
                .unwrap()
                .record,
        );
        let pending_reply = pending_calibration.then(|| ui.start_manual_sync());
        let manual_reply =
            reply_after_restore.map(|after_restore| (ui.start_manual_sync(), after_restore));
        full_restore_ui_tests::load_preview(&mut ui, &source);
        ui.click(ui.point("我已知曉目前資料將被全部取代。"));
        let mut expected = source;
        if invalid_backup {
            let replacement = if let Some(reply) = pending_reply {
                let fresh = sample(750);
                let record = fresh.record.clone();
                receive(&mut ui, reply, fresh);
                assert_eq!(ui.app.runtime.pending_clock_record.as_ref(), Some(&record));
                record
            } else {
                saved
            };
            expected.service_time_sync.battlenet = Some(replacement);
        }
        let now = Instant::now();
        ui.click(ui.point("還原"));
        assert!(ui.app.dialog.is_none());
        let expected = ui.assert_pending_restore(&original, expected);
        let late_record = manual_reply.map(|(sender, after_restore)| {
            if after_restore {
                control.release();
                wait_runtime(&mut ui);
                assert!(ui.app.runtime.pending_save.is_none());
                assert_eq!(control.commits(), 1);
                assert_eq!(
                    ui.app.notifications.visible(now),
                    ["正在校時", "已還原完整資料庫"]
                );
            }

            let fresh = sample(900);
            let record = fresh.record.clone();
            sender
                .send(Ok(fresh))
                .expect("restore keeps the manual receiver");
            ui.app.poll_runtime(&ui.ctx);
            if !after_restore {
                assert!(ui.app.runtime.app.saving);
                assert_eq!(ui.app.runtime.app.pending_snapshot(), Some(&expected));
                assert_eq!(ui.app.runtime.pending_clock_record.as_ref(), Some(&record));
                control.release();
            }
            record
        });
        wait_runtime(&mut ui);
        let messages = ui.app.notifications.visible(now);
        if pending_calibration || late_record.is_some() {
            assert_eq!(messages, ["已還原完整資料庫", "校時成功"]);
        } else {
            assert_eq!(messages, ["已還原完整資料庫"]);
        }

        let mut final_candidate = expected.clone();
        if let Some(record) = &late_record {
            final_candidate.revision += 1;
            final_candidate.service_time_sync.battlenet = Some(record.clone());
        }
        let expected_offset = final_candidate
            .service_time_sync
            .battlenet
            .as_ref()
            .map(|record| record.offset_ms);
        ui.assert_committed(final_candidate.clone());
        assert!(!ui.app.runtime.close_blocked());
        assert_eq!(ui.app.runtime.clock.offset_ms(), expected_offset);
        assert_eq!(
            ui.app.runtime.sync_requests,
            usize::from(pending_calibration || late_record.is_some())
        );
        for _ in 0..3 {
            ui.app.poll_runtime(&ui.ctx);
        }
        let candidates = control.candidates();
        if late_record.is_some() {
            assert_eq!(candidates.as_slice(), &[expected, final_candidate]);
        } else {
            assert_eq!(candidates.as_slice(), &[expected]);
        }
    }
}

#[test]
fn reload_and_full_restore_apply_their_saved_offset_after_a_system_time_change() {
    for restore in [false, true] {
        let (mut ui, control, original, saved) = with_saved_clock(true);
        let mut source = original.clone();
        let replacement = sample(925).record;
        source.service_time_sync.battlenet = Some(replacement.clone());
        source.groups[1].name = "來源組名與順序須完整保留".into();
        if restore {
            full_restore_ui_tests::load_preview(&mut ui, &source);
            ui.click(ui.point("我已知曉目前資料將被全部取代。"));
            ui.click(ui.point("還原"));
        } else {
            let loaded = Arc::new(Mutex::new(original.clone()));
            let worker_loaded = loaded.clone();
            ui.app.runtime.app = control.start(SaveMode::Normal, move || {
                Ok(Some(worker_loaded.lock().unwrap().clone()))
            });
            wait_runtime(&mut ui);
            *loaded.lock().unwrap() = source.clone();
            ui.app.reload_with_clock_cancel().unwrap();
        }

        let instant = Instant::now();
        let corrected_wall = bnauth_core::now_ms();
        ui.app.runtime.clock = RuntimeClock::from_saved_observation(
            Some(&saved),
            ClockObservation::at(corrected_wall + 3_600_000, instant),
        )
        .unwrap();
        let reading =
            ClockObservation::at(corrected_wall + 1_000, instant + Duration::from_secs(1));
        let cache_clears = ui.app.otp_cache.clears;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.app.poll_runtime_with_clock(&ui.ctx, || reading);
            if ui.app.runtime.app.phase == bnauth_app::Phase::Ready && !ui.app.runtime.app.saving {
                break;
            }
            assert!(Instant::now() < deadline, "ACK did not arrive");
            std::thread::yield_now();
        }
        assert_eq!(ui.app.otp_cache.clears, cache_clears + 1);
        let runtime = &ui.app.runtime;
        assert_eq!(
            runtime.app.current.as_deref().unwrap().groups,
            source.groups
        );
        assert_eq!(
            runtime.app.current.as_deref().unwrap().authenticators,
            source.authenticators
        );
        assert_eq!(runtime.clock.last_success(), Some(&replacement));
        assert_eq!(
            runtime.frame_time,
            corrected_wall + 1_000 + replacement.offset_ms
        );
        assert_eq!(control.commits(), usize::from(restore));
        assert_eq!(runtime.sync_requests, 0);
    }
}
