pub mod common;
use bnauth_adapters::storage::Repository;
use bnauth_core::{VaultSnapshot, parse_manual, prepare_group_import, prepare_import, totp};
use common::{Directory, RFC_KEY};
use std::fs;

#[test]
fn manual_import_reopen_copy_and_metadata_edit_keep_one_record_for_two_groups() {
    let dir = Directory::new();
    let original_dir = dir.0.join("來源 有愛");
    let copied_dir = dir.0.join("攜帶 副本");
    fs::create_dir_all(&original_dir).unwrap();
    fs::create_dir(&copied_dir).unwrap();
    let path = original_dir.join("BNAuth.bnauth");
    let (mut repo, _) = Repository::open(path.clone()).unwrap();
    let empty = repo.commit(&VaultSnapshot::new_empty()).unwrap().snapshot;
    let key = RFC_KEY;
    let mut restore = "AbCd123456".to_owned();
    bnauth_core::submit_restore_input(&mut restore, false).unwrap();
    let first = prepare_import(
        &empty,
        "繁體 / Кириллица / Latin",
        "備註",
        empty.groups[0].id,
        parse_manual(key, "US-1234-5678-9012", &restore).unwrap(),
    )
    .unwrap();
    let imported = repo
        .commit(&first.candidate(&empty).unwrap())
        .unwrap()
        .snapshot;
    assert_eq!(
        totp(&imported.authenticators[0].secret, 59_000).unwrap(),
        "94287082"
    );
    let serial_hex: String = b"US-1234-5678-9012"
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let duplicate = prepare_import(
        &imported,
        "重複項目的名稱",
        "重複項目的備註",
        empty.groups[0].id,
        parse_manual(&format!("{key}{serial_hex}"), "", &restore).unwrap(),
    );
    assert!(duplicate.is_err());
    let backup = imported.export_group(imported.groups[0].id).unwrap();
    let preview = prepare_group_import(&imported, &backup).unwrap();
    let shared = repo.commit(&preview.into_candidate()).unwrap().snapshot;
    assert_eq!(shared.authenticators.len(), 1);
    assert_eq!(shared.group_memberships.len(), 2);
    let added = &shared.authenticators[0];
    assert_eq!(added, &imported.authenticators[0]);
    assert_eq!(added.serial.as_deref(), Some("US123456789012"));
    drop(repo);
    let (repo, reopened) = Repository::open(path.clone()).unwrap();
    assert_eq!(reopened.as_ref(), Some(&shared));
    drop(repo);
    fs::copy(path, copied_dir.join("BNAuth.bnauth")).unwrap();
    let (mut portable, copied) = Repository::open(copied_dir.join("BNAuth.bnauth")).unwrap();
    let mut changed = copied.unwrap();
    assert_eq!(changed, shared);
    changed.authenticators[0].name = "改名後仍為同一個驗證器".into();
    changed.authenticators[0].description.clear();
    changed.authenticators[0].alias = "新別名-A".into();
    let edited = portable.commit(&changed).unwrap().snapshot;
    changed.revision += 1;
    assert_eq!(edited, changed);
    for group in edited.groups.iter() {
        let backup = edited.export_group(group.id).unwrap();
        assert_eq!(backup.authenticators, edited.authenticators);
        assert_eq!(backup.authenticators[0].alias, "新別名-A");
    }
    assert_eq!(edited.authenticators[0].id, added.id);
    assert_eq!(
        edited.authenticators[0].restore_code.as_deref(),
        Some("ABCD123456")
    );
    assert_eq!(
        totp(&edited.authenticators[0].secret, 59_000).unwrap(),
        "94287082"
    );
}
