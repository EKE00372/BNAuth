pub mod common;
use bnauth_adapters::{
    export_file::{self, Format},
    winauth2,
};
use bnauth_core::VaultSnapshot;
use common::{Directory, sample};
use std::fs;

#[test]
fn exports_unicode_file_numbers_existing_xml_and_never_overwrites_native_data() {
    let dir = Directory::new();
    let vault = VaultSnapshot::new_empty();
    let vault = sample(
        &vault,
        0,
        "測試 & 測試",
        "完整備註",
        ("US-1234-5678-9012", "AB12CD34EF"),
    )
    .candidate(&vault)
    .unwrap();
    let original = vault.clone();
    let xml = winauth2::encode(&vault.authenticators[0], None).unwrap();
    let native = dir.vault();
    fs::write(&native, b"original working data").unwrap();
    let export =
        || export_file::write(&native, "人工 匯出", Format::WinAuth2Xml, xml.as_bytes()).unwrap();
    let path = export();
    assert_eq!(path.file_name().unwrap(), "人工 匯出.xml");
    assert_eq!(fs::read_to_string(&path).unwrap(), xml.as_str());
    fs::write(&path, b"old export").unwrap();
    let next = export();
    assert_eq!(next.file_name().unwrap(), "人工 匯出(2).xml");
    assert_eq!(fs::read_to_string(next).unwrap(), xml.as_str());
    assert_eq!(fs::read(path).unwrap(), b"old export");
    assert_eq!(fs::read(&native).unwrap(), b"original working data");
    assert_eq!(vault, original);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
}

#[cfg(windows)]
#[test]
fn locked_destination_is_skipped_without_leaving_plaintext_temporary_files() {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    let dir = Directory::new();
    let path = dir.0.join("locked.xml");
    fs::write(&path, b"previous export").unwrap();
    let locked = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let saved =
        export_file::write(&dir.vault(), "locked", Format::WinAuth2Xml, b"<WinAuth />").unwrap();
    assert_eq!(saved.file_name().unwrap(), "locked(2).xml");
    assert_eq!(fs::read(saved).unwrap(), b"<WinAuth />");
    drop(locked);
    assert_eq!(fs::read(&path).unwrap(), b"previous export");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}
