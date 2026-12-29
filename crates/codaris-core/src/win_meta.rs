//! Narrow, audited Windows metadata and volume capability boundary (`kernel32.dll` only).
//!
//! Used by `codaris-index` to query native Windows `ChangeTime` (`FILE_BASIC_INFO`),
//! file/volume identity (`FILE_ID_INFO`), standard attributes (`FILE_STANDARD_INFO`),
//! and local volume filesystem capabilities (`GetVolumeInformationByHandleW`,
//! `GetVolumePathNameW`, `GetDriveTypeW`).
//!
//! Every function here fails closed: any unavailable, remote, non-NTFS/ReFS, or
//! ambiguous filesystem response falls back to full content reading and BLAKE3 hashing.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{
    FileBasicInfo, FileIdInfo, FileStandardInfo, GetDriveTypeW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetVolumeInformationByHandleW, GetVolumePathNameW,
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
    FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_SEQUENTIAL_SCAN, FILE_ID_INFO, FILE_STANDARD_INFO,
};

/// Win32 `DRIVE_FIXED` (`GetDriveTypeW` return value for local fixed disks).
const DRIVE_FIXED: u32 = 3;
/// Win32 `FILE_PERSISTENT_ACLS` volume flag (`GetVolumeInformationByHandleW`).
const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
/// Seconds between Windows FILETIME epoch (1601-01-01) and Unix epoch (1970-01-01).
const WINDOWS_TO_UNIX_EPOCH_SECS: i64 = 11_644_473_600;
/// 100-nanosecond FILETIME ticks per second.
const TICKS_PER_SEC: i64 = 10_000_000;

/// Flags for opening a regular file handle for single-open read + metadata verification:
/// never follows symlinks/junctions, never triggers cloud hydration, hints sequential I/O.
pub const READ_OPEN_FLAGS: u32 =
    FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_SEQUENTIAL_SCAN;

/// Flags for opening a metadata-only handle (`access_mode(0)`):
/// never follows symlinks/junctions and never triggers cloud hydration.
pub const META_OPEN_FLAGS: u32 = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL;

/// Local Windows filesystems whose handle-level `ChangeTime` and 128-bit `FileId`
/// semantics have been verified for freshness-checked stat caching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsFsKind {
    Ntfs,
    Refs,
}

/// Verified local volume anchor for one reconciliation pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedVolume {
    pub volume_serial: u64,
    pub fs_kind: WindowsFsKind,
}

/// Live handle-queried Windows file metadata (reads MFT `$STANDARD_INFORMATION`,
/// never cached directory-entry metadata).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsHandleMeta {
    pub size_bytes: u64,
    pub mtime_sec: i64,
    pub mtime_nsec: i64,
    pub ctime_sec: i64,
    pub ctime_nsec: i64,
    pub volume_serial: u64,
    pub file_id_lo: u64,
    pub file_id_hi: u64,
    pub file_attributes: u32,
    pub number_of_links: u32,
    pub is_directory: bool,
    pub delete_pending: bool,
}

impl WindowsHandleMeta {
    /// True if raw Windows attributes mark a cloud-only placeholder whose bytes
    /// are not stored locally.
    #[must_use]
    pub const fn is_cloud_only(&self) -> bool {
        is_cloud_only_attributes(self.file_attributes)
    }

    /// True if the handle points to a reparse point (symlink, junction, mount point, etc.).
    #[must_use]
    pub const fn is_reparse_point(&self) -> bool {
        is_reparse_point_attributes(self.file_attributes)
    }

    /// Subset of file attributes relevant to admission and freshness identity.
    #[must_use]
    pub const fn freshness_attributes(&self) -> u32 {
        relevant_freshness_attributes(self.file_attributes)
    }
}

#[must_use]
pub const fn is_cloud_only_attributes(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

#[must_use]
pub const fn is_reparse_point_attributes(attrs: u32) -> bool {
    attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[must_use]
pub const fn relevant_freshness_attributes(attrs: u32) -> u32 {
    attrs
        & (FILE_ATTRIBUTE_READONLY
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_DIRECTORY
            | FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
}

/// Convert a signed Windows FILETIME (100-ns ticks since 1601-01-01 UTC) into
/// positive Unix `(sec, nsec)`. Returns `(0, 0)` for zero, negative, or
/// pre-1970 timestamps so callers treat them as unverified.
#[must_use]
pub const fn filetime_to_unix_parts(raw: i64) -> (i64, i64) {
    if raw <= 0 {
        return (0, 0);
    }
    let total_secs = raw / TICKS_PER_SEC;
    let rem_ticks = raw % TICKS_PER_SEC;
    let unix_sec = total_secs - WINDOWS_TO_UNIX_EPOCH_SECS;
    if unix_sec <= 0 {
        return (0, 0);
    }
    (unix_sec, rem_ticks * 100)
}

/// True only for local drive-letter paths (`C:\...` or `\\?\C:\...`).
/// Rejects UNC shares (`\\server\share`, `\\?\UNC\...`) and device paths.
#[must_use]
pub fn is_local_drive_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let trimmed = if let Some(rest) = text.strip_prefix(r"\\?\") {
        if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case(r"UNC\") {
            return false;
        }
        rest
    } else if text.starts_with(r"\\") {
        return false;
    } else {
        text.as_ref()
    };
    let bytes = trimmed.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

fn encode_wide_nul(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

/// Verify that `canonical_root` resides on a local fixed NTFS or ReFS volume
/// supporting persistent ACLs and stable 64/128-bit file identifiers.
///
/// Returns `None` on UNC/SMB paths, removable media, FAT32/exFAT, FUSE/redirectors,
/// or any query failure so callers conservatively fall back to full hashing.
#[must_use]
pub fn probe_verified_volume(canonical_root: &Path) -> Option<VerifiedVolume> {
    if !is_local_drive_path(canonical_root) {
        return None;
    }
    let wide_path = encode_wide_nul(canonical_root.as_os_str());
    let mut vol_path = vec![0u16; wide_path.len().max(260) + 16];
    let vol_len = u32::try_from(vol_path.len()).ok()?;
    let got_vol = get_volume_path_name(&wide_path, &mut vol_path, vol_len);
    if !got_vol {
        return None;
    }
    if get_drive_type(&vol_path) != DRIVE_FIXED {
        return None;
    }

    let root_handle = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(canonical_root)
        .ok()?;
    let (fs_name, vol_serial_32, fs_flags) = query_volume_info(&root_handle)?;
    if vol_serial_32 == 0 || (fs_flags & FILE_PERSISTENT_ACLS) == 0 {
        return None;
    }
    let fs_kind = if fs_name.eq_ignore_ascii_case("NTFS") {
        WindowsFsKind::Ntfs
    } else if fs_name.eq_ignore_ascii_case("ReFS") {
        WindowsFsKind::Refs
    } else {
        return None;
    };
    let volume_serial = match fs_kind {
        WindowsFsKind::Ntfs => u64::from(vol_serial_32),
        WindowsFsKind::Refs => {
            let id_info = query_file_id_info(&root_handle).ok()?;
            if id_info.VolumeSerialNumber == 0 {
                return None;
            }
            id_info.VolumeSerialNumber
        }
    };
    Some(VerifiedVolume {
        volume_serial,
        fs_kind,
    })
}

/// Open a metadata-only handle (`access_mode(0)`, no symlink following, no cloud
/// recall) and query live MFT metadata. Uses the 2-syscall NTFS path
/// (`FileBasicInfo` and `GetFileInformationByHandle`) on verified NTFS volumes,
/// and full 128-bit `FileIdInfo` and `FileStandardInfo` on ReFS or unverified volumes.
pub fn query_handle_meta(path: &Path) -> io::Result<WindowsHandleMeta> {
    query_handle_meta_for_fs(path, WindowsFsKind::Refs)
}

pub fn query_handle_meta_for_fs(
    path: &Path,
    fs_kind: WindowsFsKind,
) -> io::Result<WindowsHandleMeta> {
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(META_OPEN_FLAGS)
        .open(path)?;
    query_handle_meta_from_file_for_fs(&file, fs_kind)
}

/// Query live MFT metadata directly from an already-open `File` handle.
pub fn query_handle_meta_from_file(file: &File) -> io::Result<WindowsHandleMeta> {
    query_handle_meta_from_file_for_fs(file, WindowsFsKind::Refs)
}

pub fn query_handle_meta_from_file_for_fs(
    file: &File,
    fs_kind: WindowsFsKind,
) -> io::Result<WindowsHandleMeta> {
    let basic = query_file_basic_info(file)?;
    let (mtime_sec, mtime_nsec) = filetime_to_unix_parts(basic.LastWriteTime);
    let (ctime_sec, ctime_nsec) = filetime_to_unix_parts(basic.ChangeTime);
    if fs_kind == WindowsFsKind::Ntfs {
        let info = query_by_handle_info(file)?;
        let size_bytes = ((u64::from(info.nFileSizeHigh)) << 32) | u64::from(info.nFileSizeLow);
        let file_id_lo = ((u64::from(info.nFileIndexHigh)) << 32) | u64::from(info.nFileIndexLow);
        return Ok(WindowsHandleMeta {
            size_bytes,
            mtime_sec,
            mtime_nsec,
            ctime_sec,
            ctime_nsec,
            volume_serial: u64::from(info.dwVolumeSerialNumber),
            file_id_lo,
            file_id_hi: 0,
            file_attributes: basic.FileAttributes,
            number_of_links: info.nNumberOfLinks,
            is_directory: (basic.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0,
            delete_pending: false,
        });
    }
    let standard = query_file_standard_info(file)?;
    let id_info = query_file_id_info(file)?;
    let size_bytes = u64::try_from(standard.EndOfFile)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "negative Windows file size"))?;
    let raw_id = id_info.FileId.Identifier;
    let file_id_lo = u64::from_le_bytes([
        raw_id[0], raw_id[1], raw_id[2], raw_id[3], raw_id[4], raw_id[5], raw_id[6], raw_id[7],
    ]);
    let file_id_hi = u64::from_le_bytes([
        raw_id[8], raw_id[9], raw_id[10], raw_id[11], raw_id[12], raw_id[13], raw_id[14],
        raw_id[15],
    ]);
    Ok(WindowsHandleMeta {
        size_bytes,
        mtime_sec,
        mtime_nsec,
        ctime_sec,
        ctime_nsec,
        volume_serial: id_info.VolumeSerialNumber,
        file_id_lo,
        file_id_hi,
        file_attributes: basic.FileAttributes,
        number_of_links: standard.NumberOfLinks,
        is_directory: standard.Directory,
        delete_pending: standard.DeletePending,
    })
}

/// Open a regular file handle once for verified reading, without following reparse
/// points or recalling cloud-only placeholders.
pub fn open_for_verified_read(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(READ_OPEN_FLAGS)
        .open(path)
}

/// Query `(volume_serial, file_id_lo, file_id_hi)` for an existing file path
/// (used for `DbIdentity` on Windows so deleted/recreated SQLite databases
/// invalidate cached handles).
#[must_use]
pub fn file_identity_only(path: &Path) -> Option<(u64, u64, u64)> {
    let meta = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(META_OPEN_FLAGS)
        .open(path)
        .ok()
        .and_then(|f| query_file_id_info(&f).ok())?;
    let raw_id = meta.FileId.Identifier;
    let lo = u64::from_le_bytes([
        raw_id[0], raw_id[1], raw_id[2], raw_id[3], raw_id[4], raw_id[5], raw_id[6], raw_id[7],
    ]);
    let hi = u64::from_le_bytes([
        raw_id[8], raw_id[9], raw_id[10], raw_id[11], raw_id[12], raw_id[13], raw_id[14],
        raw_id[15],
    ]);
    Some((meta.VolumeSerialNumber, lo, hi))
}

#[allow(unsafe_code)]
fn get_volume_path_name(wide_path: &[u16], out: &mut [u16], out_len: u32) -> bool {
    // SAFETY: `wide_path` is NUL-terminated UTF-16 and `out` is a valid writable
    // buffer of `out_len` UTF-16 code units.
    unsafe { GetVolumePathNameW(wide_path.as_ptr(), out.as_mut_ptr(), out_len) != 0 }
}

#[allow(unsafe_code)]
fn get_drive_type(wide_volume_root: &[u16]) -> u32 {
    // SAFETY: `wide_volume_root` is NUL-terminated UTF-16 populated by `GetVolumePathNameW`.
    unsafe { GetDriveTypeW(wide_volume_root.as_ptr()) }
}

#[allow(unsafe_code)]
fn query_volume_info(file: &File) -> Option<(String, u32, u32)> {
    let mut fs_name_buf = [0u16; 64];
    let mut serial: u32 = 0;
    let mut max_comp: u32 = 0;
    let mut flags: u32 = 0;
    // SAFETY: `file.as_raw_handle()` is a valid open OS handle for the duration of this call;
    // all output pointers refer to properly aligned local stack variables and `fs_name_buf`
    // has capacity `fs_name_buf.len()` UTF-16 code units.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle() as HANDLE,
            std::ptr::null_mut(),
            0,
            &mut serial,
            &mut max_comp,
            &mut flags,
            fs_name_buf.as_mut_ptr(),
            fs_name_buf.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let nul_pos = fs_name_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fs_name_buf.len());
    let fs_name = String::from_utf16(&fs_name_buf[..nul_pos]).ok()?;
    Some((fs_name, serial, flags))
}

#[allow(unsafe_code)]
fn query_by_handle_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    // SAFETY: `BY_HANDLE_FILE_INFORMATION` is a plain-old-data C struct where all-zero bits
    // are valid, and `GetFileInformationByHandle` populates it via a valid OS handle.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

#[allow(unsafe_code)]
fn query_file_basic_info(file: &File) -> io::Result<FILE_BASIC_INFO> {
    // SAFETY: `FILE_BASIC_INFO` is a plain-old-data C struct where all-zero bits are valid,
    // and `GetFileInformationByHandleEx` writes exactly `size_of::<FILE_BASIC_INFO>()` bytes.
    let mut info: FILE_BASIC_INFO = unsafe { mem::zeroed() };
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            FileBasicInfo,
            (&mut info as *mut FILE_BASIC_INFO).cast(),
            mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

#[allow(unsafe_code)]
fn query_file_standard_info(file: &File) -> io::Result<FILE_STANDARD_INFO> {
    // SAFETY: `FILE_STANDARD_INFO` is a plain-old-data C struct where all-zero bits are valid,
    // and `GetFileInformationByHandleEx` writes exactly `size_of::<FILE_STANDARD_INFO>()` bytes.
    let mut info: FILE_STANDARD_INFO = unsafe { mem::zeroed() };
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            FileStandardInfo,
            (&mut info as *mut FILE_STANDARD_INFO).cast(),
            mem::size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

#[allow(unsafe_code)]
fn query_file_id_info(file: &File) -> io::Result<FILE_ID_INFO> {
    // SAFETY: `FILE_ID_INFO` is a plain-old-data C struct where all-zero bits are valid,
    // and `GetFileInformationByHandleEx` writes exactly `size_of::<FILE_ID_INFO>()` bytes.
    let mut info: FILE_ID_INFO = unsafe { mem::zeroed() };
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};
    use tempfile::tempdir;

    #[test]
    fn unc_and_network_paths_are_rejected_as_unverified_volumes() {
        assert!(!is_local_drive_path(Path::new(r"\\server\share\repo")));
        assert!(!is_local_drive_path(Path::new(
            r"\\?\UNC\localhost\C$\repo"
        )));
        assert!(is_local_drive_path(Path::new(r"C:\repo")));
        assert!(is_local_drive_path(Path::new(r"\\?\C:\repo")));
        assert!(probe_verified_volume(Path::new(r"\\?\UNC\localhost\C$\Windows")).is_none());
    }

    #[test]
    fn filetime_conversion_handles_epoch_and_invalid_values() {
        assert_eq!(filetime_to_unix_parts(0), (0, 0));
        assert_eq!(filetime_to_unix_parts(-5), (0, 0));
        // 1970-01-01T00:00:01.0000001Z -> 11644473601 * 10_000_000 + 1
        let raw = (WINDOWS_TO_UNIX_EPOCH_SECS + 1) * TICKS_PER_SEC + 1;
        assert_eq!(filetime_to_unix_parts(raw), (1, 100));
    }

    #[test]
    fn change_time_advances_on_same_size_edit_with_restored_mtime() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        let vol = probe_verified_volume(&root);
        // Standard Windows runners use local fixed NTFS.
        let Some(vol) = vol else {
            return;
        };
        assert_ne!(vol.volume_serial, 0);
        let file = root.join("sample.rs");
        fs::write(&file, "fn first() {}\n").expect("write");
        let old = SystemTime::now() - Duration::from_secs(30);
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .expect("open")
            .set_modified(old)
            .expect("set old mtime");
        let before = query_handle_meta_for_fs(&file, vol.fs_kind).expect("before");
        assert_eq!(before.volume_serial, vol.volume_serial);
        assert!(before.ctime_sec > 0);
        std::thread::sleep(Duration::from_millis(25));
        fs::write(&file, "fn other() {}\n").expect("same-size edit");
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .expect("open")
            .set_modified(old)
            .expect("restore mtime");
        let after = query_handle_meta_for_fs(&file, vol.fs_kind).expect("after");
        assert_eq!(after.size_bytes, before.size_bytes);
        assert_eq!(
            (after.mtime_sec, after.mtime_nsec),
            (before.mtime_sec, before.mtime_nsec)
        );
        assert_ne!(
            (after.ctime_sec, after.ctime_nsec),
            (before.ctime_sec, before.ctime_nsec),
            "NTFS ChangeTime must advance even when mtime is restored"
        );
    }
}
