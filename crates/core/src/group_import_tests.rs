use super::*;
use crate::tests::{add_group, backup_vault};
use crate::{Authenticator, Secret};

fn source() -> VaultSnapshot {
    let mut vault = backup_vault("來源分組", " 備註\r\n原文 ");
    for (index, record) in vault.authenticators.iter_mut().enumerate() {
        record.serial = Some(format!("US1234567890{index:02}"));
    }
    // The export must follow sort_order even when both tables run backwards.
    vault.authenticators.reverse();
    vault.group_memberships.reverse();
    vault.export_group(vault.groups[1].id).unwrap()
}

fn group_records(snapshot: &VaultSnapshot, group: Uuid) -> Vec<Authenticator> {
    let index = snapshot.checked_index(false).unwrap();
    index.group_members[&group]
        .iter()
        .map(|&slot| snapshot.authenticators[slot].clone())
        .collect()
}

fn add_local(target: &mut VaultSnapshot, record: Authenticator) {
    let group = target.groups.last().unwrap().id;
    target.append_authenticator(record, group, target.authenticators.len() as u32);
}

#[test]
fn fresh_import_preserves_group_records_ids_full_metadata_and_source_order() {
    let source = source();
    let original_source = source.clone();
    let target = VaultSnapshot::new_empty();
    let original_target = target.clone();
    let preview = prepare_group_import(&target, &source).unwrap();
    let group_id = preview.group_id;
    assert_ne!(group_id, source.groups[0].id);
    assert_eq!(preview.group_name(), source.groups[0].name);
    assert_eq!(preview.source_count, 3);
    assert_eq!(preview.reused_count, 0);
    assert_eq!(preview.cleared_alias_count, 0);
    assert_eq!(preview.first_record().name, " 原文標題 0 ");
    let candidate = preview.into_candidate();
    assert_eq!(candidate.groups.len(), target.groups.len() + 1);
    assert_eq!(candidate.groups[1].name, source.groups[0].name);
    assert!(
        group_records(&candidate, group_id)
            .iter()
            .eq(source.authenticators.iter())
    );
    assert!(candidate.service_time_sync.battlenet.is_none());
    assert_eq!(candidate.vault_id, target.vault_id);
    assert_eq!(candidate.revision, target.revision);
    assert_eq!(source, original_source);
    assert_eq!(target, original_target);
    candidate.validate().unwrap();
}

#[test]
fn same_name_import_keeps_existing_group_and_reimport_appends_another_group() {
    let source = source();
    let mut target = VaultSnapshot::new_empty();
    let group = add_group(&mut target, &source.groups[0].name);
    let mut unrelated = source.authenticators[1].clone();
    unrelated.id = Uuid::new_v4();
    unrelated.name = "原有項目".into();
    unrelated.secret = Secret::from_bytes([90; 20]);
    add_local(&mut target, unrelated);
    for index in [2, 1] {
        add_local(&mut target, source.authenticators[index].clone());
    }
    target.validate().unwrap();
    let preview = prepare_group_import(&target, &source).unwrap();
    assert_eq!(preview.candidate.groups[2].name, "來源分組(2)");
    assert!(
        group_records(&preview.candidate, group)
            .iter()
            .eq(target.authenticators.iter())
    );
    let imported = group_records(&preview.candidate, preview.group_id);
    assert_eq!(imported.len(), 3);
    assert!(imported.iter().eq(source.authenticators.iter()));
    assert_eq!(preview.candidate.authenticators.len(), 4);
    assert_eq!(preview.reused_count, 2);
    assert_eq!(preview.cleared_alias_count, 0);
    let repeated = prepare_group_import(&preview.candidate, &source).unwrap();
    assert_eq!(repeated.candidate.groups[3].name, "來源分組(3)");
    assert_eq!(
        repeated.candidate.authenticators,
        preview.candidate.authenticators
    );
    assert_eq!(
        group_records(&repeated.candidate, repeated.group_id),
        imported
    );
    assert_eq!(repeated.reused_count, 3);
    assert_eq!(repeated.cleared_alias_count, 0);
}

#[test]
fn same_name_uses_the_first_available_numbered_group() {
    let mut source = source();
    source.groups[0].name = " PTR ".into();
    let empty = VaultSnapshot::new_empty();
    let mut target = prepare_group_import(&empty, &source)
        .unwrap()
        .into_candidate();
    let original_id = target.groups[1].id;
    target.groups[1].name = " ptr ".into();
    for name in [" ptr (2)", "PTR(3)", " PTR (4)"] {
        add_group(&mut target, name);
    }
    let separate = prepare_group_import(&target, &source).unwrap();
    assert_ne!(separate.group_id, original_id);
    assert_eq!(separate.candidate.groups.last().unwrap().name, " PTR (3)");
    assert_eq!(
        &separate.candidate.groups[..target.groups.len()],
        target.groups.as_slice()
    );
    assert!(
        group_records(&separate.candidate, original_id)
            .iter()
            .eq(target.authenticators.iter())
    );
    let imported = group_records(&separate.candidate, separate.group_id);
    assert!(imported.iter().eq(source.authenticators.iter()));
    separate.candidate.validate().unwrap();
}

#[test]
fn overlong_source_group_name_is_shortened_before_preview_without_splitting_a_character() {
    let mut source = source();
    let expected = format!("A{}", "測".repeat(11));
    let original = format!("{expected}ＢZ");
    source.groups[0].name = original.clone();
    let preview = prepare_group_import(&VaultSnapshot::new_empty(), &source).unwrap();
    let group_id = preview.group_id;
    assert_eq!(preview.group_name(), expected);
    assert_eq!(preview.first_record(), &source.authenticators[0]);
    let candidate = preview.into_candidate();
    assert_eq!(candidate.groups[1].name, expected);
    assert_eq!(source.groups[0].name, original);
    assert!(
        group_records(&candidate, group_id)
            .iter()
            .eq(source.authenticators.iter())
    );
}

#[test]
fn automatic_suffix_counts_toward_the_limit_and_is_never_truncated() {
    let mut source = source();
    let prefix = "測".repeat(10);
    source.groups[0].name = format!("{prefix}ABCD");
    let mut target = prepare_group_import(&VaultSnapshot::new_empty(), &source)
        .unwrap()
        .into_candidate();
    for number in 2..=10 {
        let preview = prepare_group_import(&target, &source).unwrap();
        let extra = if number < 10 { "A" } else { "" };
        let expected = format!("{prefix}{extra}({number})");
        assert_eq!(preview.group_name(), expected);
        target = preview.into_candidate();
        assert_eq!(target.groups.last().unwrap().name, expected);
        assert_eq!(target.authenticators, source.authenticators);
    }
    target.validate().unwrap();
}

#[test]
fn mixed_import_uses_local_data_before_alias_checks_and_preserves_group_order() {
    let mut source = source();
    source.authenticators[0].alias = "已佔用".into();
    source.authenticators[1].alias = "別名A".into();
    source.authenticators[2].alias = "別名a".into();
    let mut target = VaultSnapshot::new_empty();
    let mut first = source.authenticators[0].clone();
    first.id = Uuid::new_v4();
    first.name = "本機名稱".into();
    first.serial = None;
    first.restore_code = None;
    first.description.clear();
    first.alias.clear();
    add_local(&mut target, first.clone());
    for (i, alias) in ["已佔用", "別名A"].into_iter().enumerate() {
        let mut local = first.clone();
        local.secret = Secret::from_bytes([80 + i as u8; 20]);
        local.id = Uuid::new_v4();
        local.name = format!("持有人{i}");
        local.alias = alias.into();
        add_local(&mut target, local);
    }
    source.authenticators.swap(0, 2);
    source.group_memberships.swap(0, 2);
    let preview = prepare_group_import(&target, &source).unwrap();
    assert_eq!(preview.first_record(), &first);
    assert_eq!(preview.source_count, 3);
    assert_eq!(preview.reused_count, 1);
    assert_eq!(preview.cleared_alias_count, 1);
    assert!(
        preview
            .candidate
            .authenticators
            .iter()
            .take(3)
            .eq(target.authenticators.iter())
    );
    let records = group_records(&preview.candidate, preview.group_id);
    assert_eq!(records.len(), 3);
    assert_eq!(records[0], first);
    let mut expected = source.authenticators[1].clone();
    expected.alias.clear();
    assert_eq!(records[1], expected);
    assert_eq!(records[2], source.authenticators[0]);
    assert_eq!(source.authenticators[1].alias, "別名A");
}

#[test]
fn colliding_ids_keep_existing_data_and_allocate_new_ids_without_changing_seeds() {
    let source = source();
    let mut target = VaultSnapshot::new_empty();
    for (order, id, byte) in [
        (0, source.groups[0].id, 70),
        (1, source.authenticators[1].id, 71),
    ] {
        let mut record = source.authenticators[1].clone();
        record.id = id;
        record.name = format!("本機項目 {order}");
        record.secret = Secret::from_bytes([byte; 20]);
        add_local(&mut target, record);
    }
    let before = target.clone();
    let preview = prepare_group_import(&target, &source).unwrap();
    assert_ne!(preview.group_id, source.groups[0].id);
    assert_eq!(preview.candidate.group_memberships.len(), 5);
    for record in before.authenticators.iter() {
        assert!(preview.candidate.authenticators.iter().any(|r| r == record));
    }
    let records = group_records(&preview.candidate, preview.group_id);
    assert_ne!(records[1].id, source.authenticators[1].id);
    for (record, original) in records.iter().zip(source.authenticators.iter()) {
        assert_eq!(record.secret, original.secret);
        assert_eq!(record.name, original.name);
    }
    assert_eq!(target, before);
}

#[test]
fn importing_a_default_group_name_creates_an_ordinary_group() {
    let mut source = source();
    let target = VaultSnapshot::new_empty();
    for (name, system_group) in [("預設", true), ("預設", false)] {
        source.groups[0].name = name.into();
        source.groups[0].is_ungrouped = system_group;
        let separate = prepare_group_import(&target, &source).unwrap();
        assert_eq!(separate.candidate.groups[1].name, "預設(2)");
        assert!(!separate.candidate.groups[1].is_ungrouped);
        assert_eq!(separate.candidate.groups[0], target.groups[0]);
    }
}
