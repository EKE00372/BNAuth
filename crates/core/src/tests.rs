use super::*;

const RFC_SEED: &str = "3132333435363738393031323334353637383930";

pub(super) fn add_group(vault: &mut VaultSnapshot, name: impl Into<String>) -> Uuid {
    let id = Uuid::new_v4();
    let sort_order = vault.groups.len() as u32;
    vault.groups.push(Group {
        id,
        name: name.into(),
        sort_order,
        is_ungrouped: false,
    });
    id
}

pub(super) fn backup_vault(group_name: &str, description: &str) -> VaultSnapshot {
    const T: i64 = 1_800_000_000_000;
    let mut vault = VaultSnapshot::new_empty();
    let group = add_group(&mut vault, group_name);
    let mut material = parse_manual(RFC_SEED, "US-1234-5678-9012", "AbCd123456").unwrap();
    for index in 0..3 {
        let name = format!(" 原文標題 {index} ");
        material.secret = Secret::from_bytes([index as u8; 20]);
        let record = prepare_import(&vault, &name, description, group, material.clone())
            .unwrap()
            .record();
        vault.append_authenticator(record, group, index);
    }
    vault.revision = 13;
    vault.service_time_sync.battlenet = Some(TimeSyncRecord {
        source: TIME_SOURCE.into(),
        server_time_ms: T,
        local_wall_ms_at_sample: T - 500,
        offset_ms: 500,
        rtt_ms: 20,
    });
    vault
}

fn material() -> ManualMaterial {
    parse_manual(RFC_SEED, "", "").unwrap()
}
fn one_entry() -> VaultSnapshot {
    let vault = VaultSnapshot::new_empty();
    prepare_import(&vault, "旅行者", "", vault.groups[0].id, material())
        .unwrap()
        .candidate(&vault)
        .unwrap()
}
fn packed74() -> String {
    let suffix: String = b"US-1234-5678-9012"
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{RFC_SEED}{suffix}")
}

#[test]
fn rfc6238_sha1_eight_digit_public_vectors() {
    // RFC6238 Appendix B, SHA1 column. Public sample key; no user credentials.
    // https://www.rfc-editor.org/rfc/rfc6238.html#appendix-B
    let secret = Secret::from_hex(RFC_SEED).unwrap();
    for (seconds, expected) in [
        (59_i64, "94287082"),
        (1_111_111_109, "07081804"),
        (1_111_111_111, "14050471"),
        (1_234_567_890, "89005924"),
        (2_000_000_000, "69279037"),
        (20_000_000_000, "65353130"),
    ] {
        assert_eq!(totp(&secret, seconds * 1000).unwrap(), expected);
    }
}

#[test]
fn totp_uses_utc_milliseconds_and_exact_thirty_second_boundaries() {
    let secret = material().secret;
    assert_eq!(totp(&secret, 30_000).unwrap(), "94287082");
    assert_eq!(
        totp(&secret, 30_000).unwrap(),
        totp(&secret, 59_999).unwrap()
    );
    assert_eq!(totp(&secret, 0).unwrap(), totp(&secret, 29_999).unwrap());
    assert_ne!(
        totp(&secret, 29_999).unwrap(),
        totp(&secret, 30_000).unwrap()
    );
    assert_ne!(
        totp(&secret, 59_999).unwrap(),
        totp(&secret, 60_000).unwrap()
    );
    assert!(totp(&secret, -1).is_err());
}

#[test]
fn secrets_are_strict_hex_and_debug_is_redacted() {
    let secret = Secret::from_hex(RFC_SEED).unwrap();
    assert_eq!(secret.hex(), RFC_SEED);
    assert_eq!(secret.bytes(), b"12345678901234567890");
    assert!(!format!("{secret:?}").contains(RFC_SEED));
    assert!(format!("{secret:?}").contains("REDACTED"));
    for bad in [
        "",
        "123",
        &"z".repeat(40),
        &"甲".repeat(40),
        &format!("{RFC_SEED}00"),
    ] {
        assert!(Secret::from_hex(bad).is_err());
    }
    let json = serde_json::to_string(&secret).unwrap();
    assert_eq!(json, format!("\"{RFC_SEED}\""));
    assert_eq!(serde_json::from_str::<Secret>(&json).unwrap(), secret);
    assert!(serde_json::from_str::<Secret>("[1,2,3]").is_err());
}

#[test]
fn manual40_and74_preserve_actual_supplied_fields() {
    let forty = parse_manual(
        &format!(" \n{RFC_SEED}\t"),
        "us-1234-5678-9012",
        "AbCd123456",
    )
    .unwrap();
    let seventy_four = parse_manual(&packed74().to_ascii_uppercase(), "", "").unwrap();
    assert_eq!(forty.secret, seventy_four.secret);
    assert_eq!(forty.serial.as_deref(), Some("US123456789012"));
    assert_eq!(seventy_four.serial, forty.serial);
    assert_eq!(display_serial("US123456789012"), "US-1234-5678-9012");
    assert_eq!(forty.restore_code.as_deref(), Some("AbCd123456"));
    assert!(seventy_four.restore_code.is_none());
    assert!(parse_manual(&packed74(), "EU123456789012", "").is_err());
    assert!(parse_manual(&packed74(), "us123456789012", "").is_ok());
}

#[test]
fn packed_manual_serial_still_requires_valid_text_and_serial_format() {
    let pack = |serial: &[u8]| {
        format!(
            "{RFC_SEED}{}",
            serial
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        )
    };
    let material = parse_manual(&pack(b"us-1234-5678-9012"), "", "").unwrap();
    assert_eq!(material.serial.as_deref(), Some("US123456789012"));
    for invalid in [
        [0xff; 17].as_slice(),
        b"US-1234-5678-ABCD",
        b"US_1234-5678-9012",
        b"                 ",
    ] {
        assert!(parse_manual(&pack(invalid), "", "").is_err());
    }
}

#[test]
fn invalid_manual_formats_are_rejected_without_prefix_fallback() {
    let mut bad_suffix = packed74();
    bad_suffix.replace_range(73.., "g");
    for input in [
        "<xml/>".to_string(),
        format!("{RFC_SEED}extra"),
        format!("0x{RFC_SEED}"),
        format!("{RFC_SEED}{}", "00".repeat(17)),
        bad_suffix,
        format!("{RFC_SEED}{}", "30".repeat(17)),
        "a".repeat(73),
        "a".repeat(75),
        "g".repeat(40),
    ] {
        assert!(parse_manual(&input, "", "").is_err());
    }
    for bad in [
        "U123456789012",
        "US-12345678-9012",
        "US12-3456789012",
        "12-1234-5678-9012",
        "US-1234-5678-901x",
        "美國123456789012",
    ] {
        assert!(normalize_serial(bad).is_err());
    }
    assert!(parse_manual(RFC_SEED, "", "code\nnew-line").is_err());
    assert!(parse_manual(RFC_SEED, "", &"a".repeat(11)).is_err());
    assert!(
        parse_manual(RFC_SEED, "", "   ")
            .unwrap()
            .restore_code
            .is_none()
    );
}

#[test]
fn recovery_cannot_duplicate_an_existing_secret_in_another_group() {
    let mut vault = one_entry();
    let other = add_group(&mut vault, "其他");
    let before = vault.clone();
    for key in [material(), parse_manual(&packed74(), "", "").unwrap()] {
        assert!(prepare_import(&vault, "另一組", "", other, key).is_err());
    }
    assert_eq!(vault, before);
}

#[test]
fn same_serial_with_a_different_key_is_not_a_duplicate_match() {
    let mut vault = one_entry();
    vault.authenticators[0].serial = Some("US123456789012".into());
    vault.authenticators[0].restore_code = Some("AbCd123456".into());
    let original = vault.clone();
    let group = vault.groups[0].id;
    let other = parse_manual(&"ab".repeat(20), "US123456789012", "").unwrap();
    let preview = prepare_import(&vault, "旅行者", "", group, other).unwrap();
    let candidate = preview.candidate(&vault).unwrap();
    assert_eq!(candidate.authenticators.len(), 2);
    assert_eq!(candidate.authenticators[0], original.authenticators[0]);
    assert_ne!(
        candidate.authenticators[0].id,
        candidate.authenticators[1].id
    );
}

#[test]
fn snapshot_roundtrip_preserves_unicode_nulls_whitespace_and_redacts_seed() {
    let mut vault = one_entry();
    vault.authenticators[0].name = "旅行者 Привет 한글 日本語".into();
    vault.authenticators[0].description = "  \n註記\t保留  ".into();
    let json = serde_json::to_vec(&vault).unwrap();
    let decoded: VaultSnapshot = serde_json::from_slice(&json).unwrap();
    decoded.validate().unwrap();
    assert_eq!(decoded, vault);
    assert!(!format!("{vault:?}").contains(RFC_SEED));
    let record = &decoded.authenticators[0];
    assert_eq!(record.secret.hex(), RFC_SEED);
    assert!(record.serial.is_none() && record.restore_code.is_none());
}

#[track_caller]
fn assert_invalid(base: &VaultSnapshot, change: impl FnOnce(&mut VaultSnapshot)) {
    let mut invalid = base.clone();
    change(&mut invalid);
    assert!(invalid.validate().is_err());
}

#[test]
fn snapshot_rejects_relationship_corruption_and_unsupported_parameters() {
    let base = one_entry();
    assert_invalid(&base, |v| v.groups.clear());
    assert_invalid(&base, |v| v.groups[0].is_ungrouped = false);
    assert_invalid(&base, |v| v.groups[0].sort_order = 1);
    assert_invalid(&base, |v| v.group_memberships[0].sort_order = 1);
    assert_invalid(&base, |v| v.group_memberships[0].group_id = Uuid::new_v4());
    assert_invalid(&base, |v| {
        v.authenticators[0].id = v.groups[0].id;
        v.group_memberships[0].authenticator_id = v.authenticators[0].id;
    });
    assert_invalid(&base, |v| v.authenticators[0].digits = 6);
    assert_invalid(&base, |v| v.authenticators[0].algorithm = "SHA256".into());
    assert_invalid(&base, |v| v.authenticators[0].period_secs = 60);
    assert_invalid(&base, |v| v.authenticators[0].name = " \t".into());
    assert_invalid(&base, |v| v.scope = "group".into());
    assert_invalid(&base, |v| v.schema_version = 1);
    let mut changed = base;
    let mut duplicate = changed.authenticators[0].clone();
    duplicate.secret = Secret::from_bytes([2; 20]);
    changed.authenticators.push(duplicate);
    assert_eq!(changed.validate().unwrap_err(), "驗證器識別碼為空或重複。");
}

#[test]
fn editor_limits_are_enforced_for_vault_and_backup_files() {
    let mut vault = one_entry();
    vault.authenticators[0].name = "甲".repeat(128);
    vault.authenticators[0].description = "😀".repeat(128);
    vault.authenticators[0].alias = "𠮷".repeat(64);
    let group = vault.export_group(vault.groups[0].id).unwrap();
    let corrupt = ErrorCode::CorruptFile.notice().to_string();
    for (mut file, is_group) in [(vault.clone(), false), (group, true)] {
        ValidatedBackup::new(file.clone(), is_group).unwrap();
        file.authenticators[0].name.push('a');
        assert_eq!(
            ValidatedBackup::new(file.clone(), is_group).unwrap_err(),
            corrupt
        );
        file.authenticators[0].name.pop();
        file.authenticators[0].description.push('b');
        assert_eq!(
            ValidatedBackup::for_import(file.clone(), is_group).unwrap_err(),
            corrupt
        );
        file.authenticators[0].description.pop();
        file.authenticators[0].alias.push('a');
        assert_eq!(
            ValidatedBackup::for_import(file.clone(), is_group).unwrap_err(),
            corrupt
        );
        file.authenticators[0].alias.pop();
        for invalid in ["", "ABC123456!", "ABC12345678"] {
            file.authenticators[0].restore_code = Some(invalid.into());
            assert_eq!(
                ValidatedBackup::for_import(file.clone(), is_group).unwrap_err(),
                corrupt
            );
        }
    }
    add_group(&mut vault, "界".repeat(12));
    vault.validate().unwrap();
    vault.groups[1].name.push('g');
    assert!(vault.validate().is_err());
}

#[test]
fn v2_accepts_large_tables_with_independent_group_positions() {
    let mut vault = one_entry();
    for index in 1..22 {
        add_group(&mut vault, format!("分組{index}"));
    }
    for index in 1..1_000 {
        let mut record = vault.authenticators[0].clone();
        record.id = Uuid::new_v4();
        record.secret = Secret::from_hex(&format!("{index:040x}")).unwrap();
        vault.append_authenticator(record, vault.groups[0].id, index);
    }
    vault.group_memberships.push(GroupMembership {
        group_id: vault.groups[1].id,
        authenticator_id: vault.authenticators.last().unwrap().id,
        sort_order: 0,
    });
    let json = serde_json::to_vec(&vault).unwrap();
    let decoded: VaultSnapshot = serde_json::from_slice(&json).unwrap();
    decoded.validate().unwrap();
    assert_eq!(decoded, vault);
}

#[test]
fn membership_and_alias_integrity_in_external_files() {
    let one = one_entry();
    let mut two = prepare_import(
        &one,
        "同名",
        "",
        one.groups[0].id,
        parse_manual(&"ab".repeat(20), "", "").unwrap(),
    )
    .unwrap()
    .candidate(&one)
    .unwrap();
    two.authenticators[0].alias = "烤咕咕-A".into();
    two.authenticators[1].alias = "烤咕咕-a".into();
    two.validate().unwrap();
    for alias in [
        "烤咕咕-A",
        "bad name",
        " A",
        "　",
        "Ｂ",
        "２",
        "！",
        "α",
        "🙂",
        &"甲".repeat(65),
    ] {
        let mut invalid = two.clone();
        invalid.authenticators[1].alias = alias.into();
        assert!(invalid.validate().is_err(), "{alias}");
    }
    assert!(validate_alias(&"简".repeat(64)).is_ok());
    assert_invalid(&two, |v| {
        v.authenticators[1].secret = two.authenticators[0].secret.clone()
    });
    assert_invalid(&two, |v| {
        v.group_memberships.pop();
    });
    let mut invalid = two.clone();
    invalid.group_memberships.push(GroupMembership {
        authenticator_id: Uuid::new_v4(),
        sort_order: 2,
        ..two.group_memberships[1]
    });
    assert_eq!(invalid.validate().unwrap_err(), "分組關聯的驗證器不存在。");
    for order in [0, u32::MAX] {
        assert_invalid(&two, |v| v.group_memberships[1].sort_order = order);
    }
    let duplicate = GroupMembership {
        sort_order: 2,
        ..two.group_memberships[0]
    };
    two.group_memberships.push(duplicate);
    assert_eq!(two.validate().unwrap_err(), "同一分組內的驗證器重複。");
}

#[test]
fn group_name_limit_counts_half_width_and_full_width_characters() {
    for exact in [
        "魔獸世界台服正式服公會團",
        "WorldOfWarcraftGuildTeam",
        "ＧＲＯＵＰ１２３４５６７",
        " Ａ組-test 123456789012 ",
        "ｶﾀｶﾅ".repeat(6).as_str(),
    ] {
        assert!(!group_name_too_long(exact), "{exact}");
        assert!(group_name_too_long(&format!("{exact} ")), "{exact}");
    }
}

#[test]
fn group_name_uniqueness_matches_gui_case_and_whitespace_rules() {
    let mut vault = VaultSnapshot::new_empty();
    for name in [" Main ", "mAiN"] {
        add_group(&mut vault, name);
    }
    vault.validate().unwrap();
    vault.groups[2].name = " mAiN ".into();
    assert!(vault.validate().is_err());
    vault.groups[1].name = "ПРИВЕТ".into();
    vault.groups[2].name = "привет".into();
    assert!(vault.validate().is_err());
}
