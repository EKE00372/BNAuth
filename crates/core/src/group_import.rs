//! Preview an atomic group-file import into a new group.
use crate::{
    Authenticator, ErrorCode, GroupMembership, Uuid, ValidatedBackup, VaultSnapshot,
    assign_import_group_name,
};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct GroupImportPreview {
    candidate: VaultSnapshot,
    pub base_vault_id: Uuid,
    pub base_revision: u64,
    pub group_id: Uuid,
    pub source_count: usize,
    pub reused_count: usize,
    pub cleared_alias_count: usize,
    first_slot: usize,
}

impl GroupImportPreview {
    pub fn group_name(&self) -> &str {
        &self
            .candidate
            .groups
            .last()
            .expect("new imported group")
            .name
    }

    pub fn into_candidate(self) -> VaultSnapshot {
        self.candidate
    }

    /// The first member can be an existing record, even when nothing was appended.
    pub fn first_record(&self) -> &Authenticator {
        &self.candidate.authenticators[self.first_slot]
    }
}

pub fn prepare_group_import(
    target: &VaultSnapshot,
    source: &VaultSnapshot,
) -> Result<GroupImportPreview, String> {
    let source = ValidatedBackup::for_import(source.clone(), true)?;
    prepare_group_import_from_validated(target.clone(), source)
}

/// Use the validated source order and the target's current keys, names and IDs.
pub fn prepare_group_import_from_validated(
    mut candidate: VaultSnapshot,
    source: ValidatedBackup,
) -> Result<GroupImportPreview, String> {
    let ValidatedBackup {
        snapshot: mut source,
        index: source_index,
    } = source;
    if source.scope != "group" {
        return Err(ErrorCode::FullBackupSelected.notice().to_string());
    }
    if source.authenticators.is_empty() {
        return Err("分組為空，無可匯入的驗證器".into());
    }
    // The validated order contains every source link. Release the source table
    // before building the new group's links with their final local UUIDs.
    drop(source.group_memberships);
    let mut group = source.groups.pop().expect("validated group export");
    let order = &source_index.group_members[&group.id];
    let index = candidate.validated_index()?;
    let occupied = |id: &Uuid| *id == candidate.vault_id || index.contains_id(id);
    // Source IDs are unique. Reserve only newly generated IDs for this preview.
    let mut generated = HashSet::new();
    let mut fresh_id = || loop {
        let id = Uuid::new_v4();
        if !occupied(&id)
            && id != source.vault_id
            && !source_index.contains_id(&id)
            && generated.insert(id)
        {
            break id;
        }
    };
    group.id = fresh_id();
    group.sort_order = candidate.groups.len() as u32;
    group.is_ungrouped = false;
    let group_id = group.id;
    assign_import_group_name(&mut group.name, |name| index.group_names.contains_key(name));
    candidate.groups.push(group);

    let source_count = order.len();
    let mut reused_count = 0;
    let mut cleared_alias_count = 0;
    let mut first_slot = 0;
    candidate.group_memberships.reserve(source_count);
    for (position, &source_slot) in order.iter().enumerate() {
        let incoming = &source.authenticators[source_slot];
        let slot = if let Some(&slot) = index.by_secret.get(&incoming.secret) {
            reused_count += 1;
            slot
        } else {
            let mut record = incoming.clone();
            if !record.alias.is_empty() && index.by_alias.contains_key(&record.alias) {
                record.alias.clear();
                cleared_alias_count += 1;
            }
            if occupied(&record.id) {
                record.id = fresh_id();
            }
            let slot = candidate.authenticators.len();
            candidate.authenticators.push(record);
            slot
        };
        if position == 0 {
            first_slot = slot;
        }
        candidate.group_memberships.push(GroupMembership {
            group_id,
            authenticator_id: candidate.authenticators[slot].id,
            sort_order: position as u32,
        });
    }
    Ok(GroupImportPreview {
        base_vault_id: candidate.vault_id,
        base_revision: candidate.revision,
        candidate,
        group_id,
        source_count,
        reused_count,
        cleared_alias_count,
        first_slot,
    })
}

#[cfg(test)]
#[path = "group_import_tests.rs"]
mod tests;
