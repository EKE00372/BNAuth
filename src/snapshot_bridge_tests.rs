//! The GUI uses the stored UUIDs even when rows move between physical slots.
use super::*;
use bnauth_core::{TIME_SOURCE, TimeSyncRecord};

const T: i64 = 1_700_000_000_000;

fn fixture() -> VaultSnapshot {
    let mut vault = VaultSnapshot::new_empty();
    for name in ["A", "B"] {
        crate::test_support::add_group(&mut vault, name);
    }
    // Deliberately interleave groups in the persisted array. sort_order is authoritative.
    for (name, group_index, key) in [
        ("A first", 1, "02"),
        ("B first", 2, "01"),
        ("A second", 1, "03"),
    ] {
        crate::test_support::add_entry(
            &mut vault,
            group_index,
            name,
            "  備註\nПривет\t한글  ",
            &key.repeat(20),
        );
    }
    vault.revision = 42;
    let sample = TimeSyncRecord {
        source: TIME_SOURCE.into(),
        server_time_ms: T,
        local_wall_ms_at_sample: T - 5,
        offset_ms: 5,
        rtt_ms: 20,
    };
    vault.service_time_sync.battlenet = Some(sample);
    let entry = &mut vault.authenticators[0];
    entry.alias = "跨組-A1".into();
    entry.serial = Some("US123456789012".into());
    entry.restore_code = Some("AbCd123456".into());
    // The membership table may be in a different physical order from both
    // the authenticator table and each group's visible order.
    vault.group_memberships.swap(0, 2);
    vault.validate().unwrap();
    vault
}

#[test]
fn bridge_local_edits_only_change_requested_display_membership_and_order_fields() {
    let original = fixture();
    let mut view = VaultModel::from_snapshot(&original);
    let a = original.groups[1].id;
    let b = original.groups[2].id;
    let moving = original.authenticators[0].id;
    let b_first = original.authenticators[1].id;
    view.update_entry(moving, "改名 Привет", "  新說明  ")
        .unwrap();
    view.move_entries(&[moving], b).unwrap();
    view.reorder_entry(moving, Some(b_first)).unwrap();
    view.rename_group(a, "遊戲").unwrap();
    view.move_group(b, -1).unwrap();
    let saved = view.snapshot();
    assert_eq!(saved.vault_id, original.vault_id);
    assert_eq!(
        saved.revision, original.revision,
        "Repository owns revision advancement"
    );
    assert_eq!(saved.service_time_sync, original.service_time_sync);
    let mut expected = original.authenticators.clone();
    expected[0].name = "改名 Привет".into();
    expected[0].description = "  新說明  ".into();
    assert_eq!(saved.authenticators, expected);
    assert_eq!(saved.groups[1].id, original.groups[2].id);
    assert_eq!(saved.groups[2].name, "遊戲");
    let link = saved
        .group_memberships
        .iter()
        .find(|link| link.authenticator_id == moving)
        .unwrap();
    assert_eq!(link.sort_order, 0);
    assert_eq!(link.group_id, b);
    assert_eq!(view.filtered(b, "", false), [moving, b_first]);
    saved.validate().unwrap();
    let reopened = VaultModel::from_snapshot(&saved);
    assert_eq!(reopened.snapshot(), saved);
}

#[test]
fn applying_committed_snapshots_keeps_uuids_resolvable_after_reordering() {
    let original = fixture();
    let mut view = VaultModel::from_snapshot(&original);
    let mut acknowledged = original.clone();
    acknowledged.revision += 1;
    acknowledged.groups.swap(1, 2);
    for (index, group) in acknowledged.groups.iter_mut().enumerate() {
        group.sort_order = index as u32;
    }
    acknowledged.group_memberships.swap(0, 1);
    acknowledged.group_memberships.swap(1, 2);
    acknowledged.group_memberships.push(GroupMembership {
        group_id: acknowledged.groups[1].id,
        authenticator_id: acknowledged.authenticators[0].id,
        sort_order: 1,
    });
    acknowledged.authenticators.swap(0, 2);
    acknowledged.authenticators[0].name = "已保存改名".into();
    acknowledged.validate().unwrap();
    view.apply_snapshot(&acknowledged);
    for group in original.groups.iter() {
        assert_eq!(view.group_name(group.id), Some(group.name.as_str()));
    }
    for (slot, record) in acknowledged.authenticators.iter().enumerate() {
        assert_eq!(view.entry_slot(record.id), slot);
        assert_eq!(&view.entry(record.id).unwrap().record, record);
    }
    assert_eq!(view.snapshot(), acknowledged);
}

#[test]
fn moving_all_entries_out_then_deleting_the_empty_group_preserves_every_record_on_reopen() {
    let original = fixture();
    let mut view = VaultModel::from_snapshot(&original);
    let a = original.groups[1].id;
    let b_first = original.authenticators[1].id;
    assert_eq!(view.move_entries(&[b_first], a).unwrap(), 1);
    let selected = view.filtered(a, "", false);
    assert_eq!(
        view.move_entries(&selected, view.default_group()).unwrap(),
        3
    );
    view.delete_group(a).unwrap();

    let saved = view.snapshot();
    saved.validate().unwrap();
    assert_eq!(saved.authenticators.len(), original.authenticators.len());
    assert!(!saved.groups.iter().any(|group| group.id == a));
    let mut expected = original.clone();
    expected.groups.retain(|group| group.id != a);
    for (index, group) in expected.groups.iter_mut().enumerate() {
        group.sort_order = index as u32;
    }
    let display_order = ["A first", "A second", "B first"];
    for membership in expected.group_memberships.iter_mut() {
        let entry = original
            .authenticators
            .iter()
            .find(|entry| entry.id == membership.authenticator_id)
            .unwrap();
        membership.group_id = original.groups[0].id;
        membership.sort_order = display_order
            .iter()
            .position(|name| *name == entry.name)
            .unwrap() as u32;
    }
    assert_eq!(saved, expected);
    let reopened = VaultModel::from_snapshot(&saved);
    assert_eq!(reopened.snapshot(), saved);
}

#[test]
fn deletion_and_removal_preserve_each_groups_order_with_interleaved_links() {
    let mut view = VaultModel::from_snapshot(&fixture());
    let a = view.groups[1].id;
    let b = view.groups[2].id;
    let first = view.entries[0].record.id;
    let other = view.entries[1].record.id;
    let shared = view.entries[2].record.id;
    view.copy_entry_at(view.entry_slot(shared), b).unwrap();
    let before = view.snapshot();
    let reordered = view
        .reorder_entry_at(&before, view.entry_slot(shared), b, 0)
        .unwrap()
        .unwrap();
    assert_eq!(view.snapshot(), before);
    reordered.validate().unwrap();
    view.apply_snapshot(&reordered);
    assert_eq!(reordered, view.snapshot());
    assert_eq!(view.filtered(a, "", false), [first, shared]);
    assert_eq!(view.filtered(b, "", false), [shared, other]);
    assert_eq!(view.filtered(a, "", true), [first, shared, other]);

    let saved = view.snapshot_for_deletion(&reordered, &[first]);
    saved.validate().unwrap();
    view.apply_snapshot(&saved);
    assert_eq!(view.snapshot(), saved);
    assert!(!view.alias_in_use("跨組-A1", None));
    assert_eq!(view.filtered(a, "", false), [shared]);
    assert_eq!(view.filtered(b, "", false), [shared, other]);
    let slot = view.entry_slot(shared);
    assert_eq!(saved.authenticators[slot].id, shared);
    let unlinked = view.snapshot_for_removal(&saved, slot, b);
    unlinked.validate().unwrap();
    view.apply_snapshot(&unlinked);
    assert_eq!(view.snapshot(), unlinked);
    assert_eq!(view.filtered(b, "", false), [other]);
    let reopened = VaultModel::from_snapshot(&unlinked);
    assert_eq!(reopened.snapshot(), unlinked);
    assert_eq!(reopened.group_count(reopened.groups[1].id), 1);
    assert_eq!(reopened.group_count(reopened.groups[2].id), 1);
}
