//! The visible list and its drafts use the IDs of the committed records.
use bnauth_core::{
    Authenticator, DEFAULT_GROUP_NAME, GroupMembership, Secret, Shared, VaultIndex, VaultSnapshot,
};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use uuid::Uuid;

pub use bnauth_core::{Group, GroupEditError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub record: Authenticator,
    /// Map each visible group to the physical slot of this record's link.
    pub memberships: HashMap<Uuid, usize>,
}

impl Entry {
    fn new(record: &Authenticator) -> Self {
        Self {
            record: record.clone(),
            memberships: HashMap::new(),
        }
    }

    pub fn matches(&self, folded: &str) -> bool {
        folded.is_empty()
            || self.record.name.to_lowercase().contains(folded)
            || self.record.alias.to_lowercase().contains(folded)
    }
}

#[derive(Debug)]
pub struct GroupDraft {
    pub groups: Shared<Vec<Group>>,
}

impl GroupDraft {
    #[cfg(test)]
    pub fn group_name(&self, id: Uuid) -> Option<&str> {
        self.groups
            .iter()
            .find(|group| group.id == id)
            .map(|group| group.name.as_str())
    }

    pub fn changed_from(&self, model: &VaultModel) -> bool {
        self.groups != model.groups
    }

    pub fn snapshot(&self, current: &VaultSnapshot) -> VaultSnapshot {
        let mut snapshot = current.clone();
        snapshot.groups = self.groups.clone();
        for (order, group) in snapshot.groups.iter_mut().enumerate() {
            group.sort_order = order as u32;
        }
        snapshot
    }

    pub fn add_group(&mut self, name: &str) -> Result<Uuid, GroupEditError> {
        let name = self.valid_group_name(name, None)?;
        let id = Uuid::new_v4();
        let sort_order = self.groups.len() as u32;
        self.groups.push(Group {
            id,
            name,
            sort_order,
            is_ungrouped: false,
        });
        Ok(id)
    }

    pub fn rename_group_at(&mut self, index: usize, name: &str) -> Result<(), GroupEditError> {
        let group = &self.groups[index];
        if group.is_ungrouped {
            return Err(GroupEditError::Message(format!(
                "{DEFAULT_GROUP_NAME}不可改名。"
            )));
        }
        if group.name == name {
            return Ok(());
        }
        let name = self.valid_group_name(name, Some(group.id))?;
        self.groups[index].name = name;
        Ok(())
    }

    pub fn delete_group_at(&mut self, index: usize, model: &VaultModel) -> Result<(), String> {
        let group = &self.groups[index];
        if group.is_ungrouped {
            return Err(format!("{DEFAULT_GROUP_NAME}不可刪除。"));
        }
        if model.group_count(group.id) != 0 {
            return Err("只能刪除空分組。".to_owned());
        }
        self.groups.remove(index);
        Ok(())
    }

    /// Custom TABs can move by a signed offset; the system TAB remains first.
    pub fn move_group_at(&mut self, index: usize, delta: isize) -> Result<(), String> {
        if self.groups[index].is_ungrouped {
            return Err(format!("{DEFAULT_GROUP_NAME}固定在第一個分頁。"));
        }
        if let Some(target) = index
            .checked_add_signed(delta)
            .filter(|&target| target > 0 && target < self.groups.len())
            && target != index
        {
            let group = self.groups.remove(index);
            self.groups.insert(target, group);
        }
        Ok(())
    }

    pub fn group_name_in_use(&self, name: &str, except: Option<Uuid>) -> bool {
        let folded = name.to_lowercase();
        self.groups
            .iter()
            .any(|group| Some(group.id) != except && group.name.to_lowercase() == folded)
    }

    fn valid_group_name(&self, name: &str, except: Option<Uuid>) -> Result<String, GroupEditError> {
        bnauth_core::validate_new_group_name(name, |name| self.group_name_in_use(name, except))?;
        Ok(name.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultModel {
    pub groups: Shared<Vec<Group>>,
    pub entries: Vec<Entry>,
    entry_slots: HashMap<Uuid, usize>,
    by_secret: HashMap<Secret, usize>,
    by_alias: HashMap<String, usize>,
    // File order can differ from the display order in every group.
    group_rows: HashMap<Uuid, Vec<usize>>,
    change_token: u64,
    #[cfg(test)]
    base: VaultSnapshot,
}

impl VaultModel {
    #[cfg(test)]
    pub fn test_fixture() -> Self {
        let mut vault = VaultSnapshot::new_empty();
        for name in ["主帳號", "遊戲帳號", "備用", "待整理"] {
            crate::test_support::add_group(&mut vault, name);
        }
        let names = [
            "星港#2037",
            "霜溪#4182",
            "旅行者",
            "週末小隊",
            "月影#7604",
            "這是一個很長的人工驗證器名稱・窄視窗排列測試",
            "繁體與简体驗證器",
            "晴空#9026",
        ];
        for (index, count) in [8, 12, 6, 3].into_iter().enumerate() {
            for row in 0..count {
                let description = match row % 4 {
                    0 => format!("fixture-{}-{}@example.invalid", index + 1, row + 1),
                    1 => String::new(),
                    2 => "人工測試驗證器".to_owned(),
                    _ => "可自行修改的說明文字".to_owned(),
                };
                crate::test_support::add_sample(
                    &mut vault,
                    index,
                    names[row % names.len()],
                    &description,
                );
            }
        }
        Self::from_snapshot(&vault)
    }

    pub fn change_token(&self) -> u64 {
        self.change_token
    }

    #[cfg(test)]
    pub fn filtered(&self, current_group: Uuid, query: &str, all_groups: bool) -> Vec<Uuid> {
        self.filtered_folded(current_group, &query.trim().to_lowercase(), all_groups)
    }

    /// Search visits each record once, in the first matching tab's display order.
    pub fn filtered_folded(
        &self,
        current_group: Uuid,
        folded: &str,
        all_groups: bool,
    ) -> Vec<Uuid> {
        if !all_groups {
            return self
                .rows_in_group(current_group)
                .iter()
                .map(|&slot| &self.entries[slot])
                .filter(|entry| entry.matches(folded))
                .map(|entry| entry.record.id)
                .collect();
        }
        let mut seen = vec![false; self.entries.len()];
        let mut ids = Vec::new();
        for group in self.groups.iter() {
            for &slot in self.rows_in_group(group.id) {
                if !seen[slot] {
                    seen[slot] = true;
                    let entry = &self.entries[slot];
                    if entry.matches(folded) {
                        ids.push(entry.record.id);
                    }
                }
            }
        }
        ids
    }

    pub fn group_names<'a>(&'a self, entry: &Entry, separator: &str) -> Cow<'a, str> {
        let mut names = self
            .groups
            .iter()
            .filter(|group| entry.memberships.contains_key(&group.id))
            .map(|group| group.name.as_str());
        if entry.memberships.len() == 1 {
            return Cow::Borrowed(names.next().expect("linked entry"));
        }
        Cow::Owned(names.collect::<Vec<_>>().join(separator))
    }

    pub fn alias_count(&self) -> usize {
        self.by_alias.len()
    }

    pub fn alias_in_use(&self, alias: &str, except: Option<Uuid>) -> bool {
        self.by_alias
            .get(alias)
            .is_some_and(|&slot| Some(self.entries[slot].record.id) != except)
    }

    pub fn check_alias(&self, alias: &str, except: Option<Uuid>) -> Result<(), String> {
        bnauth_core::validate_alias(alias)?;
        if self.alias_in_use(alias, except) {
            return Err("別名已被使用。".into());
        }
        Ok(())
    }

    pub fn entry_by_secret(&self, secret: &Secret) -> Option<&Entry> {
        self.entries.get(*self.by_secret.get(secret)?)
    }

    pub fn max_append_order(&self) -> u32 {
        self.group_rows
            .values()
            .map(|rows| rows.len())
            .max()
            .unwrap_or_default() as u32
    }

    pub fn entry_slot(&self, id: Uuid) -> usize {
        self.entry_slots[&id]
    }

    pub fn entry(&self, id: Uuid) -> Option<&Entry> {
        self.entry_slots.get(&id).map(|&slot| &self.entries[slot])
    }

    pub fn default_group(&self) -> Uuid {
        // A validated full vault always starts with the built-in group.
        self.groups[0].id
    }

    pub fn group_index(&self, id: Uuid) -> Option<usize> {
        self.groups.iter().position(|group| group.id == id)
    }

    pub fn group_name(&self, id: Uuid) -> Option<&str> {
        self.group_index(id).map(|i| self.groups[i].name.as_str())
    }

    pub fn group_count(&self, group: Uuid) -> usize {
        self.rows_in_group(group).len()
    }

    pub fn rows_in_group(&self, group: Uuid) -> &[usize] {
        self.group_rows
            .get(&group)
            .map(|rows| rows.as_slice())
            .unwrap_or_default()
    }

    pub fn prepare_copy(&self, index: usize, target: Uuid) -> Result<GroupMembership, String> {
        let entry = &self.entries[index];
        if entry.memberships.contains_key(&target) {
            return Err("驗證器已在這個分組。".into());
        }
        if !self.group_rows.contains_key(&target) {
            return Err("找不到目標分組。".into());
        }
        Ok(GroupMembership {
            group_id: target,
            authenticator_id: entry.record.id,
            sort_order: self.group_count(target) as u32,
        })
    }

    pub fn move_selected(
        &self,
        current: &VaultSnapshot,
        source: Uuid,
        target: Uuid,
        ids: &BTreeSet<Uuid>,
    ) -> Result<Option<VaultSnapshot>, String> {
        if ids.is_empty() || source == target || self.group_index(target).is_none() {
            return Ok(None);
        }
        let mut moved = Vec::new();
        let mut kept = Vec::new();
        for &slot in self.rows_in_group(source) {
            let entry = &self.entries[slot];
            let link = entry.memberships[&source];
            if ids.contains(&entry.record.id) {
                if entry.memberships.contains_key(&target) {
                    return Ok(None);
                }
                moved.push(link);
            } else {
                kept.push(link);
            }
        }
        if moved.len() != ids.len() {
            return Err("選取的驗證器已不存在，請重新選取。".into());
        }
        let mut candidate = current.clone();
        let links = &mut candidate.group_memberships;
        Self::write_group_order(links, source, kept);
        Self::write_group_order(links, target, self.link_slots(target).chain(moved));
        Ok(Some(candidate))
    }

    /// Insert at a gap in the displayed group's row order.
    pub fn reorder_entry_at(
        &self,
        current: &VaultSnapshot,
        index: usize,
        group: Uuid,
        slot: usize,
    ) -> Result<Option<VaultSnapshot>, String> {
        let link = self.entries[index]
            .memberships
            .get(&group)
            .ok_or("組內排序只能使用同一分組的驗證器。")?;
        let from = current.group_memberships[*link].sort_order as usize;
        if slot == from || slot == from + 1 {
            return Ok(None);
        }
        let mut rows: Vec<_> = self.link_slots(group).collect();
        rows.remove(from);
        rows.insert(if slot > from { slot - 1 } else { slot }, *link);
        let mut candidate = current.clone();
        Self::write_group_order(&mut candidate.group_memberships, group, rows);
        Ok(Some(candidate))
    }

    // The display order is independent of the physical positions of the links.
    fn link_slots(&self, group: Uuid) -> impl Iterator<Item = usize> + '_ {
        self.rows_in_group(group)
            .iter()
            .map(move |&row| self.entries[row].memberships[&group])
    }

    fn write_group_order(
        links: &mut [GroupMembership],
        group: Uuid,
        slots: impl IntoIterator<Item = usize>,
    ) {
        for (order, slot) in slots.into_iter().enumerate() {
            links[slot].group_id = group;
            links[slot].sort_order = order as u32;
        }
    }

    pub fn snapshot_for_deletion(&self, current: &VaultSnapshot, ids: &[Uuid]) -> VaultSnapshot {
        self.snapshot_without(current, ids, None)
    }

    pub fn snapshot_for_removal(
        &self,
        current: &VaultSnapshot,
        row: usize,
        group: Uuid,
    ) -> VaultSnapshot {
        let entry = &self.entries[row];
        debug_assert!(entry.memberships.len() > 1);
        self.snapshot_without(current, &[entry.record.id], Some(group))
    }

    fn snapshot_without(
        &self,
        current: &VaultSnapshot,
        ids: &[Uuid],
        only_group: Option<Uuid>,
    ) -> VaultSnapshot {
        let removed: HashSet<_> = ids.iter().copied().collect();
        let mut affected = HashSet::new();
        for id in &removed {
            affected.extend(
                self.entries[self.entry_slots[id]]
                    .memberships
                    .keys()
                    .copied(),
            );
        }
        let mut candidate = current.clone();
        if only_group.is_none() {
            candidate
                .authenticators
                .retain(|e| !removed.contains(&e.id));
        }
        // Renumber before retain shifts the physical slots of the links.
        let links = &mut candidate.group_memberships;
        for group in affected {
            if only_group.is_none_or(|id| id == group) {
                let kept = self.link_slots(group).filter(|&slot| {
                    !removed.contains(&current.group_memberships[slot].authenticator_id)
                });
                Self::write_group_order(links, group, kept);
            }
        }
        links.retain(|link| {
            only_group.is_some_and(|id| id != link.group_id)
                || !removed.contains(&link.authenticator_id)
        });
        candidate
    }

    pub fn group_draft(&self) -> GroupDraft {
        GroupDraft {
            groups: self.groups.clone(),
        }
    }

    pub fn check_entry_edit(
        &self,
        id: Uuid,
        name: &str,
        description: &str,
        alias: &str,
    ) -> Result<Option<usize>, String> {
        let &index = self.entry_slots.get(&id).ok_or("找不到驗證器。")?;
        let record = &self.entries[index].record;
        let name_changed = name != record.name;
        let note_changed = description != record.description;
        if alias != record.alias {
            self.check_alias(alias, Some(id))?;
        } else if !name_changed && !note_changed {
            return Ok(None);
        }
        if name_changed {
            bnauth_core::validate_entry_name(name)?;
        }
        if note_changed {
            bnauth_core::validate_description(description)?;
        }
        Ok(Some(index))
    }

    pub fn from_snapshot(snapshot: &VaultSnapshot) -> Self {
        Self::from_index(
            snapshot,
            snapshot.validated_index().expect("valid snapshot"),
            1,
        )
    }

    pub fn apply_snapshot(&mut self, snapshot: &VaultSnapshot) {
        let index = snapshot.validated_index().expect("valid snapshot");
        self.apply_indexed_snapshot(snapshot, index);
    }

    pub fn apply_indexed_snapshot(&mut self, snapshot: &VaultSnapshot, index: VaultIndex) {
        *self = Self::from_index(snapshot, index, self.change_token.wrapping_add(1));
    }

    fn from_index(snapshot: &VaultSnapshot, index: VaultIndex, change_token: u64) -> Self {
        let mut entries: Vec<_> = snapshot.authenticators.iter().map(Entry::new).collect();
        for (slot, link) in snapshot.group_memberships.iter().enumerate() {
            let row = index.record_slots[&link.authenticator_id];
            entries[row].memberships.insert(link.group_id, slot);
        }
        Self {
            groups: snapshot.groups.clone(),
            entries,
            entry_slots: index.record_slots,
            by_secret: index.by_secret,
            by_alias: index.by_alias,
            group_rows: index.group_members,
            change_token,
            #[cfg(test)]
            base: snapshot.metadata_only(),
        }
    }
}

#[cfg(test)]
impl VaultModel {
    pub fn apply_snapshot_metadata(&mut self, snapshot: &VaultSnapshot) {
        self.base = snapshot.metadata_only();
    }

    fn link_count(&self) -> usize {
        self.group_rows.values().map(|rows| rows.len()).sum()
    }

    pub fn snapshot(&self) -> VaultSnapshot {
        let mut vault = self.base.clone();
        vault.groups = self.groups.clone();
        vault.authenticators = self
            .entries
            .iter()
            .map(|entry| entry.record.clone())
            .collect::<Vec<_>>()
            .into();
        let mut links = vec![None; self.link_count()];
        for group in self.groups.iter() {
            for (order, &slot) in self.rows_in_group(group.id).iter().enumerate() {
                let entry = &self.entries[slot];
                links[entry.memberships[&group.id]] = Some(GroupMembership {
                    group_id: group.id,
                    authenticator_id: entry.record.id,
                    sort_order: order as u32,
                });
            }
        }
        vault.group_memberships = links
            .into_iter()
            .map(Option::unwrap)
            .collect::<Vec<_>>()
            .into();
        vault
    }

    pub fn add_test_entry(&mut self, name: &str, description: &str, group: Uuid) -> Uuid {
        let mut vault = self.snapshot();
        let index = self.group_index(group).unwrap();
        let id = crate::test_support::add_sample(&mut vault, index, name, description);
        self.apply_snapshot(&vault);
        id
    }

    pub fn copy_entry_at(&mut self, index: usize, target: Uuid) -> Result<Uuid, String> {
        let mut saved = self.snapshot();
        saved
            .group_memberships
            .push(self.prepare_copy(index, target)?);
        self.apply_snapshot(&saved);
        Ok(self.entries[index].record.id)
    }

    pub fn delete_entries(&mut self, ids: &[Uuid]) -> bool {
        let saved = self.snapshot_for_deletion(&self.snapshot(), ids);
        let changed = saved.authenticators.len() != self.entries.len();
        if changed {
            self.apply_snapshot(&saved);
        }
        changed
    }

    pub fn update_entry(&mut self, id: Uuid, name: &str, description: &str) -> Result<(), String> {
        let alias = self.entry(id).unwrap().record.alias.clone();
        if let Some(row) = self.check_entry_edit(id, name, description, &alias)? {
            let mut saved = self.snapshot();
            saved.authenticators[row] =
                self.entries[row]
                    .record
                    .with_text(name.to_owned(), description.to_owned(), alias);
            self.apply_snapshot(&saved);
        }
        Ok(())
    }

    pub fn move_entries(&mut self, ids: &[Uuid], target: Uuid) -> Result<usize, String> {
        let before = self.group_count(target);
        let source = *self
            .entry(ids[0])
            .unwrap()
            .memberships
            .keys()
            .next()
            .unwrap();
        if let Some(saved) = self.move_selected(
            &self.snapshot(),
            source,
            target,
            &ids.iter().copied().collect(),
        )? {
            self.apply_snapshot(&saved);
        }
        Ok(self.group_count(target) - before)
    }

    pub fn reorder_entry(&mut self, id: Uuid, before: Option<Uuid>) -> Result<(), String> {
        let index = self.entry_slot(id);
        let group = match before {
            Some(id) => *self
                .entry(id)
                .ok_or("找不到目標驗證器。")?
                .memberships
                .keys()
                .next()
                .unwrap(),
            None => *self.entries[index].memberships.keys().next().unwrap(),
        };
        let rows = self.rows_in_group(group);
        let slot = before.map_or(rows.len(), |id| {
            rows.iter()
                .position(|&row| self.entries[row].record.id == id)
                .unwrap()
        });
        if let Some(saved) = self.reorder_entry_at(&self.snapshot(), index, group, slot)? {
            self.apply_snapshot(&saved);
        }
        Ok(())
    }

    fn edit_test_groups<T, E>(
        &mut self,
        edit: impl FnOnce(&mut GroupDraft) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut draft = self.group_draft();
        let result = edit(&mut draft)?;
        if draft.changed_from(self) {
            self.apply_snapshot(&draft.snapshot(&self.snapshot()));
        }
        Ok(result)
    }

    pub fn add_group(&mut self, name: &str) -> Result<Uuid, GroupEditError> {
        self.edit_test_groups(|draft| draft.add_group(name))
    }

    pub fn rename_group(&mut self, id: Uuid, name: &str) -> Result<(), GroupEditError> {
        let index = self.group_index(id).unwrap();
        self.edit_test_groups(|draft| draft.rename_group_at(index, name))
    }

    pub fn move_group(&mut self, id: Uuid, delta: isize) -> Result<(), String> {
        let index = self.group_index(id).unwrap();
        self.edit_test_groups(|draft| draft.move_group_at(index, delta))
    }

    pub fn delete_group(&mut self, id: Uuid) -> Result<(), String> {
        let index = self.group_index(id).unwrap();
        let mut draft = self.group_draft();
        draft.delete_group_at(index, self)?;
        self.apply_snapshot(&draft.snapshot(&self.snapshot()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_model() -> VaultModel {
        VaultModel::from_snapshot(&VaultSnapshot::new_empty())
    }

    fn assert_changed<T>(model: &mut VaultModel, mutate: impl FnOnce(&mut VaultModel) -> T) -> T {
        let previous = model.change_token();
        let result = mutate(model);
        assert_ne!(model.change_token(), previous);
        result
    }

    #[test]
    fn successful_mutations_invalidate_cached_rows() {
        let mut model = empty_model();
        let a = assert_changed(&mut model, |model| model.add_group("A")).unwrap();
        let b = assert_changed(&mut model, |model| model.add_group("B")).unwrap();
        assert_changed(&mut model, |model| model.rename_group(a, "Renamed")).unwrap();
        let first = assert_changed(&mut model, |model| model.add_test_entry("First", "", a));
        let second = assert_changed(&mut model, |model| model.add_test_entry("Second", "", a));
        assert_changed(&mut model, |model| {
            model.update_entry(first, "Updated", "Note")
        })
        .unwrap();
        assert_changed(&mut model, |model| model.reorder_entry(first, None)).unwrap();
        assert_changed(&mut model, |model| model.move_group(b, -1)).unwrap();
        assert_changed(&mut model, |model| model.move_entries(&[first], b)).unwrap();
        assert!(assert_changed(&mut model, |model| model.delete_entries(&[second])));
        assert!(model.entry(first).is_some());
        assert!(model.entry(second).is_none());
        // Empty group deletion must invalidate the cache even though no rows move.
        assert_changed(&mut model, |model| model.delete_group(a)).unwrap();
    }

    #[test]
    fn no_op_edits_keep_change_token_and_interleaved_rows_stable() {
        let mut model = empty_model();
        let a = model.add_group("  A  ").unwrap();
        let b = model.add_group("B").unwrap();
        let first = model.add_test_entry(" First ", "Note", a);
        model.add_test_entry("Other group", "", b);
        let last = model.add_test_entry("Last", "", a);
        let previous = model.clone();
        model.rename_group(a, "  A  ").unwrap();
        model.update_entry(first, " First ", "Note").unwrap();
        assert!(model.update_entry(first, "   ", "changed").is_err());
        model.reorder_entry(first, Some(first)).unwrap();
        model.reorder_entry(first, Some(last)).unwrap();
        model.reorder_entry(last, None).unwrap();
        assert_eq!(model, previous);
    }

    #[test]
    fn loaded_group_names_use_the_same_duplicate_rules_as_storage() {
        for name in ["  Group", "Group  ", "  Group  ", "\u{3000}Group\u{3000}"] {
            let mut vault = VaultSnapshot::new_empty();
            for name in [name, "Other"] {
                crate::test_support::add_group(&mut vault, name);
            }
            vault.validate().unwrap();
            let mut model = VaultModel::from_snapshot(&vault);
            let original = model.clone();
            let other = model.groups[2].id;
            let duplicate = name.to_uppercase();
            assert_eq!(
                model.add_group(&duplicate),
                Err(GroupEditError::DuplicateName)
            );
            assert_eq!(
                model.rename_group(other, &duplicate),
                Err(GroupEditError::DuplicateName)
            );
            let id = model.groups[1].id;
            model.rename_group(id, name).unwrap();
            assert_eq!(model, original);
            let added = model.add_group("group").unwrap();
            assert_eq!(model.group_name(added), Some("group"));
            model.rename_group(other, " Changed ").unwrap();
            assert_eq!(model.group_name(other), Some(" Changed "));
            model.snapshot().validate().unwrap();
        }
    }

    #[test]
    fn batch_move_excludes_any_destination_already_containing_a_selected_record() {
        let mut model = empty_model();
        let group = model.add_group("Common").unwrap();
        let to = model.add_group("Target").unwrap();
        let source = model.default_group();
        let a = model.add_test_entry("A", "", source);
        let b = model.add_test_entry("B", "", source);
        // Deliberately make the display order the reverse of the UUID order.
        let (first, last) = (a.min(b), a.max(b));
        model.reorder_entry(last, Some(first)).unwrap();
        model.copy_entry_at(model.entry_slot(first), group).unwrap();
        let selected = BTreeSet::from([last, first]);
        let before = model.snapshot();
        assert!(
            model
                .move_selected(&before, source, group, &selected)
                .unwrap()
                .is_none()
        );
        assert!(
            model
                .move_selected(&before, source, source, &selected)
                .unwrap()
                .is_none()
        );
        let candidate = model
            .move_selected(&before, source, to, &selected)
            .unwrap()
            .unwrap();
        assert_eq!(model.snapshot(), before);
        candidate.validate().unwrap();
        model.apply_snapshot(&candidate);
        assert_eq!(model.filtered(to, "", false), [last, first]);
        assert_eq!(model.filtered(group, "", false), [first]);
        assert_eq!(model.snapshot(), candidate);
    }

    #[test]
    fn search_keeps_same_names_in_tab_order_and_ignores_notes_and_codes() {
        let mut model = empty_model();
        let a = model.add_group("A").unwrap();
        let b = model.add_group("B").unwrap();
        let first = model.add_test_entry("旅行者Alpha", "", b);
        model.add_test_entry("Other", "alpha", a);
        let last = model.add_test_entry("旅行者Alpha", "only-in-description", a);
        let token = model.change_token();
        assert_eq!(
            model.filtered(model.default_group(), "  ALPHA ", true),
            vec![last, first]
        );
        assert_eq!(model.filtered(b, "旅行者", true), vec![last, first]);
        assert!(
            model
                .filtered(model.default_group(), "only-in-description", true)
                .is_empty()
        );
        let secret = &model.entry(first).unwrap().record.secret;
        let code = bnauth_core::totp(secret, 1_700_000_000_000).unwrap();
        assert!(
            model
                .filtered(model.default_group(), &code, true)
                .is_empty()
        );
        assert_eq!(model.change_token(), token);
        model.move_group(b, -1).unwrap();
        assert_ne!(model.change_token(), token);
        assert_eq!(
            model.filtered(model.default_group(), "alpha", true),
            vec![first, last]
        );
    }

    #[test]
    fn copy_reuses_data_but_allows_independent_order_and_removal() {
        let mut model = empty_model();
        let other = model.add_group("常用").unwrap();
        let first = model.add_test_entry("A", "", model.default_group());
        let second = model.add_test_entry("B", "", model.default_group());
        model.copy_entry_at(0, other).unwrap();
        model.copy_entry_at(1, other).unwrap();
        model.update_entry(first, "改名", "新備註").unwrap();
        let saved = model.snapshot();
        let sorted = model
            .reorder_entry_at(&saved, 1, other, 0)
            .unwrap()
            .unwrap();
        assert_eq!(model.snapshot(), saved);
        model.apply_snapshot(&sorted);
        assert_eq!(
            model.filtered(model.default_group(), "", false),
            [first, second]
        );
        assert_eq!(model.filtered(other, "", false), [second, first]);
        assert_eq!(model.filtered(model.default_group(), "改名", true), [first]);
        assert_eq!(model.entries.len(), 2);
        let candidate = model.snapshot_for_removal(&sorted, 0, model.default_group());
        candidate.validate().unwrap();
        model.apply_snapshot(&candidate);
        assert_eq!(model.snapshot(), candidate);
        assert_eq!(model.filtered(model.default_group(), "", false), [second]);
        assert_eq!(model.filtered(other, "", false), [second, first]);
        assert!(model.delete_entries(&[second]));
        assert_eq!(model.filtered(other, "", false), [first]);
        assert!(model.filtered(model.default_group(), "", false).is_empty());
        model.snapshot().validate().unwrap();
    }

    #[test]
    fn batch_deletion_preserves_surviving_ids_and_each_groups_display_order() {
        let mut model = VaultModel::test_fixture();
        let ids: Vec<_> = model.entries.iter().map(|e| e.record.id).collect();
        for row in [2, 4, 0, 3, 1, 6] {
            model.copy_entry_at(row, model.groups[1].id).unwrap();
        }
        for deleted in [&[0, 2, 4, 10, 19, 28][..], &[7, 8, 12, 26], &[1, 6, 27]] {
            let current = model.snapshot();
            let selected: Vec<_> = deleted.iter().map(|&i| ids[i]).collect();
            let saved = model.snapshot_for_deletion(&current, &selected);
            saved.validate().unwrap();
            let expected: Vec<_> = model
                .groups
                .iter()
                .map(|group| {
                    let mut ids = model.filtered(group.id, "", false);
                    ids.retain(|id| !selected.contains(id));
                    (group.id, ids)
                })
                .collect();
            model.apply_snapshot(&saved);
            assert_eq!(model.snapshot(), saved);
            for (group, ids) in expected {
                assert_eq!(model.filtered(group, "", false), ids);
            }
        }
    }

    #[test]
    fn larger_groups_allow_copy_and_batch_move_in_source_order() {
        let mut vault = VaultSnapshot::new_empty();
        for i in 1..50 {
            crate::test_support::add_group(&mut vault, &format!("G{i}"));
        }
        for i in 0..1000 {
            crate::test_support::add_sample(&mut vault, i % 5, "同名", "");
        }
        let mut model = VaultModel::from_snapshot(&vault);
        let a = model.entries[0].record.id;
        let b = model.entries[5].record.id;
        model.copy_entry_at(1, model.default_group()).unwrap();
        let target = model.groups[49].id;
        assert_eq!(model.move_entries(&[b, a], target), Ok(2));
        assert_eq!(model.filtered(target, "", false), [a, b]);
        model.snapshot().validate().unwrap();
    }

    #[test]
    fn row_and_tab_reordering_preserve_identity_and_system_group() {
        let mut model = empty_model();
        let a = model.add_group("A").unwrap();
        let b = model.add_group("B").unwrap();
        let a1 = model.add_test_entry("A1", "", a);
        let a2 = model.add_test_entry("A2", "", a);
        let a3 = model.add_test_entry("A3", "", a);
        model.reorder_entry(a3, Some(a1)).unwrap();
        assert_eq!(model.filtered(a, "", false), vec![a3, a1, a2]);
        model.reorder_entry(a3, None).unwrap();
        assert_eq!(model.filtered(a, "", false), vec![a1, a2, a3]);
        model.move_group(b, -1).unwrap();
        assert_eq!(
            model
                .groups
                .iter()
                .map(|group| group.id)
                .collect::<Vec<_>>(),
            vec![model.default_group(), b, a]
        );
        let original = model.clone();
        model.move_group(b, -1).unwrap();
        model.move_group(a, 1).unwrap();
        assert_eq!(model, original);
    }
}

#[cfg(test)]
#[path = "snapshot_bridge_tests.rs"]
mod snapshot_bridge_tests;
