//! Readable UTF-8 JSON working files with strict schema and size validation.
use crate::{read_file_bytes, read_io_error};
use bnauth_core::{
    Authenticator, AuthenticatorRecord, ErrorCode, Secret, ServiceTimeSync, Uuid, ValidatedBackup,
    VaultSnapshot,
};
use serde::{Serialize, Serializer};
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub const MAX_FILE: usize = 32 * 1024 * 1024;

#[cfg(all(test, windows))]
std::thread_local! {
    static JSON_DECODE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, windows))]
pub(crate) fn json_decode_calls() -> usize {
    JSON_DECODE_CALLS.with(std::cell::Cell::get)
}

#[derive(Default)]
struct LimitedWriter<'a> {
    output: Option<&'a mut Vec<u8>>,
    size: usize,
}

impl Write for LimitedWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_FILE - self.size {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        if let Some(output) = &mut self.output {
            output.extend_from_slice(bytes);
        }
        self.size += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn encode(snapshot: &VaultSnapshot) -> Result<Zeroizing<Vec<u8>>, String> {
    snapshot.validate()?;
    encode_validated(snapshot)
}

/// Encode a committed full vault or its validated group export after replacing
/// only the shared clock. Use `encode` or `encode_group` for unvalidated input.
pub fn encode_backup_from_validated(
    snapshot: &VaultSnapshot,
) -> Result<Zeroizing<Vec<u8>>, String> {
    snapshot.service_time_sync.validate()?;
    encode_validated(snapshot)
}

/// Stream nonempty aliases in file order.
pub fn encode_aliases_from_validated(
    authenticators: &[Authenticator],
    service_time_sync: &ServiceTimeSync,
) -> Result<Zeroizing<Vec<u8>>, String> {
    #[derive(Serialize)]
    struct AliasTable<'a> {
        #[serde(serialize_with = "serialize_alias_clock")]
        service_time_sync: &'a ServiceTimeSync,
        #[serde(serialize_with = "serialize_aliases")]
        authenticators: &'a [Authenticator],
    }

    service_time_sync.validate()?;
    validate_alias_commands(authenticators)?;
    encode_validated(&AliasTable {
        service_time_sync,
        authenticators,
    })
}

fn serialize_alias_clock<S: Serializer>(
    sync: &ServiceTimeSync,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if sync.battlenet.is_some() {
        sync.serialize(serializer)
    } else {
        // Only the alias table defaults to local time. No sample was taken.
        serde_json::json!({ "battlenet": { "offset_ms": 0 } }).serialize(serializer)
    }
}

fn validate_alias_commands(records: &[Authenticator]) -> Result<(), String> {
    let mut commands = HashMap::new();
    let mut errors = Vec::new();
    for record in records {
        let alias = &record.alias;
        if alias.is_empty() {
            continue;
        }
        if alias == "-" {
            errors.push(format!("「{}」的別名不能只有「-」。", record.name));
            continue;
        }
        let command = if alias.starts_with('-') {
            alias.clone()
        } else {
            format!("-{alias}")
        };
        if let Some(previous) = commands.insert(command, record) {
            errors.push(format!(
                "「{}」的別名「{}」與「{}」的別名「{}」對應相同指令。",
                previous.name, previous.alias, record.name, alias
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "以下別名無法用於 QQBot，請修改後再匯出。\n{}",
            errors.join("\n")
        ))
    }
}

fn serialize_aliases<S: Serializer>(
    records: &[Authenticator],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct AliasRow<'a> {
        secret: &'a Secret,
        name: &'a str,
        alias: &'a str,
    }

    serializer.collect_seq(
        records
            .iter()
            .filter(|record| !record.alias.is_empty())
            .map(|record| AliasRow {
                secret: &record.secret,
                name: &record.name,
                alias: &record.alias,
            }),
    )
}

pub fn encode_group(snapshot: &VaultSnapshot) -> Result<Zeroizing<Vec<u8>>, String> {
    snapshot.validate_group_export()?;
    encode_validated(snapshot)
}

/// Serialize validated data with the native file-size limit.
pub(crate) fn encode_validated(snapshot: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut bytes = Zeroizing::new(Vec::new());
    let writer = LimitedWriter {
        output: Some(&mut bytes),
        size: 0,
    };
    write_native(snapshot, writer)?;
    Ok(bytes)
}

/// Binding preflight uses exactly the same formatter and trailing newline as a save.
fn write_native(snapshot: &impl Serialize, mut body: LimitedWriter<'_>) -> Result<usize, String> {
    let encode_error = |kind| {
        let code = if kind == Some(io::ErrorKind::FileTooLarge) {
            ErrorCode::FileTooLarge
        } else {
            ErrorCode::WriteFailed
        };
        code.notice().to_string()
    };
    serde_json::to_writer_pretty(&mut body, snapshot)
        .map_err(|error| encode_error(error.io_error_kind()))?;
    body.write_all(b"\n")
        .map_err(|error| encode_error(Some(error.kind())))?;
    Ok(body.size)
}

pub(crate) fn next_revision(revision: u64) -> Result<u64, String> {
    revision
        .checked_add(1)
        .ok_or_else(|| "資料檔的保存次數已達上限，無法繼續保存。".into())
}

/// Return the projected size, stopping at the native limit. The caller supplies
/// the effective clock and the largest possible insertion
/// position, since the destination can still change after the account is bound.
pub fn check_binding_size(
    vault: &VaultSnapshot,
    name: &str,
    description: &str,
    alias: &str,
    max_order: u32,
) -> Result<usize, String> {
    // UUIDs, the hexadecimal secret and both normalized response fields have
    // fixed ASCII lengths. These placeholders are only passed to a byte counter.
    let record = AuthenticatorRecord {
        id: Uuid::nil(),
        name: name.into(),
        description: description.into(),
        alias: alias.into(),
        secret: Secret::from_bytes([0; 20]),
        serial: Some("US000000000000".into()),
        restore_code: Some("0000000000".into()),
        digits: 8,
        algorithm: "SHA1".into(),
        period_secs: 30,
    };
    let mut projected = vault.clone();
    projected.revision = next_revision(vault.revision)?;
    projected.append_authenticator(record.into(), Uuid::nil(), max_order);
    write_native(&projected, LimitedWriter::default())
}

pub fn decode(bytes: &[u8]) -> Result<VaultSnapshot, String> {
    decode_scoped(bytes, false).map(ValidatedBackup::into_snapshot)
}

/// Inspect a group export without allowing it to be loaded as a working vault.
pub fn decode_group(bytes: &[u8]) -> Result<VaultSnapshot, String> {
    decode_scoped(bytes, true).map(ValidatedBackup::into_snapshot)
}

pub fn read_group(path: &Path) -> Result<VaultSnapshot, String> {
    read_group_for_import(path).map(ValidatedBackup::into_snapshot)
}

/// Read a full backup without accepting a partial group export as a database.
pub fn read_full(path: &Path) -> Result<VaultSnapshot, String> {
    read_full_for_restore(path).map(ValidatedBackup::into_snapshot)
}

pub fn read_group_for_import(path: &Path) -> Result<ValidatedBackup, String> {
    ValidatedBackup::for_import(parse_snapshot(&read_bytes(path)?)?, true)
}

pub fn read_full_for_restore(path: &Path) -> Result<ValidatedBackup, String> {
    ValidatedBackup::for_import(parse_snapshot(&read_bytes(path)?)?, false)
}

pub(crate) fn checked_file_size(size: u64) -> Result<usize, String> {
    if size > MAX_FILE as u64 {
        return Err(ErrorCode::FileTooLarge.notice().to_string());
    }
    Ok(size as usize)
}

fn read_bytes(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut file = File::open(path).map_err(read_io_error)?;
    let size = file.metadata().map_err(read_io_error)?.len();
    read_file_bytes(&mut file, size, read_io_error)
}

pub(crate) fn decode_scoped(bytes: &[u8], group: bool) -> Result<ValidatedBackup, String> {
    ValidatedBackup::new(parse_snapshot(bytes)?, group)
}

fn parse_snapshot(bytes: &[u8]) -> Result<VaultSnapshot, String> {
    parse_body(json_body(bytes)?, ErrorCode::CorruptFile)
}

fn parse_body(body: &[u8], invalid: ErrorCode) -> Result<VaultSnapshot, String> {
    serde_json::from_slice(body).map_err(|_| invalid.notice().to_string())
}

fn json_body(bytes: &[u8]) -> Result<&[u8], String> {
    checked_file_size(bytes.len() as u64)?;
    // Editors may add a UTF-8 BOM or change line endings. Neither changes the DTO.
    #[cfg(all(test, windows))]
    JSON_DECODE_CALLS.with(|calls| calls.set(calls.get() + 1));
    Ok(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
}

/// Compare the entire readback with the draft at its newly assigned revision.
pub(crate) fn verify_written(bytes: &[u8], expected: &VaultSnapshot) -> Result<(), String> {
    let body = json_body(bytes)?;
    // Serde also accepts positional arrays for structs. Our writer emits an object.
    if !body.trim_ascii_start().starts_with(b"{") {
        return Err(ErrorCode::WriteFailed.notice().to_string());
    }
    let saved = parse_body(body, ErrorCode::WriteFailed)?;
    if saved != *expected {
        return Err(ErrorCode::WriteFailed.notice().to_string());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn read(path: &Path) -> Result<(VaultSnapshot, [u8; 32]), String> {
    let bytes = read_bytes(path)?;
    let snapshot = decode(&bytes)?;
    Ok((snapshot, Sha256::digest(&*bytes).into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::sample;
    use bnauth_core::{Group, GroupMembership, TimeSyncRecord, Uuid, parse_manual, prepare_import};

    fn full_snapshot() -> VaultSnapshot {
        const NOW: i64 = 1_800_000_000_000;
        let mut vault = VaultSnapshot::new_empty();
        let group = Uuid::new_v4();
        vault.groups.push(Group {
            id: group,
            name: "測試分組".into(),
            sort_order: 1,
            is_ungrouped: false,
        });
        vault = sample(
            &vault,
            1,
            "人工驗證器",
            "  中文 / Кириллица / 한글\n註記\t  ",
            ("US-1234-5678-9012", "AB12CD34EF"),
        )
        .candidate(&vault)
        .unwrap();
        vault.revision = 7;
        vault.authenticators[0].alias = "小羽車-A1".into();
        let shared = vault.authenticators[0].id;
        vault.group_memberships.push(GroupMembership {
            group_id: vault.groups[0].id,
            authenticator_id: shared,
            sort_order: 0,
        });
        vault = prepare_import(
            &vault,
            "純密鑰紀錄",
            "",
            vault.groups[0].id,
            parse_manual("000102030405060708090a0b0c0d0e0f10111213", "", "").unwrap(),
        )
        .unwrap()
        .candidate(&vault)
        .unwrap();
        let sync = TimeSyncRecord {
            source: bnauth_core::TIME_SOURCE.into(),
            server_time_ms: NOW + 42,
            local_wall_ms_at_sample: NOW,
            offset_ms: 42,
            rtt_ms: 100,
        };
        vault.service_time_sync.battlenet = Some(sync);
        vault.validate().unwrap();
        vault
    }

    #[test]
    fn readable_json_preserves_complete_snapshot_and_unicode() {
        let vault = full_snapshot();
        let bytes = encode(&vault).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.starts_with("{\n  \"schema_version\": 2,"));
        assert!(text.ends_with("}\n"));
        assert!(text.contains("人工驗證器"));
        assert!(text.contains("預設"));
        assert!(!text.chars().any(|c| c == '\0'));
        assert_eq!(
            serde_json::from_slice::<VaultSnapshot>(&bytes).unwrap(),
            vault
        );
        assert_eq!(decode(&bytes).unwrap(), vault);
        verify_written(&bytes, &vault).unwrap();
        let mut next = vault.clone();
        next.revision += 1;
        assert!(verify_written(&bytes, &next).is_err());
        let mut different = vault.clone();
        different.authenticators[0].alias.clear();
        assert!(verify_written(&bytes, &different).is_err());
        let mut reordered = vault.clone();
        reordered.group_memberships[1].sort_order = 1;
        reordered.group_memberships[2].sort_order = 0;
        reordered.validate().unwrap();
        assert!(verify_written(&bytes, &reordered).is_err());
        let mut unlinked = vault.clone();
        unlinked.group_memberships.swap_remove(1);
        unlinked.group_memberships[1].sort_order = 0;
        unlinked.validate().unwrap();
        assert!(verify_written(&bytes, &unlinked).is_err());
        assert!(verify_written(&encode(&unlinked).unwrap(), &vault).is_err());
    }

    #[test]
    fn editor_bom_crlf_whitespace_and_name_edit_preserve_other_data() {
        let vault = full_snapshot();
        let encoded = encode(&vault).unwrap();
        let text = std::str::from_utf8(&encoded).unwrap();
        let edited = format!(
            "\u{feff} \r\n{}\r\n\t",
            text.replace("人工驗證器", "文字編輯器改名")
                .replace('\n', "\r\n")
        );
        let mut expected = vault.clone();
        expected.authenticators[0].name = "文字編輯器改名".into();
        assert_eq!(decode(edited.as_bytes()).unwrap(), expected);
        assert!(verify_written(edited.as_bytes(), &vault).is_err());
        assert_eq!(
            bnauth_core::totp(&expected.authenticators[0].secret, 59_000).unwrap(),
            "94287082"
        );
    }

    #[test]
    fn unknown_duplicate_schema_scope_and_malformed_json_are_rejected() {
        let mut partial = full_snapshot();
        partial.scope = "group".into();
        assert!(encode(&partial).is_err());
        let vault = full_snapshot();
        let json = serde_json::to_string(&vault).unwrap();
        // The scope can appear after the records in JSON saved by a text editor.
        let reordered = json.replacen("\"scope\":\"full\",", "", 1);
        let reordered = format!("{},\"scope\":\"full\"}}", &reordered[..reordered.len() - 1]);
        assert_eq!(decode(reordered.as_bytes()).unwrap(), vault);
        for body in [&json, &reordered] {
            assert_eq!(
                decode_group(body.as_bytes()).unwrap_err(),
                ErrorCode::FullBackupSelected.notice().to_string()
            );
        }
        for body in [
            json.replacen('{', "{\"schema_version\":2,", 1),
            json.replacen(
                "\"name\":\"人工驗證器\"",
                "\"name\":\"重複\",\"name\":\"人工驗證器\"",
                1,
            ),
            json.replacen('{', "{\"unrecognized\":true,", 1),
            json.replacen("\"digits\":8", "\"unrecognized\":true,\"digits\":8", 1),
            json.replace(&vault.authenticators[0].secret.hex(), &"z".repeat(40)),
            json.replace("\"schema_version\":2", "\"schema_version\":1"),
            json.replacen('{', "{\"created_at_ms\":123,", 1),
            json.replacen("\"digits\":8", "\"source\":\"old\",\"digits\":8", 1),
            json.replace("\"scope\":\"full\"", "\"scope\":\"group\""),
            json[..json.len() - 1].to_owned(),
            json.clone() + " false",
            "[".repeat(34) + &"]".repeat(34),
        ] {
            assert_eq!(
                decode(body.as_bytes()).unwrap_err(),
                ErrorCode::CorruptFile.notice().to_string()
            );
            assert!(verify_written(body.as_bytes(), &vault).is_err());
        }
        assert!(decode(&[0xff, 0xfe]).is_err());
        assert_eq!(
            decode(&[]).unwrap_err(),
            ErrorCode::CorruptFile.notice().to_string()
        );
        assert!(decode(b" \r\n\t").is_err());
    }

    #[test]
    fn json_file_size_limit_is_enforced() {
        assert_eq!(checked_file_size(32 * 1024 * 1024).unwrap(), MAX_FILE);
        assert_eq!(
            checked_file_size(32 * 1024 * 1024 + 1).unwrap_err(),
            "E15：檔案過大\n超過 32 MiB 上限。"
        );
    }

    #[test]
    fn writer_size_limit_is_enforced_in_counting_mode() {
        let vault = full_snapshot();
        let size = encode(&vault).unwrap().len();
        let remaining = |bytes| LimitedWriter {
            output: None,
            size: MAX_FILE - bytes,
        };
        assert_eq!(write_native(&vault, remaining(size)).unwrap(), MAX_FILE);
        assert_eq!(
            write_native(&vault, remaining(size - 1)).unwrap_err(),
            ErrorCode::FileTooLarge.notice().to_string()
        );
    }
}
