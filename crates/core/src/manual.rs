use crate::{PreparedImport, RecoveryTarget, Secret, Uuid, VaultSnapshot};

const RESTORE_CODE_LEN: usize = 10;
const DASHED_SERIAL_LEN: usize = 17;
pub const PACKED_KEY_LEN: usize = 40 + 2 * DASHED_SERIAL_LEN;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManualMaterial {
    pub secret: Secret,
    pub(crate) serial: Option<String>,
    pub(crate) restore_code: Option<String>,
}

/// Accept compact AA123456789012 or the exact AA-1234-5678-9012 shape.
pub fn normalize_serial(text: &str) -> Result<Option<String>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if !text.is_ascii() {
        return Err("序號格式應為AA-1234-5678-9012。".into());
    }
    let mut compact = if text.len() == DASHED_SERIAL_LEN {
        let bytes = text.as_bytes();
        if bytes[2] != b'-' || bytes[7] != b'-' || bytes[12] != b'-' {
            return Err("序號的分隔符位置無效。".into());
        }
        format!(
            "{}{}{}{}",
            &text[..2],
            &text[3..7],
            &text[8..12],
            &text[13..]
        )
    } else if text.len() == DASHED_SERIAL_LEN - 3 {
        text.to_owned()
    } else {
        return Err("序號格式應為AA-1234-5678-9012。".into());
    };
    if !compact.as_bytes()[..2].iter().all(u8::is_ascii_alphabetic)
        || !compact.as_bytes()[2..].iter().all(u8::is_ascii_digit)
    {
        return Err("序號必須為兩個英文字母及十二位數字。".into());
    }
    compact.make_ascii_uppercase();
    Ok(Some(compact))
}

fn dashed_serial(serial: &str) -> String {
    format!(
        "{}-{}-{}-{}",
        &serial[..2],
        &serial[2..6],
        &serial[6..10],
        &serial[10..]
    )
}

pub fn format_serial_input(serial: &str) -> Result<Option<String>, String> {
    Ok(normalize_serial(serial)?.as_deref().map(dashed_serial))
}

pub fn display_serial(serial: &str) -> String {
    format_serial_input(serial)
        .ok()
        .flatten()
        .unwrap_or_else(|| serial.to_owned())
}

/// Format a submitted recovery field only when the entered value is valid.
pub struct SubmittedSerial(pub(crate) String);

pub fn submit_serial_input(
    serial: &mut String,
    required: bool,
) -> Result<Option<SubmittedSerial>, String> {
    let compact = normalize_serial(serial)?;
    if let Some(value) = compact.as_deref() {
        *serial = dashed_serial(value);
    } else if required {
        return Err("請輸入序號。".into());
    }
    Ok(compact.map(SubmittedSerial))
}

fn material_format_error(field: &str, hint: &str) -> String {
    format!("{field}格式不正確。{hint}")
}

/// Validate without changing the case of a code in an existing file.
pub fn validate_restore(code: &str) -> Result<(), String> {
    if code.len() != RESTORE_CODE_LEN || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(material_format_error(
            "還原碼",
            "請輸入 10 位半形英文字母或數字。",
        ));
    }
    Ok(())
}

pub fn submit_restore_input(code: &mut str, required: bool) -> Result<(), String> {
    if code.is_empty() && !required {
        return Ok(());
    }
    validate_restore(code)?;
    code.make_ascii_uppercase();
    Ok(())
}

pub fn parse_manual(input: &str, serial: &str, restore: &str) -> Result<ManualMaterial, String> {
    ManualMaterial::from_key(input)?
        .with_fields(normalize_serial(serial)?.map(SubmittedSerial), restore)
}

impl ManualMaterial {
    pub fn from_key(input: &str) -> Result<Self, String> {
        let input = input.trim();
        if !matches!(input.len(), 40 | PACKED_KEY_LEN) || !input.is_char_boundary(40) {
            return Err(material_format_error("密鑰", ""));
        }
        let secret =
            Secret::from_hex(&input[..40]).map_err(|_| material_format_error("密鑰", ""))?;
        let embedded = if input.len() == PACKED_KEY_LEN {
            let mut bytes = [0; DASHED_SERIAL_LEN];
            for (byte, pair) in bytes
                .iter_mut()
                .zip(input.as_bytes()[40..].as_chunks::<2>().0)
            {
                *byte = (crate::secret::nibble(pair[0])
                    .map_err(|_| material_format_error("密鑰", ""))?
                    << 4)
                    | crate::secret::nibble(pair[1])
                        .map_err(|_| material_format_error("密鑰", ""))?;
            }
            let value =
                std::str::from_utf8(&bytes).map_err(|_| "74位資料的序號不是有效ASCII文字。")?;
            let normalized = normalize_serial(value)?;
            if normalized.is_none() {
                return Err("74位資料缺少有效序號。".into());
            }
            normalized
        } else {
            None
        };
        Ok(Self {
            secret,
            serial: embedded,
            restore_code: None,
        })
    }

    pub fn embedded_serial_display(&self) -> Option<String> {
        self.serial.as_deref().map(dashed_serial)
    }

    pub fn with_fields(
        mut self,
        serial: Option<SubmittedSerial>,
        restore: &str,
    ) -> Result<Self, String> {
        if let (Some(a), Some(b)) = (&self.serial, &serial)
            && a != &b.0
        {
            return Err("74位資料內的序號與手填序號不同，請先核對。".into());
        }
        self.restore_code = if restore.trim().is_empty() {
            None
        } else {
            validate_restore(restore)?;
            Some(restore.to_owned())
        };
        self.serial = self.serial.or_else(|| serial.map(|s| s.0));
        Ok(self)
    }
}

/// Direct callers do not have the desktop's key and alias indexes.
pub(crate) fn check_recovery(
    vault: &VaultSnapshot,
    secret: &Secret,
    alias: &str,
) -> Result<(), String> {
    for existing in vault.authenticators.iter() {
        if existing.secret == *secret {
            return Err("此密鑰已存在，無法重複新增。".into());
        }
        if !alias.is_empty() && existing.alias == alias {
            return Err("此別名已被使用。".into());
        }
    }
    Ok(())
}

/// Preview one key against the committed vault without creating a stored record.
/// The caller must confirm the preview and submit its candidate through Repository.
pub fn prepare_import<'a>(
    vault: &VaultSnapshot,
    name: &'a str,
    description: &'a str,
    group: Uuid,
    material: ManualMaterial,
) -> Result<PreparedImport<'a>, String> {
    let target = RecoveryTarget {
        name,
        description,
        alias: "",
        group,
    };
    check_recovery(vault, &material.secret, target.alias)?;
    let preview = target.prepare(vault)?.manual_preview(material);
    Ok(PreparedImport { preview, target })
}
