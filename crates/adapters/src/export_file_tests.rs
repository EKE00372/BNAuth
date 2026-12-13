use super::*;
use crate::common::Directory;

fn stage_export(path: &Path, bytes: &[u8]) -> ExportTemporary {
    let mut temporary = ExportTemporary::create(path).unwrap();
    temporary.file_mut().write_all(bytes).unwrap();
    temporary.file_mut().sync_all().unwrap();
    temporary
}

#[test]
fn verified_export_blocks_replacement_and_survives_cleanup_after_install() {
    let directory = Directory::new();
    let path = directory.0.join("owned.tmp");
    let destination = directory.0.join("匯出.xml");
    let other = directory.0.join("other.tmp");
    fs::write(&destination, b"old export").unwrap();
    fs::write(&other, b"ordinary other file").unwrap();
    let bytes = b"verified new export";
    let mut temporary = stage_export(&path, bytes);
    temporary.verify(bytes).unwrap();
    assert!(fs::write(&path, b"another write").is_err());
    assert!(fs::rename(&path, directory.0.join("renamed.tmp")).is_err());
    assert!(fs::rename(&other, &path).is_err());
    assert!(fs::remove_file(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);

    temporary
        .install(destination.file_name().unwrap().to_str().unwrap(), true)
        .unwrap();
    assert!(!path.exists());
    assert_eq!(fs::read(&destination).unwrap(), bytes);
    assert!(fs::write(&destination, b"concurrent write").is_err());
    assert!(fs::rename(&destination, directory.0.join("moved.xml")).is_err());
    // Simulate the cleanup requested when the installed path cannot be queried.
    let mut cleanup = ExportCleanup::default();
    temporary.cleanup_after_failure(&mut cleanup);
    assert!(cleanup.pending.is_none());
    drop(temporary);
    assert_eq!(fs::read(&destination).unwrap(), bytes);
    fs::write(&destination, b"ordinary later edit").unwrap();
    assert_eq!(fs::read(&destination).unwrap(), b"ordinary later edit");
    assert_eq!(fs::read(&other).unwrap(), b"ordinary other file");
}

fn junction(alias: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/V:OFF", "/C"])
        .env("BNAUTH_TEST_JUNCTION_LINK", alias)
        .env("BNAUTH_TEST_JUNCTION_TARGET", target)
        .raw_arg(r#"mklink /J "%BNAUTH_TEST_JUNCTION_LINK%" "%BNAUTH_TEST_JUNCTION_TARGET%""#)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "junction creation failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn retarget_junction(directory: &Directory, alias: &Path, target: &Path) {
    assert_eq!(alias.parent(), Some(directory.0.as_path()));
    assert!(
        fs::symlink_metadata(alias)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    fs::remove_dir(alias).unwrap();
    junction(alias, target);
}

fn linked_parents(directory: &Directory) -> (PathBuf, PathBuf, PathBuf) {
    let selected = directory.0.join("selected");
    let unselected = directory.0.join("unselected");
    let alias = directory.0.join("alias");
    fs::create_dir(&selected).unwrap();
    fs::create_dir(&unselected).unwrap();
    junction(&alias, &selected);
    (selected, unselected, alias)
}

#[test]
fn retargeting_the_selected_parent_cannot_replace_an_unselected_destination() {
    let directory = Directory::new();
    let (selected, unselected, alias) = linked_parents(&directory);
    let filename = "完整備份.bnauth";
    fs::write(selected.join(filename), b"original selected file").unwrap();
    fs::write(unselected.join(filename), b"unselected sentinel").unwrap();
    let bytes = b"verified new export";
    let mut temporary = stage_export(&alias.join("owned.tmp"), bytes);
    temporary.verify(bytes).unwrap();
    retarget_junction(&directory, &alias, &unselected);
    temporary.install(filename, true).unwrap();
    let installed = temporary.installed_path().unwrap();
    assert_eq!(
        installed,
        fs::canonicalize(selected.join(filename)).unwrap()
    );
    assert_eq!(fs::read(&installed).unwrap(), bytes);
    assert_eq!(
        fs::read(alias.join(filename)).unwrap(),
        b"unselected sentinel"
    );
    assert!(fs::write(selected.join(filename), b"concurrent write").is_err());
    drop(temporary);
    assert_eq!(fs::read(selected.join(filename)).unwrap(), bytes);
    assert_eq!(
        fs::read(unselected.join(filename)).unwrap(),
        b"unselected sentinel"
    );
    assert!(!selected.join("owned.tmp").exists());
    assert!(!unselected.join("owned.tmp").exists());
}

#[test]
fn public_export_returns_the_installed_physical_path_after_the_selected_alias_changes() {
    let directory = Directory::new();
    let (selected, unselected, alias) = linked_parents(&directory);
    let filename = "繁體標題.xml";
    fs::write(unselected.join(filename), b"unselected sentinel").unwrap();
    let bytes = b"new XML export";
    let installed = write(
        &alias.join("BNAuth.bnauth"),
        "繁體標題",
        Format::WinAuth2Xml,
        bytes,
    )
    .unwrap();
    assert_eq!(
        installed,
        fs::canonicalize(selected.join(filename)).unwrap()
    );
    retarget_junction(&directory, &alias, &unselected);
    assert_eq!(fs::read(&installed).unwrap(), bytes);
    assert_eq!(
        fs::read(alias.join(filename)).unwrap(),
        b"unselected sentinel"
    );
    assert_eq!(fs::read_dir(&selected).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&unselected).unwrap().count(), 1);
}

#[test]
fn basename_only_exports_and_relative_primary_protection_work_from_the_current_directory() {
    const CHILD: &str = "BNAUTH_EXPORT_BASENAME_TEST_CHILD";
    fn check(root: &Path, primary: &Path) {
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
        fs::write(primary, b"protected primary").unwrap();
        for (stem, format, name) in [
            ("繁體標題", Format::WinAuth2Xml, "繁體標題.xml"),
            ("遊戲分組", Format::Group, "遊戲分組.bnauth"),
            ("完整備份", Format::Full, "完整備份.bnauth"),
            ("alias", Format::AliasJson, "alias.json"),
        ] {
            let installed = write(primary, stem, format, b"new export").unwrap();
            assert!(installed.is_absolute());
            assert_eq!(installed, fs::canonicalize(root.join(name)).unwrap());
            assert_eq!(fs::read(installed).unwrap(), b"new export");
        }
        let numbered = write(primary, "bnauth", Format::Full, b"backup").unwrap();
        assert_eq!(numbered.file_name().unwrap(), "bnauth(2).bnauth");
        assert!(write(primary, r".\BNAuth", Format::Full, b"overwrite").is_err());
        assert_eq!(fs::read(primary).unwrap(), b"protected primary");
        assert_eq!(fs::read_dir(root).unwrap().count(), 6);
    }

    // Only the child runs in a different current directory.
    if let Some(directory) = std::env::var_os(CHILD) {
        let current = fs::canonicalize(".").unwrap();
        assert_eq!(current, fs::canonicalize(directory).unwrap());
        assert_eq!(
            current.parent().unwrap(),
            fs::canonicalize(std::env::temp_dir()).unwrap()
        );
        assert!(
            current
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("BNAuth-test-")
        );
        check(&current, Path::new("BNAuth.bnauth"));
        return;
    }

    let absolute = Directory::new();
    let root = fs::canonicalize(&absolute.0).unwrap();
    check(&root, &root.join("BNAuth.bnauth"));

    let directory = Directory::new();
    let thread = std::thread::current();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", thread.name().unwrap(), "--nocapture"])
        .env(CHILD, &directory.0)
        .current_dir(&directory.0)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "basename export child failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(directory.0.join("完整備份.bnauth").exists());
}

#[test]
fn rooted_creation_and_primary_protection_use_the_bound_parent_after_alias_retarget() {
    let directory = Directory::new();
    let (selected, unselected, alias) = linked_parents(&directory);
    let primary = selected.join("BNAuth.bnauth");
    fs::write(&primary, b"protected primary").unwrap();
    let bound = ExportDirectory::open(&alias).unwrap();
    retarget_junction(&directory, &alias, &unselected);
    let mut file = bound
        .create(std::ffi::OsStr::new("private.tmp"), false)
        .unwrap();
    file.write_all(b"sensitive export bytes").unwrap();
    file.sync_all().unwrap();
    assert!(selected.join("private.tmp").exists());
    assert!(!unselected.join("private.tmp").exists());
    drop(file);
    retarget_junction(&directory, &alias, &selected);
    let backup = write(&alias.join("BNAuth.bnauth"), "BNAuth", Format::Full, b"new").unwrap();
    assert_eq!(
        backup,
        fs::canonicalize(selected.join("BNAuth(2).bnauth")).unwrap()
    );
    assert_eq!(fs::read(&primary).unwrap(), b"protected primary");
}

#[test]
fn an_open_parent_cannot_be_renamed_and_replaced_until_installation_finishes() {
    let directory = Directory::new();
    let selected = directory.0.join("selected");
    let moved = directory.0.join("moved");
    fs::create_dir(&selected).unwrap();
    let destination = selected.join("驗證器.xml");
    fs::write(&destination, b"selected old export").unwrap();
    let mut temporary = stage_export(&selected.join("owned.tmp"), b"new export");
    temporary.verify(b"new export").unwrap();
    assert!(fs::rename(&selected, &moved).is_err());
    assert!(fs::create_dir(&selected).is_err());
    temporary
        .install(destination.file_name().unwrap().to_str().unwrap(), true)
        .unwrap();
    drop(temporary);
    fs::rename(&selected, &moved).unwrap();
    fs::create_dir(&selected).unwrap();
    fs::write(&destination, b"replacement sentinel").unwrap();
    assert_eq!(fs::read(&destination).unwrap(), b"replacement sentinel");
    assert_eq!(fs::read(moved.join("驗證器.xml")).unwrap(), b"new export");
}

#[test]
fn exports_retain_destination_dacl_and_inheritance_or_use_directory_defaults() {
    use std::os::windows::process::CommandExt;
    let directory = Directory::new();
    let acl = directory.0.join("access.rules");
    let icacls = |path: &Path, action: &str, arg: Option<&std::ffi::OsStr>| {
        let output = std::process::Command::new("icacls.exe")
            .arg(path)
            .arg(action)
            .args(arg)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "icacls {action} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let read_dacl = |path: &Path| {
        icacls(path, "/save", Some(acl.as_os_str()));
        let saved = fs::read(&acl).unwrap();
        fs::remove_file(&acl).unwrap();
        saved
    };
    let primary = directory.vault();
    let format = Format::AliasJson;
    let path = directory.0.join(ALIAS_FILENAME);
    fs::write(&path, b"reference").unwrap();
    let defaults = read_dacl(&path);
    fs::remove_file(&path).unwrap();
    write(&primary, "", format, b"new file").unwrap();
    assert_eq!(read_dacl(&path), defaults);

    let original = fs::metadata(&path).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&path, locked).unwrap();
    let blocked = write_with_cleanup(&mut ExportCleanup::default(), &primary, "", format, || {
        Err::<Vec<u8>, _>("encoded a read-only destination".into())
    });
    fs::set_permissions(&path, original).unwrap();
    assert_eq!(
        blocked.unwrap_err(),
        ErrorCode::PermissionDenied.notice().to_string()
    );
    assert_eq!(fs::read(&path).unwrap(), b"new file");
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);

    // Explicitly deny anonymous read access only to this generated test file.
    icacls(&path, "/deny", Some(std::ffi::OsStr::new("*S-1-5-7:(R)")));
    let inherited = read_dacl(&path);
    assert_ne!(inherited, defaults);
    write(&primary, "", format, b"with inheritance").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"with inheritance");
    assert_eq!(read_dacl(&path), inherited);

    icacls(&path, "/inheritance:d", None);
    let protected = read_dacl(&path);
    assert_ne!(protected, inherited);
    write(&primary, "", format, b"without inheritance").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"without inheritance");
    assert_eq!(read_dacl(&path), protected);
    fs::remove_file(path).unwrap();
}

#[test]
fn retrying_a_locked_or_replaced_export_temporary_lists_the_path_before_encoding() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let directory = Directory::new();
    let primary = directory.vault();
    let mut cleanup = ExportCleanup::default();
    for format in [
        Format::WinAuth2Xml,
        Format::Group,
        Format::Full,
        Format::AliasJson,
    ] {
        let name = export_name("測試", format).unwrap();
        let path = directory.0.join(&name);
        let residue = directory
            .0
            .join(format!(".BNAuth-export-{}.tmp", uuid::Uuid::new_v4()));
        let mut temporary = stage_export(&residue, b"export part 1");
        assert!(temporary.verify(b"export part 0").is_err());
        assert!(temporary.verify(b"export part 1 and part 2").is_err());
        // Simulate the previous failure leaving its owned file behind.
        cleanup.pending = temporary.residue.take();
        drop(temporary.file.take());
        drop(temporary);
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&residue)
            .unwrap();
        assert!(residue.exists());
        let blocked = |cleanup: &mut ExportCleanup, code: ErrorCode| {
            let result = write_with_cleanup(
                cleanup,
                &primary,
                "測試",
                format,
                || -> Result<Vec<u8>, String> { panic!("cleanup must precede encoding") },
            );
            let expected = code.manual_delete(fs::canonicalize(&residue).unwrap().display());
            assert_eq!(result.unwrap_err(), expected.to_string());
            assert!(!path.exists());
        };
        blocked(&mut cleanup, ErrorCode::FileInUse);
        drop(locked);
        fs::rename(&residue, residue.with_extension("old")).unwrap();
        fs::write(&residue, b"unrelated").unwrap();
        blocked(&mut cleanup, ErrorCode::DeleteFailed);
        assert_eq!(fs::read(&residue).unwrap(), b"unrelated");
        fs::remove_file(&residue).unwrap();
        write_with_cleanup(&mut cleanup, &primary, "測試", format, || Ok(b"retry")).unwrap();
        assert!(cleanup.pending.is_none());
        assert_eq!(fs::read(&path).unwrap(), b"retry");
        fs::remove_file(path).unwrap();
    }
}
