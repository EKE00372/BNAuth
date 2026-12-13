use super::*;
use crate::tests::{add_group, backup_vault};
use crate::{GroupMembership, Secret};

fn source() -> VaultSnapshot {
    let mut vault = backup_vault(" 原分組 二 ", " 備註\r\n中文 & <原文>\t ");
    add_group(&mut vault, "原分組 一");
    add_group(&mut vault, "空分組");
    for (index, record) in vault.authenticators.iter_mut().enumerate() {
        record.alias = format!("分身{index}");
    }
    vault.authenticators.reverse();
    vault.validate().unwrap();
    vault
}

#[test]
fn first_restore_preserves_every_group_record_field_and_original_order_without_mutation() {
    let mut source = source();
    source.group_memberships.push(GroupMembership {
        group_id: source.groups[2].id,
        authenticator_id: source.authenticators[0].id,
        sort_order: 0,
    });
    let original = source.clone();
    let preview = prepare_full_restore(None, &source).unwrap();
    assert_eq!(preview.base, None);
    assert_eq!(preview.index.group_members[&source.groups[1].id].len(), 3);
    assert_eq!(preview.index.group_members[&source.groups[2].id].len(), 1);
    assert_eq!(preview.index.group_members[&source.groups[3].id].len(), 0);
    assert_ne!(preview.candidate.vault_id, source.vault_id);
    assert_eq!(preview.candidate.revision, 0);
    assert_eq!(preview.candidate.groups, source.groups);
    assert_eq!(preview.candidate.authenticators, source.authenticators);
    assert_eq!(
        preview.candidate.group_memberships,
        source.group_memberships
    );
    assert_eq!(
        preview.candidate.service_time_sync,
        source.service_time_sync
    );
    assert_eq!(source, original);
}

#[test]
fn replacement_keeps_target_container_identity() {
    let source = source();
    let mut target = source.clone();
    target.vault_id = Uuid::new_v4();
    target.revision = 88;
    target.groups[1].name = "目標組名".into();
    target.groups[3].name = "目標空組".into();
    let original = target.clone();
    let preview = prepare_full_restore(Some(&target), &source).unwrap();
    assert_eq!(preview.base, Some((target.vault_id, 88)));
    assert_eq!(preview.candidate.vault_id, target.vault_id);
    assert_eq!(preview.candidate.revision, 88);
    assert_eq!(preview.candidate.groups, source.groups);
    assert_eq!(preview.candidate.authenticators, source.authenticators);
    assert_eq!(
        preview.candidate.group_memberships,
        source.group_memberships
    );
    assert_eq!(target, original);
}

#[test]
fn restore_keeps_all_records_and_empty_groups() {
    let mut source = source();
    for index in source.groups.len()..50 {
        add_group(&mut source, format!(" 原始分組 {index} "));
    }
    let template = source.authenticators[0].clone();
    source.authenticators.clear();
    source.group_memberships.clear();
    for index in 0..1_000 {
        let mut record = template.clone();
        record.id = Uuid::new_v4();
        record.alias.clear();
        let group = source.groups[index / 100].id;
        record.name = format!("原始標題 {index}");
        let mut seed = [0; 20];
        seed[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
        record.secret = Secret::from_bytes(seed);
        source.append_authenticator(record, group, (index % 100) as u32);
    }
    source.authenticators.reverse();
    source.validate().unwrap();
    let preview = prepare_full_restore(None, &source).unwrap();
    assert_eq!(preview.candidate.groups.len(), 50);
    assert_eq!(preview.candidate.authenticators.len(), 1_000);
    assert_eq!(preview.candidate.groups, source.groups);
    assert_eq!(preview.candidate.authenticators, source.authenticators);
    assert_eq!(
        preview.candidate.group_memberships,
        source.group_memberships
    );
}
