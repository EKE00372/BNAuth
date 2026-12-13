//! Verified exports in the application directory and native backup selection.
#[cfg(windows)]
use crate::{file_access, operation_io_error, storage::FileIdentity, temp_cleanup_error};
use crate::{read_file_bytes, write_io_error};
use bnauth_core::ErrorCode;
#[cfg(windows)]
use bnauth_core::OperationError;
#[cfg(any(test, not(windows)))]
use std::fs;
#[cfg(test)]
use std::io::Write;
use std::{
    fs::File,
    path::{Path, PathBuf},
};

pub const GROUP_IMPORT_TITLE: &str = "匯入單組備份";
pub const FULL_RESTORE_TITLE: &str = "還原完整備份";
pub const ALIAS_FILENAME: &str = "alias.json";
#[cfg(windows)]
const LOCAL_EXPORT_NOTICE: &str = "僅支援匯出到本機磁碟，請將 BNAuth 資料夾移至本機磁碟。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    WinAuth2Xml,
    Group,
    Full,
    AliasJson,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::WinAuth2Xml => "xml",
            Self::Group | Self::Full => "bnauth",
            Self::AliasJson => "json",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::WinAuth2Xml => "匯出 WinAuth2 XML",
            Self::Group => "匯出此分組",
            Self::Full => "備份完整資料庫",
            Self::AliasJson => "匯出別名資料表",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::WinAuth2Xml => "XML",
            Self::Group => "分組檔",
            Self::Full => "完整備份",
            Self::AliasJson => "別名資料表",
        }
    }
}

fn invalid_char(ch: char) -> bool {
    ch.is_control() || "<>:\"/\\|?*".contains(ch)
}

fn filename_stem(name: &str, fallback: &str) -> String {
    let mut title = String::new();
    let mut units = 0;
    for ch in name.chars() {
        if units + ch.len_utf16() > 100 {
            break;
        }
        units += ch.len_utf16();
        title.push(if invalid_char(ch) { '_' } else { ch });
    }
    let title = title.trim().trim_end_matches(['.', ' ']);
    let title = if title.is_empty() { fallback } else { title };
    if is_reserved_filename(title) {
        format!("_{title}")
    } else {
        title.to_owned()
    }
}

pub(crate) fn suggested_xml_filename(name: &str) -> String {
    format!("{}.xml", filename_stem(name, "驗證器"))
}

fn dated_stem(name: &str, (year, month, day): (u16, u16, u16)) -> String {
    let title = filename_stem(name, "分組");
    format!("{title}-{:02}{month:02}{day:02}", year % 100)
}

pub fn suggested_backup_filename(name: &str, date: (u16, u16, u16)) -> String {
    format!("{}.bnauth", dated_stem(name, date))
}

pub fn suggested_stem(format: Format, name: &str) -> String {
    match format {
        Format::WinAuth2Xml => filename_stem(name, "驗證器"),
        Format::AliasJson => "alias".into(),
        Format::Full | Format::Group => {
            #[cfg(windows)]
            {
                let mut date = windows_sys::Win32::Foundation::SYSTEMTIME::default();
                unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut date) };
                dated_stem(name, (date.wYear, date.wMonth, date.wDay))
            }
            #[cfg(not(windows))]
            filename_stem(name, "分組")
        }
    }
}

/// Device-name stems that require protection in ordinary Windows paths.
pub fn is_reserved_filename(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

pub fn write(primary: &Path, stem: &str, format: Format, bytes: &[u8]) -> Result<PathBuf, String> {
    write_with_cleanup(&mut ExportCleanup::default(), primary, stem, format, || {
        Ok(bytes)
    })
}

/// A failed cleanup must be resolved before creating the next temporary.
#[derive(Default)]
pub struct ExportCleanup {
    #[cfg(windows)]
    pending: Option<PendingExport>,
}

fn export_name(stem: &str, format: Format) -> Result<String, String> {
    if format == Format::AliasJson {
        return Ok(ALIAS_FILENAME.to_owned());
    }
    if stem.trim().is_empty()
        || stem.ends_with(['.', ' '])
        || stem.chars().any(invalid_char)
        || is_reserved_filename(stem)
    {
        return Err("檔名無效，請修改檔名。".into());
    }
    let name = format!("{stem}.{}", format.extension());
    if name.encode_utf16().count() > 255 {
        return Err("檔名過長，請縮短檔名。".into());
    }
    Ok(name)
}

#[cfg(windows)]
fn directory_error(error: std::io::Error) -> String {
    let code = operation_io_error(&error, ErrorCode::WriteFailed);
    if code == ErrorCode::PermissionDenied {
        code.with_detail("請將 BNAuth 資料夾移至可寫入的位置後再匯出。")
            .to_string()
    } else {
        code.notice().to_string()
    }
}

/// The application supplies the primary path. Only a single filename stem comes from the editor.
pub fn write_with_cleanup<B: AsRef<[u8]>>(
    cleanup: &mut ExportCleanup,
    primary: &Path,
    stem: &str,
    format: Format,
    encode: impl FnOnce() -> Result<B, String>,
) -> Result<PathBuf, String> {
    let mut name = export_name(stem, format)?;
    let directory = primary
        .parent()
        .ok_or_else(|| ErrorCode::WriteFailed.notice().to_string())?;
    let fixed = format == Format::AliasJson;
    #[cfg(windows)]
    let (parent, target) = {
        use std::path::{Component, Prefix};
        use windows_sys::Win32::Storage::FileSystem::{FILE_ADD_FILE, FILE_ATTRIBUTE_READONLY};
        if matches!(directory.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
        {
            return Err(LOCAL_EXPORT_NOTICE.into());
        }
        let parent =
            ExportDirectory::open_with_access(directory, FILE_ADD_FILE).map_err(directory_error)?;
        if parent.is_remote().map_err(write_io_error)? {
            return Err(LOCAL_EXPORT_NOTICE.into());
        }
        file_access::ntfs_volume_flags(&parent.file)?;
        if let Some(pending) = &cleanup.pending {
            pending.remove(&parent).map_err(|error| error.to_string())?;
            cleanup.pending = None;
        }
        let target = if fixed {
            parent
                .open_guarded(name.as_ref(), true)
                .map_err(write_io_error)?
        } else {
            None
        };
        if let Some(file) = &target
            && file_access::handle_info(file)
                .map_err(write_io_error)?
                .dwFileAttributes
                & FILE_ATTRIBUTE_READONLY
                != 0
        {
            return Err(ErrorCode::PermissionDenied.notice().to_string());
        }
        (parent, target)
    };
    let encoded = encode()?;
    let bytes = encoded.as_ref();
    crate::native::checked_file_size(bytes.len() as u64)?;
    let temp = format!(".BNAuth-export-{}.tmp", uuid::Uuid::new_v4());
    #[cfg(windows)]
    let mut temporary = ExportTemporary::create_in(parent, temp.as_ref(), target.is_some())
        .map_err(directory_error)?;
    #[cfg(not(windows))]
    let mut temporary = {
        let _ = cleanup;
        ExportTemporary::create(&directory.join(temp)).map_err(write_io_error)?
    };
    let result = (|| {
        let file = temporary.file_mut();
        #[cfg(windows)]
        if let Some(source) = &target {
            file_access::copy_file_dacl(source, file).map_err(write_io_error)?;
        }
        crate::write_and_flush(
            file,
            bytes,
            #[cfg(test)]
            || Ok(()),
        )?;
        temporary.verify(bytes)?;
        #[cfg(windows)]
        let replace = target.is_some();
        #[cfg(windows)]
        drop(target);
        #[cfg(not(windows))]
        let replace = fixed;

        // No existence probe: let the non-replacing rename decide which name is free.
        // A collision only retries the rename of the same verified file.
        let mut number = 1u64;
        loop {
            if !name.eq_ignore_ascii_case("BNAuth.bnauth") {
                match temporary.install(&name, replace) {
                    Ok(()) => {
                        #[cfg(windows)]
                        return temporary.installed_path().map_err(write_io_error);
                        #[cfg(not(windows))]
                        return fs::canonicalize(directory.join(name)).map_err(write_io_error);
                    }
                    Err(error) if !fixed && error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(write_io_error(error)),
                }
            }
            number += 1;
            name = export_name(&format!("{stem}({number})"), format)?;
        }
    })();
    #[cfg(windows)]
    if result.is_err() {
        temporary.cleanup_after_failure(cleanup);
    }
    result
}

struct ExportTemporary {
    file: Option<File>,
    #[cfg(windows)]
    parent: ExportDirectory,
    #[cfg(windows)]
    residue: Option<PendingExport>,
    #[cfg(not(windows))]
    path: PathBuf,
    installed: bool,
}

impl ExportTemporary {
    #[cfg(any(not(windows), test))]
    fn create(path: &Path) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            let parent = ExportDirectory::open(path.parent().ok_or_else(invalid_filename)?)?;
            Self::create_in(
                parent,
                path.file_name().ok_or_else(invalid_filename)?,
                false,
            )
        }
        #[cfg(not(windows))]
        {
            let mut options = fs::OpenOptions::new();
            options.read(true).write(true).create_new(true);
            Ok(Self {
                file: Some(options.open(path)?),
                path: path.to_path_buf(),
                installed: false,
            })
        }
    }

    #[cfg(windows)]
    fn create_in(
        parent: ExportDirectory,
        name: &std::ffi::OsStr,
        copy_acl: bool,
    ) -> std::io::Result<Self> {
        let file = parent.create(name, copy_acl)?;
        let residue = PendingExport {
            directory: parent.path.clone(),
            name: name.to_owned(),
            identity: export_file_identity(&file).ok(),
        };
        Ok(Self {
            file: Some(file),
            parent,
            residue: Some(residue),
            installed: false,
        })
    }

    #[cfg(windows)]
    fn cleanup_after_failure(&mut self, cleanup: &mut ExportCleanup) {
        if self.installed {
            return;
        }
        // Keep the write error in view. Retry will report a cleanup error if it
        // still blocks exporting to this directory.
        let file = self
            .file
            .take()
            .expect("uninstalled temporary owns its file");
        if file_access::delete_open(&file).is_err() {
            let residue = self
                .residue
                .take()
                .expect("uninstalled temporary has its identity");
            cleanup.pending = Some(residue);
        }
    }

    fn file_mut(&mut self) -> &mut File {
        self.file.as_mut().expect("temporary owns its file")
    }

    fn verify(&mut self, bytes: &[u8]) -> Result<(), String> {
        let actual = read_file_bytes(self.file_mut(), bytes.len() as u64, write_io_error)?;
        crate::verify_written_bytes(&actual, bytes)
    }

    fn install(&mut self, name: &str, replace_existing: bool) -> std::io::Result<()> {
        #[cfg(windows)]
        self.parent.rename(
            self.file.as_ref().expect("temporary owns its file"),
            name.as_ref(),
            replace_existing,
        )?;
        #[cfg(not(windows))]
        {
            let path = self.path.with_file_name(name);
            if replace_existing {
                fs::rename(&self.path, path)?;
            } else {
                fs::hard_link(&self.path, path)?;
                fs::remove_file(&self.path)?;
            }
        }
        // Disarm temporary cleanup as soon as the destination is installed.
        self.installed = true;
        Ok(())
    }

    #[cfg(windows)]
    fn installed_path(&self) -> std::io::Result<PathBuf> {
        path_from_handle(self.file.as_ref().expect("temporary owns its file"))
    }
}

#[cfg(windows)]
fn path_from_handle(file: &File) -> std::io::Result<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{VOLUME_NAME_DOS, VOLUME_NAME_GUID};
    let query = |volume| file_access::final_path(file, volume, "匯出檔案路徑過長");
    // DOS form also covers UNC shares. A volume without a drive letter can
    // still have a usable volume-GUID path; keep that form intact for I/O.
    query(VOLUME_NAME_DOS).or_else(|_| query(VOLUME_NAME_GUID))
}

impl Drop for ExportTemporary {
    fn drop(&mut self) {
        if self.installed {
            return;
        }
        #[cfg(windows)]
        if let Some(file) = &self.file {
            let _ = file_access::delete_open(file);
        }
        #[cfg(not(windows))]
        {
            drop(self.file.take());
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(windows)]
struct PendingExport {
    directory: PathBuf,
    name: std::ffi::OsString,
    identity: Option<(FileIdentity, u64)>,
}

#[cfg(windows)]
impl PendingExport {
    fn remove(&self, parent: &ExportDirectory) -> Result<(), OperationError> {
        let current_path = || self.directory.join(&self.name);
        if self.directory != parent.path {
            return Err(ErrorCode::DeleteFailed.manual_delete(current_path().display()));
        }
        let check_detail = |code: ErrorCode| {
            if code == ErrorCode::DiskFull {
                code.notice()
            } else if matches!(code, ErrorCode::FileInUse | ErrorCode::DeleteFailed) {
                code.manual_delete(current_path().display())
            } else {
                code.with_detail(format!("請檢查下列暫存檔：\n{}", current_path().display()))
            }
        };
        let Some(file) = parent
            .open_guarded(&self.name, false)
            .map_err(|error| check_detail(operation_io_error(&error, ErrorCode::DeleteFailed)))?
        else {
            return Ok(());
        };
        let identity = export_file_identity(&file)
            .map_err(|error| check_detail(operation_io_error(&error, ErrorCode::DeleteFailed)))?;
        if self.identity.as_ref() != Some(&identity) {
            return Err(check_detail(ErrorCode::DeleteFailed));
        }
        file_access::delete_open(&file).map_err(|error| check_detail(temp_cleanup_error(&error)))
    }
}

#[cfg(windows)]
fn export_file_identity(file: &File) -> std::io::Result<(FileIdentity, u64)> {
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let info = file_access::handle_info(file)?;
    let identity = FileIdentity::from(&info);
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || identity.index == 0 {
        return Err(std::io::Error::other("無法確認暫存檔身分"));
    }
    let created = info.ftCreationTime;
    Ok((
        identity,
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
    ))
}

#[cfg(windows)]
struct ExportDirectory {
    file: File,
    path: PathBuf,
}

#[cfg(windows)]
fn invalid_filename() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, "匯出檔名或目錄無效")
}

#[cfg(windows)]
fn relative_name(name: &std::ffi::OsStr) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut units: Vec<_> = name.encode_wide().collect();
    // Native RootDirectory names must be one ordinary entry. In particular,
    // reject absolute/relative paths and ADS syntax that could escape the bound
    // directory or change which stream gets installed.
    if units.is_empty()
        || name == "."
        || name == ".."
        || units.iter().any(|unit| matches!(*unit, 0 | 47 | 58 | 92))
        || units
            .len()
            .checked_add(1)
            .and_then(|n| n.checked_mul(2))
            .and_then(|n| u16::try_from(n).ok())
            .is_none()
    {
        return Err(invalid_filename());
    }
    units.push(0);
    Ok(units)
}

#[cfg(windows)]
fn native_result(status: windows_sys::Win32::Foundation::NTSTATUS) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::{RtlNtStatusToDosError, STATUS_PENDING};
    // Handles are synchronous; an unexpected pending status is not a completed
    // create/rename and must never be treated as an installed export.
    if status >= 0 && status != STATUS_PENDING {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ))
    }
}

#[cfg(windows)]
impl ExportDirectory {
    fn is_remote(&self) -> std::io::Result<bool> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::{
            Wdk::{
                Storage::FileSystem::{FileFsDeviceInformation, NtQueryVolumeInformationFile},
                System::SystemServices::{FILE_FS_DEVICE_INFORMATION, FILE_REMOTE_DEVICE},
            },
            Win32::System::IO::IO_STATUS_BLOCK,
        };
        // A mapped drive or redirected directory can have an ordinary drive-letter path.
        let mut info = FILE_FS_DEVICE_INFORMATION::default();
        let mut status = IO_STATUS_BLOCK::default();
        native_result(unsafe {
            NtQueryVolumeInformationFile(
                self.file.as_raw_handle(),
                &mut status,
                (&mut info as *mut FILE_FS_DEVICE_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
                FileFsDeviceInformation,
            )
        })?;
        Ok(info.Characteristics & FILE_REMOTE_DEVICE != 0)
    }

    fn open(path: &Path) -> std::io::Result<Self> {
        Self::open_with_access(path, 0)
    }

    fn open_with_access(path: &Path, extra_access: u32) -> std::io::Result<Self> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
        };
        let path = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        let file = file_access::open_directory(
            path,
            FILE_TRAVERSE | extra_access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )?;
        let path = path_from_handle(&file)?;
        Ok(Self { file, path })
    }

    fn create(&self, name: &std::ffi::OsStr, copy_acl: bool) -> std::io::Result<File> {
        use windows_sys::Wdk::Storage::FileSystem::FILE_CREATE;
        let (access, share) = file_access::temporary_access(copy_acl);
        self.open_relative(name, access, share, FILE_CREATE)
    }

    fn open_guarded(
        &self,
        name: &std::ffi::OsStr,
        for_replacement: bool,
    ) -> std::io::Result<Option<File>> {
        use windows_sys::{
            Wdk::Storage::FileSystem::FILE_OPEN,
            Win32::{
                Foundation::ERROR_FILE_NOT_FOUND,
                Storage::FileSystem::{
                    DELETE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
                    SYNCHRONIZE,
                },
            },
        };
        let (acl_access, share) = if for_replacement {
            (READ_CONTROL, FILE_SHARE_READ | FILE_SHARE_WRITE)
        } else {
            (0, FILE_SHARE_READ)
        };
        match self.open_relative(
            name,
            FILE_READ_ATTRIBUTES | DELETE | SYNCHRONIZE | acl_access,
            share,
            FILE_OPEN,
        ) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn open_relative(
        &self,
        name: &std::ffi::OsStr,
        access: u32,
        share: u32,
        disposition: u32,
    ) -> std::io::Result<File> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows_sys::{
            Wdk::{
                Foundation::OBJECT_ATTRIBUTES,
                Storage::FileSystem::{
                    FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
                    NtCreateFile,
                },
            },
            Win32::{
                Foundation::{CloseHandle, OBJ_CASE_INSENSITIVE, UNICODE_STRING},
                Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
                System::IO::IO_STATUS_BLOCK,
            },
        };
        let name = relative_name(name)?;
        let object_name = UNICODE_STRING {
            Length: ((name.len() - 1) * 2) as u16,
            MaximumLength: (name.len() * 2) as u16,
            Buffer: name.as_ptr().cast_mut(),
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: self.file.as_raw_handle(),
            ObjectName: &object_name,
            Attributes: OBJ_CASE_INSENSITIVE,
            ..Default::default()
        };
        let mut status_block = IO_STATUS_BLOCK::default();
        let mut handle = std::ptr::null_mut();
        // User-mode ntdll bindings keep both creation and installation relative
        // to the same directory object. No junction/ancestor path is re-opened.
        let status = unsafe {
            NtCreateFile(
                &mut handle,
                access,
                &attributes,
                &mut status_block,
                std::ptr::null(),
                FILE_ATTRIBUTE_NORMAL,
                share,
                disposition,
                FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                std::ptr::null(),
                0,
            )
        };
        if let Err(error) = native_result(status) {
            if !handle.is_null() {
                unsafe {
                    CloseHandle(handle);
                }
            }
            return Err(error);
        }
        // NtCreateFile returned a synchronous owned handle.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    fn rename(
        &self,
        file: &File,
        filename: &std::ffi::OsStr,
        replace_existing: bool,
    ) -> std::io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::{
            Wdk::Storage::FileSystem::{
                FILE_OPEN, FILE_RENAME_INFORMATION, FileRenameInformation, NtSetInformationFile,
            },
            Win32::{
                Storage::FileSystem::{
                    DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, SYNCHRONIZE,
                },
                System::IO::IO_STATUS_BLOCK,
            },
        };
        let name = relative_name(filename)?;
        let name_bytes = ((name.len() - 1) * 2) as u32;
        let size = (std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName) + name.len() * 2)
            .max(std::mem::size_of::<FILE_RENAME_INFORMATION>());
        let mut buffer = vec![0_usize; size.div_ceil(std::mem::size_of::<usize>())];
        let mut status_block = IO_STATUS_BLOCK::default();
        // Win32 FileRenameInfo rejected a valid non-null RootDirectory with
        // ERROR_INVALID_PARAMETER on the tested Windows 11. Use the generated
        // user-mode ntdll API with its documented relative-directory layout.
        let status = unsafe {
            let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
            (*info).Anonymous.ReplaceIfExists = replace_existing;
            (*info).RootDirectory = self.file.as_raw_handle();
            (*info).FileNameLength = name_bytes;
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                std::ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
                name.len(),
            );
            NtSetInformationFile(
                file.as_raw_handle(),
                &mut status_block,
                info.cast(),
                size as u32,
                FileRenameInformation,
            )
        };
        let result = native_result(status);
        // NTFS may return access denied for an occupied replacement target.
        // Probe only after that error, sharing all access so only the target's
        // refusal to share DELETE can classify the result as a sharing error.
        if replace_existing
            && matches!(&result, Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied)
            && let Err(error) = self.open_relative(
                filename,
                DELETE | SYNCHRONIZE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                FILE_OPEN,
            )
            && operation_io_error(&error, ErrorCode::WriteFailed) == ErrorCode::FileInUse
        {
            return Err(error);
        }
        result
    }
}

/// Install a verified recovery file through its existing DELETE-capable handle.
#[cfg(windows)]
pub(crate) fn rename_open_file_without_replace(file: &File, path: &Path) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(invalid_filename)?;
    ExportDirectory::open(parent)?.rename(
        file,
        path.file_name().ok_or_else(invalid_filename)?,
        false,
    )
}

#[cfg(not(windows))]
pub(crate) fn rename_open_file_without_replace(_: &File, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "不支援的平台。",
    ))
}

#[cfg(windows)]
pub fn active_window() -> isize {
    // Capture on the UI thread, before the file-dialog worker starts.
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() as isize }
}

#[cfg(not(windows))]
pub fn active_window() -> isize {
    0
}

#[cfg(windows)]
pub fn choose_group_import_path(directory: &Path, owner: isize) -> Result<Option<PathBuf>, String> {
    choose_file(
        directory,
        owner,
        GROUP_IMPORT_TITLE,
        "BNAuth 分組檔 (*.bnauth)",
    )
}

#[cfg(windows)]
pub fn choose_full_restore_path(directory: &Path, owner: isize) -> Result<Option<PathBuf>, String> {
    choose_file(
        directory,
        owner,
        FULL_RESTORE_TITLE,
        "BNAuth 完整備份 (*.bnauth)",
    )
}

#[cfg(windows)]
fn choose_file(
    directory: &Path,
    owner: isize,
    title: &str,
    label: &str,
) -> Result<Option<PathBuf>, String> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
        OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let filter: Vec<_> = format!("{label}\0*.bnauth\0\0").encode_utf16().collect();
    let mut buffer = vec![0_u16; 32_768];
    let directory: Vec<_> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
    let title: Vec<_> = title.encode_utf16().chain(Some(0)).collect();
    let extension: Vec<_> = "bnauth\0".encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as _,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrInitialDir: directory.as_ptr(),
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | OFN_FILEMUSTEXIST
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // All buffers remain alive and writable throughout this modal call. Its
    // Win32 owner remains alive because the runtime blocks closing during file IO.
    let accepted = unsafe { GetOpenFileNameW(&mut dialog) };
    if accepted == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 {
            Ok(None)
        } else {
            Err(ErrorCode::ReadFailed.notice().to_string())
        };
    }
    let end = buffer.iter().position(|&unit| unit == 0).unwrap();
    Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..end],
    ))))
}

#[cfg(not(windows))]
pub fn choose_group_import_path(
    _directory: &Path,
    _owner: isize,
) -> Result<Option<PathBuf>, String> {
    Err("分組檔選擇視窗僅支援 Windows。".into())
}

#[cfg(not(windows))]
pub fn choose_full_restore_path(
    _directory: &Path,
    _owner: isize,
) -> Result<Option<PathBuf>, String> {
    Err("完整備份選擇視窗僅支援 Windows。".into())
}

#[cfg(all(test, windows))]
#[path = "export_file_tests.rs"]
mod tests;
