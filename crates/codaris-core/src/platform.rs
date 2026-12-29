//! Cross-platform OS abstractions for user state directories, directory/file
//! permissions, cloud-only placeholders, executable checks, and path display.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Resolve the per-user Codaris state directory (indexes, saved repos, optional
/// model/plugin fallback). Never writes inside source repositories.
///
/// Precedence:
/// 1. `CODARIS_STATE_DIR` (if set and absolute) — explicit override on all OSes.
/// 2. Windows: `%LOCALAPPDATA%\Codaris`.
/// 3. macOS: `$XDG_CACHE_HOME/Codaris` (if explicitly set & absolute), otherwise
///    `$HOME/Library/Application Support/Codaris`.
/// 4. Linux / other Unix: `$XDG_CACHE_HOME/Codaris` (if set & absolute), then
///    `$XDG_DATA_HOME/Codaris` (if set & absolute), otherwise
///    `$HOME/.local/share/Codaris`.
pub fn state_dir() -> io::Result<PathBuf> {
    if let Some(override_dir) = env::var_os("CODARIS_STATE_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(override_dir);
    }

    #[cfg(windows)]
    {
        let base = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
        Ok(base.join("Codaris"))
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(xdg) = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return Ok(xdg.join("Codaris"));
        }
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
        Ok(home
            .join("Library")
            .join("Application Support")
            .join("Codaris"))
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        if let Some(xdg) = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return Ok(xdg.join("Codaris"));
        }
        if let Some(xdg) = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return Ok(xdg.join("Codaris"));
        }
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "XDG_CACHE_HOME, XDG_DATA_HOME, or HOME is not set",
                )
            })?;
        Ok(home.join(".local").join("share").join("Codaris"))
    }
}

/// Create `path` (and missing parents) and restrict permissions to the current
/// user on Unix (`0o700`) so cached raw source text in SQLite is never readable
/// by other local accounts (THREAT_MODEL T5).
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        // Also tighten the Codaris state root if this directory lives inside it.
        if let Ok(root) = state_dir() {
            if path.starts_with(&root) && root.is_dir() {
                let _ = fs::set_permissions(&root, fs::Permissions::from_mode(0o700));
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path)
    }
}

/// Tighten permissions on a sensitive local file (such as an SQLite index) to
/// owner read/write (`0o600`) on Unix.
pub fn ensure_private_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.is_file() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Canonicalize an existing project path so symlinked roots (e.g. macOS `/var`
/// vs `/private/var`) and Windows verbatim prefixes (`\\?\`) always hash to the
/// exact same index storage directory.
pub fn canonical_project_key(project: &Path) -> PathBuf {
    project
        .canonicalize()
        .unwrap_or_else(|_| project.to_path_buf())
}

/// Return the current user's home directory, respecting OS conventions.
pub fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"));
    #[cfg(not(windows))]
    let raw = env::var_os("HOME");
    raw.map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Check whether `path` refers to a regular file that is executable on this OS.
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Format a path cleanly for user-facing display, removing Windows extended
/// path prefixes (`\\?\UNC\server\share` -> `\\server\share`, `\\?\C:\...` -> `C:\...`).
pub fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(plain) = text.strip_prefix(r"\\?\") {
        plain.to_owned()
    } else {
        text.into_owned()
    }
}

/// Detect whether `metadata` marks a cloud-sync placeholder whose data is not
/// stored locally (Windows OneDrive Files On-Demand / Cloud Files, or macOS
/// APFS `SF_DATALESS` evicted iCloud files).
pub fn is_cloud_only_metadata(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const OFFLINE: u32 = 0x1000;
        const RECALL_ON_OPEN: u32 = 0x4_0000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
        metadata.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // macOS APFS SF_DATALESS flag (sys/stat.h) marks evicted iCloud files.
        const SF_DATALESS: u32 = 0x4000_0000;
        metadata.st_flags() & SF_DATALESS != 0
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = metadata;
        false
    }
}

/// Detect cloud-sync stub filenames (such as macOS Finder `.name.icloud` stubs)
/// before opening or reading them.
pub fn is_cloud_placeholder_name(name: &std::ffi::OsStr) -> bool {
    if let Some(s) = name.to_str() {
        return s.starts_with('.')
            && s.len() > ".icloud".len()
            && s[s.len() - ".icloud".len()..].eq_ignore_ascii_case(".icloud");
    }
    let lower = name.to_string_lossy().to_ascii_lowercase();
    lower.starts_with('.') && lower.ends_with(".icloud")
}
