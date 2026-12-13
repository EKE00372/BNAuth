//! Independently implemented platform adapters for BNAuth.
pub mod native;
pub mod storage;

pub use storage::{CommitOutcome, Repository};

mod battle_net;
pub mod create_bind;
pub mod email_recovery;
pub mod export_file;
#[cfg(windows)]
mod file_access;
pub mod time_sync;
pub mod winauth2;

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

use bnauth_core::ErrorCode;

fn operation_io_error(error: &std::io::Error, fallback: ErrorCode) -> ErrorCode {
    #[cfg(windows)]
    match error.raw_os_error() {
        Some(5 | 19) => return ErrorCode::PermissionDenied,
        Some(32 | 33) => return ErrorCode::FileInUse,
        Some(39 | 112) => return ErrorCode::DiskFull,
        _ => {}
    }
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
        std::io::ErrorKind::StorageFull => ErrorCode::DiskFull,
        _ => fallback,
    }
}

fn temp_cleanup_error(error: &std::io::Error) -> ErrorCode {
    operation_io_error(error, ErrorCode::FileInUse)
}

/// Format an I/O error for display without relying on Windows' localized code suffix.
pub fn io_error_detail(error: &std::io::Error) -> String {
    #[cfg(windows)]
    if let Some(code) = error.raw_os_error() {
        return format!("Windows error {}", code as u32);
    }
    error.to_string()
}

fn read_io_error(error: std::io::Error) -> String {
    operation_io_error(&error, ErrorCode::ReadFailed)
        .notice()
        .to_string()
}

fn write_io_error(error: std::io::Error) -> String {
    operation_io_error(&error, ErrorCode::WriteFailed)
        .notice()
        .to_string()
}

fn write_and_flush(
    file: &mut std::fs::File,
    bytes: &[u8],
    #[cfg(test)] before_flush: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    use std::io::Write;

    file.write_all(bytes).map_err(write_io_error)?;
    #[cfg(test)]
    before_flush()?;
    file.sync_all().map_err(write_io_error)
}

/// Use the caller's open handle. A backup can grow after the initial size check.
fn read_file_bytes(
    file: &mut std::fs::File,
    size: u64,
    report: fn(std::io::Error) -> String,
) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
    use std::io::{Read, Seek};

    let size = native::checked_file_size(size)?;
    file.rewind().map_err(report)?;
    let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(size));
    file.take(native::MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(report)?;
    native::checked_file_size(bytes.len() as u64)?;
    Ok(bytes)
}

fn verify_written_bytes(actual: &[u8], expected: &[u8]) -> Result<(), String> {
    if actual != expected {
        return Err(ErrorCode::WriteFailed.notice().to_string());
    }
    Ok(())
}
