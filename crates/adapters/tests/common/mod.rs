use bnauth_core::{PreparedImport, Uuid, VaultSnapshot, parse_manual, prepare_import};
use std::{fs, path::PathBuf};

pub struct Directory(pub PathBuf);

impl Directory {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("BNAuth-test-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn vault(&self) -> PathBuf {
        self.0.join("BNAuth.bnauth")
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        // Only remove our own test directory, never a junction's target.
        let Ok(root) = fs::canonicalize(&self.0) else {
            return;
        };
        let Ok(parent) = fs::canonicalize(std::env::temp_dir()) else {
            return;
        };
        if root.parent() == Some(parent.as_path())
            && root.file_name() == self.0.file_name()
            && root
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("BNAuth-test-"))
            && fs::symlink_metadata(&self.0).is_ok_and(|meta| !meta.file_type().is_symlink())
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

// RFC 6238's public SHA-1 test key.
pub const RFC_KEY: &str = "3132333435363738393031323334353637383930";
pub const CODES: (&str, &str) = ("US-1234-5678-9012", "AbCd123456");

pub fn sample<'a>(
    vault: &VaultSnapshot,
    group: usize,
    name: &'a str,
    note: &'a str,
    (serial, restore): (&str, &str),
) -> PreparedImport<'a> {
    let material = parse_manual(RFC_KEY, serial, restore).unwrap();
    prepare_import(vault, name, note, vault.groups[group].id, material).unwrap()
}
