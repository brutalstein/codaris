//! Shared paths, project identity and policy for the Codaris engine.
//! No network I/O and no credential access.

#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![warn(clippy::all)]

pub mod languages;
mod library;
mod location;
mod platform;
#[cfg(windows)]
pub mod win_meta;

pub use languages::Language;
pub use library::{library_dir, saved_repositories, Repository};
pub use location::{has_project_marker, is_shared_location};
pub use platform::{
    display_path, ensure_private_dir, ensure_private_file, is_executable_file, state_dir,
    user_home_dir,
};

use std::io;
use std::path::{Component, Path, PathBuf};

/// No file above this size is read. One written as a single header or module can be long.
pub const MAX_SOURCE_BYTES: u64 = 2 * 1024 * 1024;
/// The same for files that are not source code: data, locks, logs.
pub const MAX_TEXT_BYTES: u64 = 512 * 1024;
pub const MAX_FILES_PER_SYNC: usize = 100_000;

/// Resolve a working directory to the nearest Git workspace or to itself.
/// A `.git` *file* is accepted to support linked worktrees. A home folder kept in
/// Git (dotfiles) is not the workspace of the folders below it.
pub fn project_root(working_directory: &Path) -> io::Result<PathBuf> {
    let directory = working_directory.canonicalize()?;
    if !directory.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "project path is not a directory",
        ));
    }
    let home = location::canonical_home();
    for ancestor in directory.ancestors() {
        if ancestor != directory && home.as_ref().is_some_and(|home| home.starts_with(ancestor)) {
            break;
        }
        if ancestor.join(".git").exists() {
            return Ok(ancestor.to_path_buf());
        }
    }
    Ok(directory)
}

/// Construct a stable, workspace-relative SQLite key using real OS path
/// components. Windows accepts repeated separators on disk, but the database
/// cannot treat `src\\\\main.rs` and `src\\main.rs` as different files.
pub fn normalized_relative_key(relative: &Path) -> io::Result<String> {
    let mut key = String::new();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path must have only normal relative components",
            ));
        };
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(&name.to_string_lossy());
    }
    if key.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty project-relative path",
        ));
    }
    Ok(key)
}

/// Everything Codaris keeps for this user.
pub(crate) fn cache_dir() -> io::Result<PathBuf> {
    platform::state_dir()
}

/// Per-user local index directory; explicitly avoid putting Codaris data in source trees.
/// Canonicalizes existing project paths so symlinked roots (e.g. macOS `/var` vs
/// `/private/var`) and Windows verbatim prefixes share one index location.
pub fn storage_dir(project: &Path) -> io::Result<PathBuf> {
    let key = platform::canonical_project_key(project);
    let digest = blake3::hash(key.as_os_str().as_encoded_bytes()).to_hex();
    Ok(cache_dir()?.join("indexes").join(digest.as_str()))
}

/// Static scan-pruned components. Shared by the directory scanner and native
/// watcher to avoid rescanning the whole workspace for irrelevant build churn.
pub fn is_excluded_scan_entry(value: &std::ffi::OsStr) -> bool {
    if let Some(s) = value.to_str() {
        return is_excluded_scan_str(s);
    }
    let name = value.to_string_lossy();
    is_excluded_scan_str(&name)
}

fn is_excluded_scan_str(s: &str) -> bool {
    // Fast-path length bounds: shortest excluded entry is ".git" / "dist" (4),
    // longest is "node_modules" (12).
    if !(4..=12).contains(&s.len()) {
        return false;
    }
    s.eq_ignore_ascii_case(".git")
        || s.eq_ignore_ascii_case(".codaris")
        || s.eq_ignore_ascii_case("node_modules")
        || s.eq_ignore_ascii_case("target")
        || s.eq_ignore_ascii_case("vendor")
        || s.eq_ignore_ascii_case("dist")
        || s.eq_ignore_ascii_case("build")
        || s.eq_ignore_ascii_case(".venv")
        || s.eq_ignore_ascii_case("__pycache__")
        || s.eq_ignore_ascii_case(".ssh")
        || s.eq_ignore_ascii_case(".aws")
        || s.eq_ignore_ascii_case(".azure")
        || s.eq_ignore_ascii_case(".kube")
        || s.eq_ignore_ascii_case(".docker")
        || s.eq_ignore_ascii_case(".gnupg")
        || s.eq_ignore_ascii_case(".gcloud")
        || s.eq_ignore_ascii_case(".terraform")
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn ends_with_ignore_ascii_case(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.is_char_boundary(s.len() - suffix.len())
        && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

fn contains_ignore_ascii_case(s: &str, needle: &str) -> bool {
    s.as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Skip well-known credentials and key material even when tracked in Git.
/// This does not guarantee secret-free snippets: secret scanning is a later milestone.
pub fn is_sensitive_filename(path: &Path) -> bool {
    let Some(file_name) = path.file_name() else {
        return false;
    };
    if let Some(s) = file_name.to_str() {
        return is_sensitive_filename_str(s);
    }
    let owned = file_name.to_string_lossy();
    is_sensitive_filename_str(&owned)
}

fn is_sensitive_filename_str(name: &str) -> bool {
    name.eq_ignore_ascii_case(".env")
        || starts_with_ignore_ascii_case(name, ".env.")
        || name.eq_ignore_ascii_case(".envrc")
        || name.eq_ignore_ascii_case(".npmrc")
        || name.eq_ignore_ascii_case(".pypirc")
        || name.eq_ignore_ascii_case(".netrc")
        || name.eq_ignore_ascii_case("_netrc")
        || name.eq_ignore_ascii_case(".git-credentials")
        || name.eq_ignore_ascii_case("id_rsa")
        || name.eq_ignore_ascii_case("id_ed25519")
        || name.eq_ignore_ascii_case("id_ecdsa")
        || name.eq_ignore_ascii_case("id_dsa")
        || name.eq_ignore_ascii_case("credentials.json")
        || name.eq_ignore_ascii_case("secrets.json")
        || name.eq_ignore_ascii_case("service-account.json")
        || name.eq_ignore_ascii_case("service_account.json")
        || (starts_with_ignore_ascii_case(name, "firebase-adminsdk-")
            && ends_with_ignore_ascii_case(name, ".json"))
        || ends_with_ignore_ascii_case(name, ".tfstate")
        || contains_ignore_ascii_case(name, ".tfstate.")
        || ends_with_ignore_ascii_case(name, ".tfvars")
        || ends_with_ignore_ascii_case(name, ".tfvars.json")
        || ends_with_ignore_ascii_case(name, ".jks")
        || ends_with_ignore_ascii_case(name, ".keystore")
        || ends_with_ignore_ascii_case(name, ".kdbx")
        || ends_with_ignore_ascii_case(name, ".pem")
        || ends_with_ignore_ascii_case(name, ".p12")
        || ends_with_ignore_ascii_case(name, ".pfx")
        || ends_with_ignore_ascii_case(name, ".key")
        || ends_with_ignore_ascii_case(name, ".ppk")
}

/// Admission policy for a *project-relative* path, shared across full scans,
/// targeted refreshes, indexed reads and semantic graph imports. Apply it
/// before serving an old cached entry, not only when building a new index.
/// Excluded build/credential directories and sensitive filenames are never
/// eligible, even if they were indexed by an older Codaris version.
pub fn is_disallowed_project_path(relative: &Path) -> bool {
    let mut any = false;
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return true;
        };
        any = true;
        if is_excluded_scan_entry(name)
            || is_sensitive_filename(Path::new(name))
            || platform::is_cloud_placeholder_name(name)
        {
            return true;
        }
    }
    !any
}

/// A cloud-sync placeholder whose data is not on this device (OneDrive Files
/// On-Demand / Cloud Files on Windows, APFS `SF_DATALESS` iCloud files on macOS).
/// Reading it would download it, so it is never read and never indexed.
pub fn is_cloud_only(metadata: &std::fs::Metadata) -> bool {
    platform::is_cloud_only_metadata(metadata)
}

const PRIVATE_KEY: &str = "[REDACTED:private-key]";

/// `redact_secrets` for consecutive lines of a file, joined again. The lines of a private key
/// carry no mark of their own, so they are masked by the header above them.
pub fn redact_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut in_key = false;
    let mut out = Vec::new();
    for line in lines {
        let body = line.trim_matches(|c: char| c.is_whitespace() || "\"'`,;+\\".contains(c));
        let body = body.strip_suffix("\\n").unwrap_or(body);
        let base64 = |c: char| c.is_ascii_alphanumeric() || "+/=".contains(c);
        // An encrypted key has `Name: value` lines and an empty one before its text.
        let preamble = body.is_empty() || body.contains(": ");
        if in_key && !preamble && body.chars().all(base64) {
            out.push(PRIVATE_KEY.to_owned());
            continue;
        }
        let shown = redact_secrets(line);
        in_key = in_key && preamble || shown.contains(PRIVATE_KEY) && !line.contains("-----END");
        out.push(shown.into_owned());
    }
    out.join("\n")
}

/// Best-effort masking of common credential shapes in text returned to a
/// model. This is a pattern list, not a guarantee that no secret survives.
pub fn redact_secrets(text: &str) -> std::borrow::Cow<'_, str> {
    use regex::Regex;
    use std::sync::OnceLock;
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", "[REDACTED:aws-key]"),
            (r"\bgh[pousr]_[A-Za-z0-9]{30,}\b", "[REDACTED:github-token]"),
            (r"\bgithub_pat_[A-Za-z0-9_]{22,}", "[REDACTED:github-token]"),
            (r"\bsk-(?:ant-)?[A-Za-z0-9_\-]{20,}", "[REDACTED:api-key]"),
            (r"\bxox[abprs]-[A-Za-z0-9-]{10,}", "[REDACTED:slack-token]"),
            // With the key itself where a string literal holds it on the same line.
            (
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----(?:(?:\\[nr]|[A-Za-z0-9+/=])+(?:-----END [A-Z ]*PRIVATE KEY-----)?)?",
                PRIVATE_KEY,
            ),
            (
                r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
                "[REDACTED:jwt]",
            ),
            (
                r#"(?i)(\b(?:password|passwd|pwd|secret|api[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret|private[_-]?key)\b["']?\s*[:=]\s*["'])[^"'\s]{6,}(["'])"#,
                "${1}[REDACTED:assignment]${2}",
            ),
            // Azure Storage / Service Bus / Cosmos connection strings.
            (
                r"(?i)(?:DefaultEndpointsProtocol|EndpointSuffix|SharedAccessKey|AccountKey)\s*=\s*[^;\s]{8,}",
                "[REDACTED:azure-connection-string]",
            ),
            // GCP service account / API key indicators.
            // Only this `type` marks a credential: `"type": "function"` is ordinary code.
            (r#"["](?:type["]\s*:\s*["]service_account|(?:project_id|private_key_id|private_key|client_email)["]\s*:\s*["][^"]{8,})["]"#,
             "[REDACTED:gcp-credential]"),
            (r"\bAIza[0-9A-Za-z_-]{35}\b", "[REDACTED:gcp-api-key]"),
            // Datadog, Stripe, SendGrid, Slack webhooks.
            (r"\bdd-[0-9a-f]{32}\b", "[REDACTED:datadog-key]"),
            (r"\bsk_(?:live|test)_[0-9a-zA-Z]{24,}\b", "[REDACTED:stripe-key]"),
            (r"\bSG\.[0-9A-Za-z\-_]{22,}\.[0-9A-Za-z\-_]{22,}", "[REDACTED:sendgrid-key]"),
            (r"https?://hooks\.slack\.com/services/T[A-Z0-9_]{8,}/B[A-Z0-9_]{8,}/[A-Za-z0-9]{24,}", "[REDACTED:slack-webhook]"),
        ]
        .into_iter()
        .filter_map(|(pattern, replacement)| Regex::new(pattern).ok().map(|r| (r, replacement)))
        .collect()
    });
    let mut current = std::borrow::Cow::Borrowed(text);
    for (pattern, replacement) in patterns {
        if pattern.is_match(&current) {
            current =
                std::borrow::Cow::Owned(pattern.replace_all(&current, *replacement).into_owned());
        }
    }
    current
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// SIDs of allow ACEs on `dir` that let a broad group read it: Everyone,
    /// Anonymous, Authenticated Users, Users, Guests.
    #[cfg(windows)]
    fn broad_readers(dir: &Path) -> Vec<String> {
        let script = "$a = (Get-Acl -LiteralPath $env:CODARIS_ACL_PROBE).Access | Where-Object { $_.AccessControlType -eq 'Allow' -and ($_.FileSystemRights -band 1) }; \
            $a | ForEach-Object { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value }";
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("CODARIS_ACL_PROBE", dir)
            // Under pwsh 7 (CI) the inherited module path makes Windows
            // PowerShell load pwsh's Get-Acl, which fails; 5.1 rebuilds its own.
            .env_remove("PSModulePath")
            .output()
            .expect("powershell");
        // An error must fail the check, never read as "no broad readers".
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|sid| {
                [
                    "S-1-1-0",
                    "S-1-5-7",
                    "S-1-5-11",
                    "S-1-5-32-545",
                    "S-1-5-32-546",
                ]
                .contains(sid)
            })
            .map(String::from)
            .collect()
    }

    /// The index cache holds raw source text: its directory must not be
    /// readable by other local accounts (THREAT_MODEL T5).
    #[cfg(windows)]
    #[test]
    fn index_directory_is_not_readable_by_other_local_accounts() {
        let probe = Path::new(r"C:\codaris-acl-probe").join(std::process::id().to_string());
        let dir = storage_dir(&probe).expect("storage dir");
        std::fs::create_dir_all(&dir).expect("create");
        let readers = broad_readers(&dir);
        // The check itself must see a broad grant when one exists.
        let granted = dir.join("granted");
        std::fs::create_dir(&granted).expect("granted");
        let status = std::process::Command::new("icacls")
            .arg(&granted)
            .arg("/grant")
            .arg("*S-1-1-0:(R)")
            .stdout(std::process::Stdio::null())
            .status()
            .expect("icacls");
        let detected = broad_readers(&granted);
        std::fs::remove_dir(&granted).expect("cleanup granted");
        std::fs::remove_dir(&dir).expect("cleanup");
        assert!(status.success());
        assert_eq!(detected, ["S-1-1-0"]);
        assert!(readers.is_empty(), "{readers:?}");
    }

    #[test]
    fn redaction_masks_known_credential_shapes_and_keeps_code() {
        for (input, leaked) in [
            ("let id = \"AKIAIOSFODNN7EXAMPLE\";", "AKIAIOSFODNN7EXAMPLE"),
            (
                "token = ghp_abcdefghijklmnopqrstuvwxyz0123456789",
                "ghp_abcdefghij",
            ),
            (
                "ANTHROPIC = 'sk-ant-api03-abcdefghijklmnopqrstuvwx'",
                "abcdefghijklmnop",
            ),
            ("-----BEGIN RSA PRIVATE KEY-----", "BEGIN RSA PRIVATE"),
            ("password = \"hunter2hunter2\"", "hunter2hunter2"),
            (
                "\"client_secret\": \"0123456789abcdef\"",
                "0123456789abcdef",
            ),
        ] {
            let output = redact_secrets(input);
            assert!(!output.contains(leaked), "{input} -> {output}");
            assert!(output.contains("[REDACTED"), "{output}");
        }
        assert_eq!(
            redact_secrets("fn password_strength(p: &str) -> u8"),
            "fn password_strength(p: &str) -> u8"
        );
        assert_eq!(
            redact_secrets("let secret = read_secret()?;"),
            "let secret = read_secret()?;"
        );
    }

    #[test]
    fn an_ordinary_type_field_is_not_a_credential() {
        let tool = r#"{"type": "function", "name": "zeta"}"#;
        assert_eq!(redact_secrets(tool), tool);
        let account = redact_secrets(r#"{"type": "service_account"}"#);
        assert!(account.contains("[REDACTED"), "{account}");
    }

    #[test]
    fn a_private_key_is_masked_with_its_text() {
        let key = "MIIEowIBAAKCAQEAaB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5bC7dE9fG1hJ";
        let (begin, end) = (
            "-----BEGIN RSA PRIVATE KEY-----",
            "-----END RSA PRIVATE KEY-----",
        );
        for text in [
            format!("k = \"\"\"{begin}\n{key}\n{key}\nqq==\n{end}\"\"\"\nuse(k)"),
            format!("k = \"{begin}\\n\" +\n    \"{key}\\n\" +\n    \"{key}\\n\" +\n    \"{end}\";\nuse(k)"),
            format!("{begin}\nProc-Type: 4,ENCRYPTED\n\n{key}\n{end}\nuse(k)"),
            format!("k = \"{begin}\\n{key}\\n{end}\\n\"\nuse(k)"),
        ] {
            let shown = redact_lines(text.lines());
            assert!(!shown.contains("MIIE") && !shown.contains("qq=="), "{shown}");
            assert_eq!(shown.lines().count(), text.lines().count(), "{shown}");
            assert!(shown.ends_with("\nuse(k)"), "{shown}");
        }
        // Code that only mentions the header keeps the lines after it.
        let code = format!("if text.contains(\"{begin}\") {{\n    refuse(text);\n}}");
        assert!(redact_lines(code.lines()).ends_with("{\n    refuse(text);\n}"));
    }

    #[cfg(windows)]
    #[test]
    fn repeated_windows_separators_share_a_single_index_key() {
        assert_eq!(
            normalized_relative_key(Path::new(r"src\\\\nested\\file.rs")).expect("normalize"),
            "src/nested/file.rs"
        );
        assert!(normalized_relative_key(Path::new(r"..\\outside.rs")).is_err());
        assert!(normalized_relative_key(Path::new(r"C:\\external.rs")).is_err());
    }

    #[test]
    fn rejects_sensitive_project_paths_but_not_ordinary_source() {
        for value in [
            ".envrc",
            ".npmrc",
            ".pypirc",
            ".netrc",
            "_netrc",
            ".git-credentials",
            "terraform.tfstate",
            "prod.tfstate.backup",
            "service-account.json",
            "config/staging.tfvars",
            "config/env.tfvars.json",
            "config/identity.jks",
            ".aws/credentials",
            ".kube/config",
            "src/.docker/config.json",
            "src/.ssh/id_custom",
            ".azure/accessTokens.json",
            ".terraform/terraform.tfstate",
            ".gcloud/application_default_credentials.json",
            "secrets/team.kdbx",
        ] {
            assert!(
                is_disallowed_project_path(Path::new(value)),
                "must exclude {value}"
            );
        }
        for value in [
            "src/main.rs",
            "src/secret_manager.rs",
            "tests/fixtures/aws_settings.rs",
            "src/auth_config.py",
            "crates/core/src/terraform.rs",
        ] {
            assert!(
                !is_disallowed_project_path(Path::new(value)),
                "legitimate code should remain eligible: {value}"
            );
        }
        assert!(is_disallowed_project_path(Path::new("../outside.rs")));
        assert!(is_disallowed_project_path(Path::new("")));
    }

    #[test]
    fn sensitive_filename_rules() {
        for value in [".env", ".env.production", "ID_RSA", "tls.pem", "prod.PFX"] {
            assert!(is_sensitive_filename(Path::new(value)), "{value}");
        }
        assert!(!is_sensitive_filename(Path::new("src/main.rs")));
    }

    #[cfg(unix)]
    #[test]
    fn index_directory_is_private_to_owner_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("private-index");
        ensure_private_dir(&dir).expect("ensure private dir");
        let mode = std::fs::metadata(&dir).expect("meta").permissions().mode();
        assert_eq!(mode & 0o077, 0, "expected 0700 permissions, got {:o}", mode);
    }

    #[test]
    fn display_path_strips_windows_verbatim_and_unc_prefixes() {
        assert_eq!(
            display_path(Path::new(r"\\?\C:\Users\dev\repo")),
            r"C:\Users\dev\repo"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\server\share\repo")),
            r"\\server\share\repo"
        );
        assert_eq!(display_path(Path::new("/tmp/repo")), "/tmp/repo");
    }

    #[test]
    fn icloud_stub_placeholders_are_disallowed() {
        assert!(is_disallowed_project_path(Path::new("src/.main.rs.icloud")));
        assert!(!is_disallowed_project_path(Path::new("src/icloud.rs")));
    }

    #[test]
    fn project_root_accepts_worktree_gitfile() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join("sub")).expect("create fixture");
        std::fs::write(tmp.path().join(".git"), "gitdir: unused").expect("write fixture");
        assert_eq!(
            project_root(&tmp.path().join("sub")).expect("root"),
            tmp.path().canonicalize().expect("canonical")
        );
    }

    // =====================================================================
    // Property-based tests (proptest)
    // =====================================================================

    proptest::proptest! {
        /// Every rejected path fails because it is empty, contains a non-normal
        /// component (`..`, `.`, root/prefix), or contains an excluded/sensitive
        /// component.
        fn prop_disallowed_paths_have_explicit_reason(path in any::<String>()) {
            prop_assume!(!path.contains('\0'));
            prop_assume!(path.len() <= 40);
            let p = Path::new(&path);
            if is_disallowed_project_path(p) {
                let mut has_normal = false;
                let mut reason = false;
                for c in p.components() {
                    match c {
                        Component::Normal(name) => {
                            has_normal = true;
                            if is_excluded_scan_entry(name)
                                || is_sensitive_filename(Path::new(name))
                                || platform::is_cloud_placeholder_name(name)
                            {
                                reason = true;
                            }
                        }
                        _ => reason = true,
                    }
                }
                prop_assert!(
                    !has_normal || reason,
                    "path {:?} was rejected without a documented policy reason", path
                );
            }
        }

        /// Sensitive filenames are always rejected regardless of case or directory.
        fn prop_sensitive_filenames_always_rejected(
            prefix in "[a-z0-9_-]{0,8}",
            base in prop::sample::select(vec![
                ".env", ".env.production", ".envrc", ".npmrc", ".pypirc", ".netrc",
                "_netrc", ".git-credentials", "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa",
                "credentials.json", "secrets.json", "service-account.json",
                "service_account.json", "prod.tfstate", "vars.tfvars", "vars.tfvars.json",
                "store.jks", "store.keystore", "vault.kdbx", "cert.pem", "cert.p12",
                "cert.pfx", "tls.key", "putty.ppk",
            ]),
            uppercase in any::<bool>(),
        ) {
            let name = if uppercase { base.to_ascii_uppercase() } else { base.to_owned() };
            let path_str = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            prop_assert!(
                is_sensitive_filename(Path::new(&path_str)),
                "sensitive path {:?} was not rejected", path_str
            );
        }

        /// Known secret shapes embedded in arbitrary ASCII text are always masked.
        fn prop_redact_secrets_hides_patterns(
            before in "[a-zA-Z0-9 ,.;()]{0,30}",
            secret in prop::sample::select(vec![
                "AKIAIOSFODNN7EXAMPLE",
                "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
                "sk-ant-api03-abcdefghijklmnopqrstuvwx",
                "-----BEGIN RSA PRIVATE KEY-----",
                "password = \"hunter2hunter2\"",
                "\"client_secret\": \"0123456789abcdef\"",
            ]),
            after in "[a-zA-Z0-9 ,.;()]{0,30}",
        ) {
            let input = format!("{before} {secret} {after}");
            let output = redact_secrets(&input);
            prop_assert!(
                output.contains("[REDACTED"),
                "secret {:?} was not redacted in {:?}", secret, output
            );
            prop_assert!(
                !output.contains(secret),
                "raw secret {:?} survived in {:?}", secret, output
            );
        }

        /// normalized_relative_key is idempotent for valid relative paths.
        fn prop_normalize_idempotent(path in any::<String>()) {
            prop_assume!(!path.contains('\0'));
            prop_assume!(path.len() <= 40);
            prop_assume!(path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/')));
            let p = Path::new(&path);
            match normalized_relative_key(p) {
                Ok(k) => {
                    let second = normalized_relative_key(Path::new(&k));
                    match second {
                        Ok(k2) => prop_assert_eq!(k2, k),
                        Err(_) => prop_assert!(false, "re-parse of valid key {:?} failed", k),
                    }
                }
                Err(_) => prop_assert!(true),
            }
        }
    }
}
