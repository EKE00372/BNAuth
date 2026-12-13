//! Shared Windows handle operations for the vault and plaintext exports.
use crate::read_io_error;
use bnauth_core::ErrorCode;
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_DISPOSITION_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FileDispositionInfo,
    GetFileInformationByHandle, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW,
    SetFileInformationByHandle, VOLUME_NAME_GUID,
};

pub(super) fn open_directory(path: &Path, extra_access: u32, share: u32) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES | extra_access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    if handle_info(&file)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(file)
}

pub(super) fn ntfs_volume_flags(directory: &File) -> Result<u32, String> {
    let mut fsname = [0u16; 32];
    let mut flags = 0;
    if unsafe {
        GetVolumeInformationByHandleW(
            directory.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            fsname.as_mut_ptr(),
            fsname.len() as u32,
        )
    } == 0
    {
        return Err(read_io_error(io::Error::last_os_error()));
    }
    let end = fsname.iter().position(|&v| v == 0).unwrap_or(fsname.len());
    if String::from_utf16_lossy(&fsname[..end]) != "NTFS" {
        return Err(ErrorCode::UnsupportedFilesystem.notice().to_string());
    }
    Ok(flags)
}

pub(super) fn volume_directory_path(directory: &File) -> Result<PathBuf, String> {
    final_path(directory, VOLUME_NAME_GUID, "資料檔路徑過長。").map_err(|error| {
        if error.raw_os_error().is_some() {
            read_io_error(error)
        } else {
            error.to_string()
        }
    })
}

pub(super) fn handle_info(handle: &impl AsRawHandle) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

/// Delete the verified file by handle, since the path could name a different file.
pub(super) fn delete_open(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn final_path(
    handle: &impl AsRawHandle,
    volume: u32,
    too_long: &'static str,
) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 1024];
    loop {
        let length = unsafe {
            GetFinalPathNameByHandleW(
                handle.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                volume | FILE_NAME_NORMALIZED,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            return Ok(PathBuf::from(OsString::from_wide(&buffer[..length])));
        }
        if length > 32768 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, too_long));
        }
        buffer.resize(length + 1, 0);
    }
}

pub(super) fn temporary_access() -> (u32, u32) {
    use windows_sys::Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE},
        Storage::FileSystem::{DELETE, FILE_SHARE_READ, SYNCHRONIZE},
    };
    let access = GENERIC_READ | GENERIC_WRITE | DELETE | SYNCHRONIZE;
    (access, FILE_SHARE_READ)
}
