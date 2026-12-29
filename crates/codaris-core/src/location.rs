//! Which folders can stand for a project. An editor often starts its tool servers in the
//! user's home folder, in `/` or in its own program folder. Indexing one of those would
//! read unrelated files and still miss the project that is open.

use crate::platform::user_home_dir;
use std::path::{Path, PathBuf};

/// Files that say "a project starts here" where there is no `.git`.
const MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "deno.json",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "requirements.txt",
    "go.mod",
    "go.work",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
    "CMakeLists.txt",
    "Makefile",
    "makefile",
    "meson.build",
    "configure.ac",
    "compile_commands.json",
    "MODULE.bazel",
    "WORKSPACE",
    "Gemfile",
    "composer.json",
    "mix.exs",
    "Package.swift",
];

pub(crate) fn canonical_home() -> Option<PathBuf> {
    user_home_dir().and_then(|home| home.canonicalize().ok())
}

/// The nearest folder at or above `directory` that Git keeps, short of the home folder.
fn repository(directory: &Path, home: Option<&Path>) -> Option<PathBuf> {
    directory
        .ancestors()
        .take_while(|ancestor| !home.is_some_and(|home| home.starts_with(ancestor)))
        .find(|ancestor| ancestor.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Whether `directory` belongs to a repository or holds a build manifest.
#[must_use]
pub fn has_project_marker(directory: &Path) -> bool {
    marked(directory, canonical_home().as_deref())
}

fn marked(directory: &Path, home: Option<&Path>) -> bool {
    if repository(directory, home).is_some()
        || MANIFESTS.iter().any(|name| directory.join(name).is_file())
    {
        return true;
    }
    // Solutions and .NET projects are named after themselves.
    std::fs::read_dir(directory).is_ok_and(|entries| {
        entries.flatten().take(4096).any(|entry| {
            Path::new(&entry.file_name())
                .extension()
                .is_some_and(|kind| {
                    ["sln", "slnx", "csproj", "vcxproj"]
                        .iter()
                        .any(|known| kind.eq_ignore_ascii_case(known))
                })
        })
    })
}

/// Whether `directory` (canonical) is a place that many things share rather than one project:
/// a filesystem root, the home folder or one above it, a settings folder of another
/// program, or a folder that programs are installed in.
#[must_use]
pub fn is_shared_location(directory: &Path) -> bool {
    shared(directory, canonical_home().as_deref())
}

fn shared(directory: &Path, home: Option<&Path>) -> bool {
    if directory.parent().is_none() || home.is_some_and(|home| home.starts_with(directory)) {
        return true;
    }
    if repository(directory, home).is_some() {
        return false;
    }
    // `~/.gemini`, `~/.config/Editor`: kept by programs, unless Git says it is a project.
    let hidden_at_home = home
        .and_then(|home| directory.strip_prefix(home).ok())
        .and_then(|below| below.components().next())
        .is_some_and(|first| first.as_os_str().to_string_lossy().starts_with('.'));
    hidden_at_home
        || program_folders(home)
            .iter()
            .any(|folder| directory.starts_with(folder))
        // The program folder of an editor built on Electron, wherever it is installed.
        || directory.join("resources").join("app").is_dir()
        || directory.join("resources").join("app.asar").is_file()
}

#[cfg(windows)]
fn program_folders(_home: Option<&Path>) -> Vec<PathBuf> {
    let known = |name: &str, below: &str| {
        let folder = PathBuf::from(std::env::var_os(name)?).join(below);
        folder.canonicalize().ok()
    };
    [
        ("SystemRoot", ""),
        ("ProgramFiles", ""),
        ("ProgramFiles(x86)", ""),
        ("ProgramData", ""),
        ("APPDATA", ""),
        ("LOCALAPPDATA", "Programs"),
    ]
    .into_iter()
    .filter_map(|(name, below)| known(name, below))
    .collect()
}

#[cfg(not(windows))]
fn program_folders(home: Option<&Path>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = [
        "/Applications",
        "/System",
        "/Library",
        "/bin",
        "/sbin",
        "/etc",
        "/snap",
        "/usr/bin",
        "/usr/sbin",
        "/usr/lib",
        "/usr/share",
        "/usr/local/bin",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    if cfg!(target_os = "macos") {
        folders.extend(home.map(|home| home.join("Library")));
    }
    folders
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::fs;

    fn folder(root: &Path, path: &str) -> PathBuf {
        let folder = root.join(path);
        fs::create_dir_all(&folder).expect("folder");
        folder.canonicalize().expect("canonical")
    }

    #[test]
    fn a_home_folder_and_what_programs_keep_there_are_no_project() {
        let disk = tempfile::tempdir().expect("disk");
        let home = folder(disk.path(), "users/ada");
        let above = folder(disk.path(), "users");
        for shared_place in [
            Path::new("/").to_path_buf(),
            above,
            home.clone(),
            folder(&home, ".gemini/config"),
            folder(&home, ".cursor"),
        ] {
            assert!(shared(&shared_place, Some(&home)), "{shared_place:?}");
        }
        for project in ["code/app", "Documents", "code"] {
            assert!(!shared(&folder(&home, project), Some(&home)), "{project}");
        }
    }

    #[test]
    fn a_settings_folder_under_git_is_a_project() {
        let disk = tempfile::tempdir().expect("disk");
        let home = folder(disk.path(), "ada");
        folder(&home, ".config/nvim/.git");
        let nested = folder(&home, ".config/nvim/lua");
        assert!(!shared(&nested, Some(&home)));
        // Dotfiles kept in the home folder itself do not make every hidden folder a project.
        folder(&home, ".git");
        assert!(shared(&folder(&home, ".cache/tool"), Some(&home)));
        assert!(shared(&home, Some(&home)));
    }

    #[test]
    fn the_program_folder_of_an_editor_is_no_project() {
        let disk = tempfile::tempdir().expect("disk");
        folder(disk.path(), "Editor/resources/app");
        let editor = folder(disk.path(), "Editor");
        assert!(shared(&editor, None));
    }

    #[test]
    fn manifests_and_repositories_mark_a_project() {
        let disk = tempfile::tempdir().expect("disk");
        let home = folder(disk.path(), "ada");
        let plain = folder(&home, "notes");
        assert!(!marked(&plain, Some(&home)));
        for manifest in ["Cargo.toml", "go.mod", "Shop.sln", "pom.xml"] {
            let project = folder(&home, &format!("p-{manifest}"));
            fs::write(project.join(manifest), "").expect("manifest");
            assert!(marked(&project, Some(&home)), "{manifest}");
        }
        folder(&home, "repo/.git");
        assert!(marked(&folder(&home, "repo/src/deep"), Some(&home)));
        folder(&home, ".git");
        assert!(!marked(&plain, Some(&home)), "dotfiles do not mark notes");
    }
}
