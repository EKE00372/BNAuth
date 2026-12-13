//! Independent BNAuth domain contracts. No filesystem, network or GUI dependencies.

pub mod clock;
mod full_restore;
mod group_import;
mod manual;

mod operation_error;
mod recovery;
mod secret;

pub use full_restore::{
    FullRestorePreview, FullRestoreTarget, prepare_full_restore,
    prepare_full_restore_from_validated,
};
pub use group_import::{
    GroupImportPreview, prepare_group_import, prepare_group_import_from_validated,
};
pub use manual::{
    ManualMaterial, PACKED_KEY_LEN, SubmittedSerial, display_serial, format_serial_input,
    normalize_serial, parse_manual, prepare_import, submit_restore_input, submit_serial_input,
    validate_restore,
};
pub use operation_error::{ErrorCode, OperationError};
pub use recovery::{
    ImportPreview, PreparedImport, RecoveryDestination, RecoveryMaterial, RecoveryTarget,
    prepare_recovery,
};
pub use secret::{Secret, totp};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
pub use uuid::Uuid;

pub const DEFAULT_GROUP_NAME: &str = "預設";

pub const READ_ONLY_UPDATE_NOTICE: &str = "設定檔處於唯讀狀態，僅能查看和匯出。";
pub const WRITE_FAILED_NOTICE: &str = ErrorCode::WriteFailed.description();

pub const MAX_ENTRY_CHARS: usize = 128;
pub const MAX_ALIAS_CHARS: usize = 64;
pub const MISSING_ENTRY_NAME: &str = "請輸入名稱。";
pub const GROUP_NAME_UNITS: usize = 24;
pub const TIME_SOURCE: &str = "https://authenticator-rest-api.bnet-identity.blizzard.net/v1/time";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeSyncRecord {
    pub source: String,
    pub server_time_ms: i64,
    pub local_wall_ms_at_sample: i64,
    pub offset_ms: i64,
    pub rtt_ms: u64,
}

impl TimeSyncRecord {
    pub fn validate(&self) -> Result<(), String> {
        if self.source != TIME_SOURCE || self.rtt_ms > clock::MAX_RTT_MS {
            return Err("校時紀錄中的來源網址或回應耗時不正確。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceTimeSync {
    pub battlenet: Option<TimeSyncRecord>,
}

impl ServiceTimeSync {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(sample) = &self.battlenet {
            sample.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: Uuid,
    pub name: String,
    pub sort_order: u32,
    pub is_ungrouped: bool,
}

/// Share unchanged tables and authenticator records between the saved vault and drafts.
/// The file contains the underlying value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Shared<T>(Arc<T>);

impl<T> From<T> for Shared<T> {
    fn from(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

pub type Authenticator = Shared<AuthenticatorRecord>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticatorRecord {
    pub id: Uuid,
    pub name: String,
    pub alias: String,
    pub description: String,
    pub secret: Secret,
    pub serial: Option<String>,
    pub restore_code: Option<String>,
    pub digits: u8,
    pub algorithm: String,
    pub period_secs: u32,
}

impl AuthenticatorRecord {
    pub fn with_text(&self, name: String, description: String, alias: String) -> Authenticator {
        Self {
            id: self.id,
            name,
            description,
            alias,
            secret: self.secret.clone(),
            serial: self.serial.clone(),
            restore_code: self.restore_code.clone(),
            digits: self.digits,
            algorithm: self.algorithm.clone(),
            period_secs: self.period_secs,
        }
        .into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupMembership {
    pub group_id: Uuid,
    pub authenticator_id: Uuid,
    pub sort_order: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultSnapshot {
    pub schema_version: u32,
    pub scope: String,
    pub vault_id: Uuid,
    pub revision: u64,
    pub groups: Shared<Vec<Group>>,
    pub authenticators: Shared<Vec<Authenticator>>,
    pub group_memberships: Shared<Vec<GroupMembership>>,
    pub service_time_sync: ServiceTimeSync,
}

/// Keep the validated tables and their indexes together until the reader takes ownership.
#[derive(Debug)]
pub struct ValidatedBackup {
    snapshot: VaultSnapshot,
    index: Box<VaultIndex>,
}

/// Slots refer to the source tables, irrespective of each group's display order.
#[derive(Debug, PartialEq, Eq)]
pub struct VaultIndex {
    pub record_slots: HashMap<Uuid, usize>,
    pub by_secret: HashMap<Secret, usize>,
    pub by_alias: HashMap<String, usize>,
    pub group_names: HashMap<String, u64>,
    pub group_members: HashMap<Uuid, Vec<usize>>,
}

impl VaultIndex {
    fn contains_id(&self, id: &Uuid) -> bool {
        self.record_slots.contains_key(id) || self.group_members.contains_key(id)
    }
}

impl ValidatedBackup {
    /// Only external backups may shorten names. Opening a working vault is strict.
    pub fn for_import(mut snapshot: VaultSnapshot, group: bool) -> Result<Self, String> {
        if snapshot.scope == (if group { "group" } else { "full" })
            && snapshot.groups.iter().any(|g| group_name_too_long(&g.name))
        {
            // Reserve the original names first. Only shortened names can be renumbered.
            let mut reserved = HashSet::with_capacity(snapshot.groups.len());
            for g in snapshot.groups.iter() {
                if g.name.contains('\0') || !reserved.insert(g.name.to_lowercase()) {
                    return Err(ErrorCode::CorruptFile.notice().to_string());
                }
            }
            for g in snapshot.groups.iter_mut() {
                if !g.is_ungrouped && group_name_too_long(&g.name) {
                    let mut prefix = group_name_prefix(&g.name, "");
                    if prefix.trim().is_empty() {
                        prefix = group_name_prefix(g.name.trim_start(), "");
                    }
                    g.name = prefix.to_owned();
                    assign_import_group_name(&mut g.name, |key| reserved.contains(key));
                    reserved.insert(g.name.to_lowercase());
                }
            }
        }
        Self::new(snapshot, group)
    }

    pub fn new(snapshot: VaultSnapshot, group: bool) -> Result<Self, String> {
        // Malformed files take precedence over a type mismatch.
        let actual_group = snapshot.scope == "group";
        let index = snapshot
            .checked_index(actual_group)
            .map_err(|_| ErrorCode::CorruptFile.notice().to_string())?;
        if actual_group != group {
            let code = if actual_group {
                ErrorCode::GroupBackupSelected
            } else {
                ErrorCode::FullBackupSelected
            };
            return Err(code.notice().to_string());
        }
        Ok(Self {
            snapshot,
            index: Box::new(index),
        })
    }

    pub fn snapshot(&self) -> &VaultSnapshot {
        &self.snapshot
    }

    pub fn into_snapshot(self) -> VaultSnapshot {
        self.snapshot
    }

    /// Only a complete vault can be opened or restored with its validated index.
    pub fn into_full_parts(self) -> Result<(VaultSnapshot, Box<VaultIndex>), String> {
        if self.snapshot.scope != "full" {
            return Err(ErrorCode::GroupBackupSelected.notice().to_string());
        }
        Ok((self.snapshot, self.index))
    }
}

impl VaultSnapshot {
    pub fn new_empty() -> Self {
        Self {
            schema_version: 2,
            scope: "full".into(),
            vault_id: Uuid::new_v4(),
            revision: 0,
            groups: vec![Group {
                id: Uuid::new_v4(),
                name: DEFAULT_GROUP_NAME.to_owned(),
                sort_order: 0,
                is_ungrouped: true,
            }]
            .into(),
            authenticators: Shared::default(),
            group_memberships: Shared::default(),
            service_time_sync: ServiceTimeSync::default(),
        }
    }

    /// Append one record and its initial membership in the same order as the draft.
    pub fn append_authenticator(&mut self, record: Authenticator, group_id: Uuid, sort_order: u32) {
        self.group_memberships.push(GroupMembership {
            group_id,
            authenticator_id: record.id,
            sort_order,
        });
        self.authenticators.push(record);
    }

    /// Retain the header and shared clock without carrying over any rows.
    pub fn metadata_only(&self) -> Self {
        Self {
            groups: Shared::default(),
            authenticators: Shared::default(),
            group_memberships: Shared::default(),
            ..self.clone()
        }
    }

    pub fn with_battlenet_clock(&self, record: Option<TimeSyncRecord>) -> Self {
        Self {
            service_time_sync: ServiceTimeSync { battlenet: record },
            ..self.clone()
        }
    }

    pub fn ungrouped_id(&self) -> Option<Uuid> {
        self.groups
            .iter()
            .find(|group| group.is_ungrouped)
            .map(|group| group.id)
    }

    /// Validate a full working snapshot before any persistence or display.
    pub fn validate(&self) -> Result<(), String> {
        self.validated_index().map(drop)
    }

    pub fn validated_index(&self) -> Result<VaultIndex, String> {
        self.checked_index(false)
    }

    /// A group export is deliberately separate from a complete working file.
    /// It may contain a custom group without the system ungrouped group.
    pub fn validate_group_export(&self) -> Result<(), String> {
        self.checked_index(true).map(drop)
    }

    /// Extract every record in the selected group from a committed full vault.
    /// Source identity, metadata and per-record fields are retained unchanged.
    pub fn export_group(&self, group_id: Uuid) -> Result<Self, String> {
        let index = self.validated_index()?;
        let mut group = self
            .groups
            .iter()
            .find(|g| g.id == group_id)
            .ok_or("找不到要匯出的分組。")?
            .clone();
        group.sort_order = 0;
        let mut export = self.metadata_only();
        export.scope = "group".into();
        export.groups.push(group);
        for (order, &slot) in index.group_members[&group_id].iter().enumerate() {
            export.append_authenticator(self.authenticators[slot].clone(), group_id, order as u32);
        }
        Ok(export)
    }

    fn checked_index(&self, group_export: bool) -> Result<VaultIndex, String> {
        let scope = if group_export { "group" } else { "full" };
        if self.schema_version != 2
            || self.scope != scope
            || (group_export && self.groups.len() != 1)
        {
            return Err(ErrorCode::CorruptFile.notice().to_string());
        }
        if self.vault_id.is_nil() {
            return Err("資料檔缺少有效識別碼。".into());
        }
        if self.groups.is_empty() {
            return Err("資料檔必須包含分組。".into());
        }
        let mut group_names = HashMap::with_capacity(self.groups.len());
        let mut group_members = HashMap::with_capacity(self.groups.len());
        let mut system_count = 0;
        for (index, group) in self.groups.iter().enumerate() {
            if group.id.is_nil()
                || group.id == self.vault_id
                || group_members.insert(group.id, Vec::new()).is_some()
            {
                return Err("分組識別碼為空或重複。".into());
            }
            validate_group_name(&group.name)?;
            if group_names
                .insert(group.name.to_lowercase(), index as u64)
                .is_some()
            {
                return Err("分組名稱重複。".into());
            }
            if group.sort_order != index as u32 {
                return Err("分組的排序編號必須從 0 開始，且不能重複或跳號。".into());
            }
            if group.is_ungrouped {
                system_count += 1;
                if index != 0 || group.name != DEFAULT_GROUP_NAME {
                    return Err(format!("「{DEFAULT_GROUP_NAME}」必須固定為第一個分組。"));
                }
            }
        }
        if !group_export && system_count != 1 {
            return Err(format!(
                "資料檔必須包含一個「{DEFAULT_GROUP_NAME}」，不能缺少或重複。"
            ));
        }
        let mut record_slots = HashMap::with_capacity(self.authenticators.len());
        let mut by_secret = HashMap::with_capacity(self.authenticators.len());
        let mut by_alias = HashMap::new();
        for (slot, entry) in self.authenticators.iter().enumerate() {
            if entry.id.is_nil()
                || entry.id == self.vault_id
                || group_members.contains_key(&entry.id)
                || record_slots.insert(entry.id, slot).is_some()
            {
                return Err("驗證器識別碼為空或重複。".into());
            }
            if by_secret.insert(entry.secret.clone(), slot).is_some() {
                return Err("驗證器密鑰重複。".into());
            }
            validate_alias(&entry.alias)?;
            if !entry.alias.is_empty() && by_alias.insert(entry.alias.clone(), slot).is_some() {
                return Err("驗證器別名重複。".into());
            }
            validate_entry_name(&entry.name)?;
            validate_description(&entry.description)?;
            if entry.digits != 8 || entry.algorithm != "SHA1" || entry.period_secs != 30 {
                return Err(
                    "戰網驗證器的驗證碼設定必須為 8 位數、SHA1 計算方式，並每 30 秒更新一次。"
                        .into(),
                );
            }
            if let Some(serial) = &entry.serial
                && normalize_serial(serial)?.as_deref() != Some(serial.as_str())
            {
                return Err("資料檔中的序列號必須使用大寫英文字母與數字，不含空格或連字號，例如 US123456789012。".into());
            }
            if let Some(code) = &entry.restore_code {
                manual::validate_restore(code)?;
            }
        }
        // Size each group by its actual link count, never by an untrusted sort_order.
        for link in self.group_memberships.iter() {
            group_members
                .get_mut(&link.group_id)
                .ok_or("驗證器所屬分組不存在。")?
                .push(usize::MAX);
        }
        for link in self.group_memberships.iter() {
            let &slot = record_slots
                .get(&link.authenticator_id)
                .ok_or("分組關聯的驗證器不存在。")?;
            let position = group_members
                .get_mut(&link.group_id)
                .unwrap()
                .get_mut(link.sort_order as usize)
                .filter(|v| **v == usize::MAX)
                .ok_or("分組內的驗證器排序編號必須從 0 開始，且不能重複或跳號。")?;
            *position = slot;
        }
        // One marker per record covers both duplicate and missing links.
        let mut last_group = vec![usize::MAX; self.authenticators.len()];
        for (group, rows) in group_members.values().enumerate() {
            for &slot in rows {
                if std::mem::replace(&mut last_group[slot], group) == group {
                    return Err("同一分組內的驗證器重複。".into());
                }
            }
        }
        if last_group.contains(&usize::MAX) {
            return Err("驗證器必須至少屬於一個分組。".into());
        }
        self.service_time_sync.validate()?;
        Ok(VaultIndex {
            record_slots,
            by_secret,
            by_alias,
            group_names,
            group_members,
        })
    }
}

pub fn validate_entry_name(value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(MISSING_ENTRY_NAME.into());
    }
    validate_entry_text(value, "名稱")
}

pub fn validate_description(value: &str) -> Result<(), String> {
    validate_entry_text(value, "備註")
}

fn validate_entry_text(value: &str, label: &str) -> Result<(), String> {
    if value.len() > MAX_ENTRY_CHARS && value.chars().nth(MAX_ENTRY_CHARS).is_some() {
        return Err(format!("{label}最多 {MAX_ENTRY_CHARS} 個字元。"));
    }
    reject_nul(value, label)
}

/// The alias is optional. Nonempty aliases keep their original case.
pub fn validate_alias(value: &str) -> Result<(), String> {
    for (index, ch) in value.chars().enumerate() {
        if index >= MAX_ALIAS_CHARS
            || !(ch == ' ' || ch.is_ascii_graphic()
                || matches!(ch as u32,
                    0x3007 | 0x3400..=0x4dbf | 0x4e00..=0x9fff |
                    0xf900..=0xfa6d | 0xfa70..=0xfad9 |
                    0x20000..=0x2a6df | 0x2a700..=0x2b81d | 0x2b820..=0x2cead |
                    0x2ceb0..=0x2ebe0 | 0x2ebf0..=0x2ee5d | 0x2f800..=0x2fa1d |
                    0x30000..=0x3134a | 0x31350..=0x33479
                ))
        {
            return Err(format!(
                "別名限 {MAX_ALIAS_CHARS} 個字元，可使用漢字、半形英數及英文標點。"
            ));
        }
    }
    Ok(())
}

pub fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(error) => -i64::try_from(error.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupEditError {
    DuplicateName,
    Message(String),
}

fn group_char_units(ch: char) -> usize {
    if ch.is_ascii() || matches!(ch, '\u{ff61}'..='\u{ffdc}' | '\u{ffe8}'..='\u{ffee}') {
        1
    } else {
        2
    }
}

/// Keep room for unselected text in an editor, or for an import number.
pub fn group_name_prefix<'a>(text: &'a str, reserved: &str) -> &'a str {
    let mut units: usize = reserved.chars().map(group_char_units).sum();
    for (i, ch) in text.char_indices() {
        units += group_char_units(ch);
        if units > GROUP_NAME_UNITS {
            return &text[..i];
        }
    }
    text
}

fn group_name_too_long(name: &str) -> bool {
    group_name_prefix(name, "").len() != name.len()
}

fn assign_import_group_name(name: &mut String, in_use: impl Fn(&str) -> bool) {
    if !in_use(&name.to_lowercase()) {
        return;
    }
    for number in 2.. {
        let suffix = format!("({number})");
        let candidate = format!("{}{suffix}", group_name_prefix(name, &suffix));
        if !in_use(&candidate.to_lowercase()) {
            *name = candidate;
            return;
        }
    }
}

fn validate_group_name(name: &str) -> Result<(), String> {
    if group_name_too_long(name) {
        return Err(format!("組名最多 {GROUP_NAME_UNITS} 格。"));
    }
    if name.trim().is_empty() {
        return Err("請輸入分組名稱。".into());
    }
    reject_nul(name, "分組名稱")
}

pub fn validate_new_group_name(
    name: &str,
    in_use: impl FnOnce(&str) -> bool,
) -> Result<(), GroupEditError> {
    validate_group_name(name).map_err(GroupEditError::Message)?;
    if in_use(name) {
        return Err(GroupEditError::DuplicateName);
    }
    Ok(())
}

fn reject_nul(value: &str, label: &str) -> Result<(), String> {
    if value.contains('\0') {
        return Err(format!("{label}含有不支援的隱藏字元（U+0000）。"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
