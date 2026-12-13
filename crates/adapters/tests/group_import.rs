pub mod common;
use bnauth_adapters::{
    export_file::{self, Format},
    native,
    storage::Repository,
};
use bnauth_core::{
    ErrorCode, Group, GroupMembership, Secret, Uuid, VaultSnapshot, prepare_group_import,
};
use common::{CODES, Directory, sample};
use std::fs;

fn source() -> VaultSnapshot {
    let mut source = VaultSnapshot::new_empty();
    let group = Uuid::new_v4();
    source.groups.push(Group {
        id: group,
        name: " 保存後的原分組 ".into(),
        sort_order: 1,
        is_ungrouped: false,
    });
    source = sample(&source, 1, " 完整標題 ", " 備註\r\n中文 & <原文> ", CODES)
        .candidate(&source)
        .unwrap();
    let mut second = source.authenticators[0].clone();
    second.id = Uuid::new_v4();
    second.name = "另一個驗證器".into();
    second.description = "另一筆的備註".into();
    second.alias = "新別名-A".into();
    second.secret = Secret::from_bytes([42; 20]);
    source.group_memberships.push(GroupMembership {
        group_id: group,
        authenticator_id: second.id,
        sort_order: 1,
    });
    source.authenticators.push(second);
    source.export_group(group).unwrap()
}

#[test]
fn exported_group_file_import_save_and_reopen_reuse_records_and_preserve_source_bytes() {
    let directory = Directory::new();
    let source = source();
    let path = directory.0.join("來源 分組.bnauth");
    let encoded = native::encode_group(&source).unwrap();
    let text = std::str::from_utf8(&encoded).unwrap();
    let file_bytes = format!("\u{feff}{}", text.replace('\n', "\r\n")).into_bytes();
    fs::write(&path, &file_bytes).unwrap();
    let loaded = native::read_group(&path).unwrap();
    let primary = directory.vault();
    let (mut repo, _) = Repository::open(primary.clone()).unwrap();
    let mut target = VaultSnapshot::new_empty();
    let mut local = source.authenticators[0].clone();
    local.id = Uuid::new_v4();
    target.group_memberships.push(GroupMembership {
        group_id: target.groups[0].id,
        authenticator_id: local.id,
        sort_order: 0,
    });
    local.name = "本機另外一組".into();
    target.authenticators.push(local.clone());
    let target = repo.commit(&target).unwrap().snapshot;
    let preview = prepare_group_import(&target, &loaded).unwrap();
    let group_id = preview.group_id;
    let imported = repo.commit(&preview.into_candidate()).unwrap().snapshot;
    let persisted: serde_json::Value =
        serde_json::from_slice(&fs::read(&primary).unwrap()).unwrap();
    assert!(persisted.get("provenance").is_none());
    assert_eq!(imported.revision, target.revision + 1);
    assert_eq!(imported.vault_id, target.vault_id);
    assert_eq!(imported.groups[1].name, " 保存後的原分組 ");
    assert_eq!(imported.authenticators[0], local);
    assert_eq!(imported.authenticators[1], source.authenticators[1]);
    assert_eq!(imported.authenticators.len(), 2);
    assert_eq!(imported.group_memberships.len(), 3);
    assert_eq!(imported.group_memberships[1].authenticator_id, local.id);
    assert_eq!(imported.group_memberships[1].group_id, group_id);
    assert_eq!(
        bnauth_core::totp(&imported.authenticators[0].secret, 59_000).unwrap(),
        "94287082"
    );
    drop(repo);
    let (mut repo, reopened) = Repository::open(primary.clone()).unwrap();
    assert_eq!(reopened.as_ref(), Some(&imported));
    let repeat = prepare_group_import(&imported, &loaded).unwrap();
    let repeated_group_id = repeat.group_id;
    let saved = repo.commit(&repeat.into_candidate()).unwrap().snapshot;
    assert_eq!(&saved.groups[..2], imported.groups.as_slice());
    assert_eq!(saved.groups[2].name, " 保存後的原分組 (2)");
    assert_eq!(saved.authenticators, imported.authenticators);
    assert_eq!(saved.group_memberships.len(), 5);
    for (order, membership) in saved.group_memberships.iter().skip(3).enumerate() {
        assert_eq!(membership.group_id, repeated_group_id);
        assert_eq!(
            membership.authenticator_id,
            imported.authenticators[order].id
        );
        assert_eq!(membership.sort_order, order as u32);
    }
    drop(repo);
    let (_, reopened) = Repository::open(primary).unwrap();
    assert_eq!(reopened, Some(saved));
    assert_eq!(fs::read(&path).unwrap(), file_bytes);
}

#[test]
fn full_working_file_is_rejected_as_group_backup_without_touching_the_source() {
    let directory = Directory::new();
    let path = directory.0.join("invalid.bnauth");
    let full = native::encode(&VaultSnapshot::new_empty()).unwrap();
    fs::write(&path, &full).unwrap();
    assert_eq!(
        native::read_group(&path).unwrap_err(),
        bnauth_core::ErrorCode::FullBackupSelected
            .notice()
            .to_string()
    );
    assert_eq!(fs::read(&path).unwrap(), full.as_slice());
}

#[test]
fn imported_vault_reopens_read_only_at_32_mib_and_rejects_larger_files() {
    let directory = Directory::new();
    let primary = directory.vault();
    let backup = source();
    let mut target = VaultSnapshot::new_empty();
    target.revision = 9;
    target.authenticators.push(backup.authenticators[0].clone());
    target.group_memberships.push(GroupMembership {
        group_id: target.groups[0].id,
        authenticator_id: target.authenticators[0].id,
        sort_order: 0,
    });
    fs::write(&primary, native::encode(&target).unwrap()).unwrap();
    let (mut repo, loaded) = Repository::open(primary.clone()).unwrap();
    let preview = prepare_group_import(&loaded.unwrap(), &backup).unwrap();
    assert_eq!(preview.reused_count, 1);
    let saved = repo.commit(&preview.into_candidate()).unwrap().snapshot;
    assert_eq!(saved.revision, 10);
    assert_eq!(saved.authenticators.len(), backup.authenticators.len());
    let mut bytes = native::encode_backup_from_validated(&saved).unwrap();
    assert_eq!(fs::read(&primary).unwrap(), bytes.as_slice());

    // JSON permits trailing whitespace. Keep the actual byte boundary independent of row count.
    bytes.resize(native::MAX_FILE, b' ');
    let destination = Directory::new();
    let output = destination.vault();
    let exported = export_file::write(&primary, "備份", Format::Full, &bytes).unwrap();
    fs::rename(exported, &output).unwrap();
    assert_eq!(native::read_full(&output).unwrap(), saved);
    let (mut reopened, loaded) = Repository::open(output.clone()).unwrap();
    assert_eq!(loaded.as_ref(), Some(&saved));
    assert!(!fs::metadata(&output).unwrap().permissions().readonly());
    assert!(reopened.is_read_only() && reopened.is_growth_limited());
    assert_eq!(
        reopened.commit(&saved).unwrap_err(),
        ErrorCode::PermissionDenied.notice().to_string()
    );
    drop(reopened);

    bytes.push(b' ');
    let too_large = "E15：檔案過大\n超過 32 MiB 上限。";
    let failed = export_file::write(&primary, "備份", Format::Full, &bytes);
    assert_eq!(failed.unwrap_err(), too_large);
    assert_eq!(fs::read(&output).unwrap(), &bytes[..native::MAX_FILE]);
    fs::write(&output, &bytes).unwrap();
    assert_eq!(native::read_full(&output).unwrap_err(), too_large);
    assert_eq!(Repository::open(output.clone()).err().unwrap(), too_large);
    assert_eq!(fs::read(output).unwrap(), bytes.as_slice());
}
