use crate::{
    Authenticator, ManualMaterial, Secret, Uuid, VaultSnapshot,
    manual::{check_recovery, validate_restore},
    normalize_serial, validate_alias, validate_description, validate_entry_name,
};
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct RecoveryMaterial {
    serial: String,
    restore_code: Zeroizing<String>,
}

impl RecoveryMaterial {
    pub fn new(serial: &str, restore_code: &str) -> Result<Self, String> {
        let serial = normalize_serial(serial)?.ok_or("請輸入序號。")?;
        Self::from_submitted_serial(crate::SubmittedSerial(serial), restore_code)
    }

    pub fn from_submitted_serial(
        serial: crate::SubmittedSerial,
        restore_code: &str,
    ) -> Result<Self, String> {
        validate_restore(restore_code)?;
        Ok(Self {
            serial: serial.0,
            restore_code: Zeroizing::new(restore_code.to_owned()),
        })
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub fn restore_code(&self) -> &str {
        self.restore_code.as_str()
    }
}

#[derive(Clone, Copy)]
pub struct RecoveryTarget<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub alias: &'a str,
    pub group: Uuid,
}

impl RecoveryTarget<'_> {
    pub fn validate(&self, vault: &VaultSnapshot) -> Result<(), String> {
        validate_entry_name(self.name)?;
        validate_description(self.description)?;
        validate_alias(self.alias)?;
        if !vault.groups.iter().any(|group| group.id == self.group) {
            return Err("目標分組已不存在。".into());
        }
        Ok(())
    }

    pub fn prepare(&self, vault: &VaultSnapshot) -> Result<RecoveryDestination, String> {
        self.validate(vault)?;
        Ok(RecoveryDestination {
            base_version: (vault.vault_id, vault.revision),
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryDestination {
    base_version: (Uuid, u64),
}

impl RecoveryDestination {
    /// Recovery callers check the key against their index before constructing a preview.
    pub fn manual_preview(self, material: ManualMaterial) -> ImportPreview {
        ImportPreview {
            destination: self,
            secret: material.secret,
            serial: material.serial,
            restore_code: material.restore_code.map(Zeroizing::new),
        }
    }

    pub fn check_vault(&self, vault: &VaultSnapshot) -> Result<(), String> {
        if (vault.vault_id, vault.revision) != self.base_version {
            return Err("恢復時使用的資料庫已變更。".into());
        }
        Ok(())
    }

    pub fn preview(
        self,
        vault: &VaultSnapshot,
        material: RecoveryMaterial,
        secret: Secret,
    ) -> Result<ImportPreview, String> {
        self.check_vault(vault)?;
        Ok(ImportPreview {
            destination: self,
            secret,
            serial: Some(material.serial),
            restore_code: Some(material.restore_code),
        })
    }
}

/// A reviewed authenticator. Its record is created on confirmation.
#[derive(Clone, PartialEq, Eq)]
pub struct ImportPreview {
    destination: RecoveryDestination,
    pub secret: Secret,
    serial: Option<String>,
    restore_code: Option<Zeroizing<String>>,
}

impl ImportPreview {
    /// Apply the final form values and create one record at the time of confirmation.
    pub fn confirm(
        &self,
        vault: &VaultSnapshot,
        target: RecoveryTarget<'_>,
    ) -> Result<VaultSnapshot, String> {
        self.destination.check_vault(vault)?;
        target.validate(vault)?;
        let order = vault
            .group_memberships
            .iter()
            .filter(|link| link.group_id == target.group)
            .count() as u32;
        let mut candidate = vault.clone();
        let record = self.record(target.name, target.description, target.alias);
        candidate.append_authenticator(record, target.group, order);
        Ok(candidate)
    }

    pub fn record(&self, name: &str, description: &str, alias: &str) -> Authenticator {
        crate::AuthenticatorRecord {
            id: Uuid::new_v4(),
            alias: alias.to_owned(),
            name: name.to_owned(),
            description: description.to_owned(),
            secret: self.secret.clone(),
            serial: self.serial.clone(),
            restore_code: self
                .restore_code
                .as_ref()
                .map(|code| code.as_str().to_owned()),
            digits: 8,
            algorithm: "SHA1".into(),
            period_secs: 30,
        }
        .into()
    }
}

/// A preview paired with the caller's initial labels for a direct import.
/// Editable forms keep only the preview and supply their current labels on confirmation.
pub struct PreparedImport<'a> {
    pub preview: ImportPreview,
    pub(crate) target: RecoveryTarget<'a>,
}

impl PreparedImport<'_> {
    pub fn candidate(&self, vault: &VaultSnapshot) -> Result<VaultSnapshot, String> {
        self.preview.confirm(vault, self.target)
    }

    pub fn record(&self) -> Authenticator {
        self.preview
            .record(self.target.name, self.target.description, self.target.alias)
    }
}

pub fn prepare_recovery<'a>(
    vault: &VaultSnapshot,
    target: RecoveryTarget<'a>,
    material: &RecoveryMaterial,
    secret: &Secret,
) -> Result<PreparedImport<'a>, String> {
    let destination = target.prepare(vault)?;
    check_recovery(vault, secret, target.alias)?;
    let preview = destination.preview(vault, material.clone(), secret.clone())?;
    Ok(PreparedImport { preview, target })
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
