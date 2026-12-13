pub mod common;
use bnauth_adapters::{
    export_file::{self, Format},
    native,
};
use bnauth_core::{
    ErrorCode, Group, GroupMembership, Secret, TIME_SOURCE, TimeSyncRecord, Uuid, VaultSnapshot,
};
use common::{CODES, Directory, sample};
use std::{fs, path::PathBuf};

const T: i64 = 1_800_000_000_000;

fn full_fixture() -> VaultSnapshot {
    let mut source = VaultSnapshot::new_empty();
    for order in 1..21 {
        source.groups.push(Group {
            id: Uuid::new_v4(),
            name: format!(" 完整分組 {:02} ", 20 - order),
            sort_order: order,
            is_ungrouped: false,
        });
    }
    let record = sample(&source, 0, " 完整標題 ", " 備註\r\n中文 & <原文>\t ", CODES).record();
    for index in (0..1000_u64).rev() {
        let mut record = record.clone();
        record.id = Uuid::new_v4();
        record.alias = format!("別名{index}");
        source.group_memberships.push(GroupMembership {
            group_id: source.groups[index as usize / 50].id,
            authenticator_id: record.id,
            sort_order: (index % 50) as u32,
        });
        if index < 50 {
            source.group_memberships.push(GroupMembership {
                group_id: source.groups[1].id,
                authenticator_id: record.id,
                sort_order: (99 - index) as u32,
            });
        }
        record.name = format!(" 完整標題 {index:04} ");
        let mut key = [0_u8; 20];
        key[..8].copy_from_slice(&index.to_be_bytes());
        record.secret = Secret::from_bytes(key);
        source.authenticators.push(record);
    }
    source.revision = 42;
    source.service_time_sync.battlenet = Some(TimeSyncRecord {
        source: TIME_SOURCE.into(),
        server_time_ms: T,
        local_wall_ms_at_sample: T - 500,
        offset_ms: 500,
        rtt_ms: 20,
    });
    source.validate().unwrap();
    source
}

#[test]
fn full_backup_preserves_shared_memberships_independent_order_and_empty_groups() {
    let directory = Directory::new();
    let mut source = full_fixture();
    source.authenticators[0].alias.clear();
    source.authenticators[1].alias = r#"別名"\A"#.into();
    let original = source.clone();
    let encoded = native::encode(&source).unwrap();
    let primary = directory.vault();
    fs::write(&primary, &encoded).unwrap();
    let filename = export_file::suggested_backup_filename("BNAuth", (2026, 11, 24));
    assert_eq!(filename, "BNAuth-261124.bnauth");
    assert_eq!(Format::Full.title(), "備份完整資料庫");
    assert_eq!(Format::Full.label(), "完整備份");
    let backup = directory.0.join(filename);
    let backup_contents = native::encode_backup_from_validated(&source).unwrap();
    export_file::write(&primary, "BNAuth-261124", Format::Full, &backup_contents).unwrap();
    let backup_bytes = fs::read(&backup).unwrap();
    let decoded = native::read_full(&backup).unwrap();
    assert_eq!(decoded, source);
    assert_eq!(decoded.groups.len(), 21);
    assert_eq!(decoded.group_memberships.len(), 1050);
    assert_eq!(decoded.authenticators.len(), 1000);
    assert_eq!(fs::read(&backup).unwrap(), backup_bytes);
    assert_eq!(fs::read(&primary).unwrap(), encoded.as_slice());
    assert_eq!(source, original);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);

    // The same vault has 1,050 memberships, 1,000 records and 999 aliases.
    let aliases =
        native::encode_aliases_from_validated(&source.authenticators, &source.service_time_sync)
            .unwrap();
    assert!(aliases.starts_with(b"{\n  \"service_time_sync\":"));
    let table: serde_json::Value = serde_json::from_slice(&aliases).unwrap();
    assert_eq!(table.as_object().unwrap().len(), 2);
    assert_eq!(
        table["service_time_sync"],
        serde_json::json!(source.service_time_sync)
    );
    let rows = table["authenticators"].as_array().unwrap();
    assert_eq!(rows.len(), 999);
    for (row, saved) in rows.iter().zip(source.authenticators.iter().skip(1)) {
        assert_eq!(
            row,
            &serde_json::json!({
                "secret": saved.secret.hex(),
                "name": saved.name,
                "alias": saved.alias,
            })
        );
    }
}

#[test]
fn full_reader_accepts_v2_bom_and_crlf_but_rejects_v1_without_modifying_source_bytes() {
    let directory = Directory::new();
    let path = directory.0.join("來源.bnauth");
    let source = VaultSnapshot::new_empty();
    let body = serde_json::to_string_pretty(&source).unwrap();
    let bytes = format!("\u{feff}{}", body.replace('\n', "\r\n")).into_bytes();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(native::read_full(&path).unwrap(), source);
    assert_eq!(fs::read(&path).unwrap(), bytes);

    // Preserve the valid group even when it follows two names with the same prefix.
    let mut external = full_fixture();
    let stem = "測".repeat(12);
    external.groups[1].name = format!("{stem}甲");
    external.groups[2].name = format!("{stem}乙");
    external.groups[3].name = stem;
    let bytes = serde_json::to_vec(&external).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        native::decode(&bytes).unwrap_err(),
        ErrorCode::CorruptFile.notice().to_string()
    );
    let restored = native::read_full_for_restore(&path)
        .unwrap()
        .into_snapshot();
    external.groups[1].name = format!("{}(2)", "測".repeat(10));
    external.groups[2].name = format!("{}(3)", "測".repeat(10));
    assert_eq!(restored, external);
    assert_eq!(
        native::decode(&native::encode(&restored).unwrap()).unwrap(),
        restored
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);

    let mut old = serde_json::to_value(&source).unwrap();
    old["schema_version"] = 1.into();
    old.as_object_mut().unwrap().remove("group_memberships");
    let bytes = serde_json::to_vec(&old).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        native::read_full(&path).unwrap_err(),
        ErrorCode::CorruptFile.notice().to_string()
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn full_reader_rejects_group_and_invalid_files_and_preserves_the_source() {
    let directory = Directory::new();
    let path = directory.0.join("來源.bnauth");
    let source = VaultSnapshot::new_empty();
    let group = source.export_group(source.groups[0].id).unwrap();
    let bytes = native::encode_group(&group).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(
        native::read_full(&path).unwrap_err(),
        ErrorCode::GroupBackupSelected.notice().to_string()
    );
    assert_eq!(fs::read(&path).unwrap(), bytes.as_slice());
    fs::write(&path, b"{invalid JSON").unwrap();
    assert_eq!(
        native::read_full(&path).unwrap_err(),
        ErrorCode::CorruptFile.notice().to_string()
    );
    assert_eq!(fs::read(&path).unwrap(), b"{invalid JSON");
}

#[test]
fn full_export_protects_the_primary_and_limits_input_to_a_stem() {
    let directory = Directory::new();
    let source = VaultSnapshot::new_empty();
    let primary = directory.vault();
    let bytes = native::encode(&source).unwrap();
    fs::write(&primary, &bytes).unwrap();
    let path = export_file::write(&primary, "BNAuth", Format::Full, &bytes).unwrap();
    assert_eq!(path.file_name().unwrap(), "BNAuth(2).bnauth");
    for stem in [
        "",
        "  ",
        "aux",
        "..",
        "../backup",
        r"C:\backup",
        "test:stream",
    ] {
        assert!(export_file::write(&primary, stem, Format::Full, &bytes).is_err());
    }
    assert_eq!(fs::read(&primary).unwrap(), bytes.as_slice());
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}

#[cfg(windows)]
#[test]
fn all_exports_reject_network_paths_before_encoding() {
    for format in [
        Format::WinAuth2Xml,
        Format::Group,
        Format::Full,
        Format::AliasJson,
    ] {
        for parent in [r"\\server\share", r"\\?\UNC\server\share"] {
            let primary = PathBuf::from(parent).join("BNAuth.bnauth");
            let result = export_file::write_with_cleanup(
                &mut export_file::ExportCleanup::default(),
                &primary,
                "backup",
                format,
                || -> Result<Vec<u8>, String> {
                    panic!("network destinations must be rejected before encoding");
                },
            );
            assert_eq!(
                result.unwrap_err(),
                "僅支援匯出到本機磁碟，請將 BNAuth 資料夾移至本機磁碟。"
            );
        }
    }
}
