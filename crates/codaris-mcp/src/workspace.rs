//! Which project a call is about.
//!
//! Claude Code and Codex start the server in the project. Other clients start it in the home
//! folder, in `/` or in their own program folder, and say which folder is open through MCP
//! roots, or not at all. The project comes from, in this order: `--project`, the `project`
//! argument of a call, the client's roots, the folder the server was started in. A shared
//! folder (home, `/`, program folders) is never taken for a project.
//!
//! The boundary stays one project per call. Once a project is known, `project` can only name
//! that project or another root of the client. Only a server that knows none accepts a path,
//! and only of a folder with a repository or a build manifest.

use codaris_core::{has_project_marker, is_shared_location, project_root};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where the server was told to look for its project.
#[derive(Debug, Clone)]
pub enum Start {
    /// `--project` or `CODARIS_PROJECT`: this one and no other.
    Fixed(PathBuf),
    /// The folder the client started the server in, which may say nothing.
    Folder(PathBuf),
}

/// How long the first question waits for the answer to `roots/list`.
pub(crate) const ROOTS_WAIT: Duration = Duration::from_secs(2);
/// How long the roots given with one modern request stand for the following ones.
const ROOTS_FRESH: Duration = Duration::from_secs(60);
pub(crate) const ROOTS_REQUEST: &str = "codaris-roots";
const MAX_ROOTS: usize = 32;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Nothing says which project is open.
    Unknown,
    /// Several folders are open and none was named.
    Several(Vec<String>),
    /// `project` names a folder outside the ones this server may read.
    Outside,
    /// `project` is not a folder that holds a project.
    NotAProject,
    /// `project` is not text.
    Invalid,
}

#[derive(Debug, Default)]
pub(crate) struct Workspace {
    own: Option<PathBuf>,
    fixed: bool,
    roots: Vec<PathBuf>,
    /// The client can be asked for its roots.
    offers_roots: bool,
    /// When `roots/list` was sent, while its answer is outstanding.
    asked: Option<Instant>,
    told: Option<Instant>,
}

impl Workspace {
    pub(crate) fn new(start: &Start) -> Self {
        let (own, fixed) = match start {
            Start::Fixed(folder) => (Some(folder.clone()), true),
            Start::Folder(folder) => (usable(folder), false),
        };
        Self {
            own,
            fixed,
            ..Self::default()
        }
    }

    /// Whether the client has to be asked: a fixed project needs no second opinion.
    pub(crate) fn wants_roots(&self) -> bool {
        self.offers_roots && !self.fixed
    }

    pub(crate) fn initialized_by(&mut self, request: &Value) {
        self.offers_roots = request
            .pointer("/params/capabilities/roots")
            .is_some_and(Value::is_object);
    }

    pub(crate) fn asking(&mut self) -> Value {
        self.asked = Some(Instant::now());
        json!({"jsonrpc":"2.0","id":ROOTS_REQUEST,"method":"roots/list"})
    }

    /// How much longer a question should wait for the roots, if it should.
    pub(crate) fn still_waiting(&self) -> Option<Duration> {
        let left = ROOTS_WAIT.checked_sub(self.asked?.elapsed())?;
        (!left.is_zero()).then_some(left)
    }

    pub(crate) fn stop_waiting(&mut self) {
        self.asked = None;
    }

    /// Takes the client's answer to `roots/list`. An error leaves what is known.
    pub(crate) fn answered(&mut self, response: &Value) {
        self.asked = None;
        if let Some(result) = response.get("result") {
            self.take(result);
        }
    }

    fn take(&mut self, listed: &Value) {
        let mut roots = Vec::new();
        let listed = listed.get("roots").and_then(Value::as_array);
        for root in listed.into_iter().flatten().take(MAX_ROOTS) {
            let folder = root.get("uri").and_then(Value::as_str).and_then(file_uri);
            if let Some(project) = folder.as_deref().and_then(usable) {
                if !roots.contains(&project) {
                    roots.push(project);
                }
            }
        }
        self.roots = roots;
        self.told = Some(Instant::now());
    }

    /// Whether this request must first be sent back for the client's roots (2026-07-28 and
    /// later, where a server cannot ask by itself).
    pub(crate) fn needs_input(&mut self, request: &Value) -> bool {
        if self.fixed || self.own.is_some() {
            return false;
        }
        if let Some(given) = request.pointer("/params/inputResponses/roots") {
            self.take(given);
            return false;
        }
        let offers = request
            .pointer("/params/_meta")
            .and_then(|meta| meta.get("io.modelcontextprotocol/clientCapabilities"))
            .and_then(|capabilities| capabilities.get("roots"))
            .is_some_and(Value::is_object);
        let named = request.pointer("/params/arguments/project").is_some();
        let fresh = self.told.is_some_and(|told| told.elapsed() < ROOTS_FRESH);
        offers && !named && !fresh
    }

    /// The project a call is about.
    pub(crate) fn resolve(&self, named: Option<&Value>) -> Result<PathBuf, Refusal> {
        let named = match named {
            None => return self.usual(),
            Some(named) => named.as_str().ok_or(Refusal::Invalid)?.trim(),
        };
        // A client that passes its placeholder on unexpanded has named nothing.
        if named.is_empty() || named.contains("${") {
            return self.usual();
        }
        let folder = file_uri(named).unwrap_or_else(|| PathBuf::from(named));
        if !folder.is_absolute() {
            let mut same = self.known().filter(|known| {
                known
                    .file_name()
                    .is_some_and(|name| Some(name) == folder.file_name())
            });
            return same.next().cloned().ok_or(Refusal::Outside);
        }
        let known = |folder: &Path| {
            let within = |known: &&PathBuf| folder.starts_with(known);
            self.known()
                .filter(within)
                .max_by_key(|k| k.as_os_str().len())
                .cloned()
        };
        // Without a known project any folder may be tried, so say which of the two is wrong.
        let bound = self.known().next().is_some();
        let Ok(folder) = folder.canonicalize() else {
            return Err(if bound {
                Refusal::Outside
            } else {
                Refusal::NotAProject
            });
        };
        if let Some(project) = known(&folder) {
            return Ok(project);
        }
        if bound {
            return Err(Refusal::Outside);
        }
        if !folder.is_dir() || !has_project_marker(&folder) {
            return Err(Refusal::NotAProject);
        }
        usable(&folder).ok_or(Refusal::NotAProject)
    }

    /// The project of a call that names none.
    pub(crate) fn usual(&self) -> Result<PathBuf, Refusal> {
        if self.fixed || self.roots.is_empty() {
            return self.own.clone().ok_or(Refusal::Unknown);
        }
        // The folder the client chose for the server, where it is one of the open ones.
        if let Some(own) = self.own.as_ref().filter(|own| self.roots.contains(own)) {
            return Ok(own.clone());
        }
        match self.roots.as_slice() {
            [only] => Ok(only.clone()),
            several => Err(Refusal::Several(
                several.iter().map(|p| name_of(p)).collect(),
            )),
        }
    }

    /// Where the usual project comes from, for a user who asks why the wrong one answers.
    pub(crate) fn describe(&self) -> Value {
        let found = self.usual();
        let source = match &found {
            Err(_) => "none",
            Ok(_) if self.fixed => "--project",
            Ok(own) if self.own.as_ref() == Some(own) => "start-folder",
            Ok(_) => "client-roots",
        };
        json!({
            "folder": found.as_deref().ok().map(name_of),
            "found_by": source,
            "open_folders": self.roots.iter().map(|p| name_of(p)).collect::<Vec<_>>(),
        })
    }

    fn known(&self) -> impl Iterator<Item = &PathBuf> {
        let roots = if self.fixed { &[][..] } else { &self.roots[..] };
        // The start folder counts only until the client has said what is open.
        let own = self
            .own
            .as_ref()
            .filter(|own| roots.is_empty() || roots.contains(own));
        own.into_iter().chain(roots)
    }
}

impl Refusal {
    /// What the model reads. No path of this machine: only names the client gave.
    pub(crate) fn text(&self) -> String {
        const AGAIN: &str =
            "Ask again with project set to the absolute path of the folder that is open in the editor.";
        match self {
            Self::Unknown => format!(
                "Codaris does not know which project is open: the client started it outside any project (home, / or a program folder) and named no workspace folder. This is NOT an empty project. {AGAIN} The user can fix it for good by starting the server with: codaris mcp --project <folder>, or by setting cwd in the client's MCP settings."
            ),
            Self::Several(names) => format!(
                "Several folders are open: {}. Ask again with project set to one of these names.",
                names.join(", ")
            ),
            Self::Outside => "That folder is not the project this server is open for, nor another folder the client has open. Leave project out, or have the user open that folder.".to_owned(),
            Self::NotAProject => format!(
                "project does not name a project folder: it must exist, be an absolute path, and hold a Git repository or a build manifest (Cargo.toml, package.json, pyproject.toml, go.mod, pom.xml, ...). {AGAIN}"
            ),
            Self::Invalid => "project must be a text: the absolute path of a folder".to_owned(),
        }
    }
}

fn name_of(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || "project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The project that `folder` is or belongs to, unless it is a place that many things share.
fn usable(folder: &Path) -> Option<PathBuf> {
    let folder = folder.canonicalize().ok()?;
    if is_shared_location(&folder) {
        return None;
    }
    project_root(&folder).ok()
}

/// The path of a `file://` URI on this machine.
fn file_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("file://"))
        .and_then(|_| uri.get(7..))?;
    let path = rest.split(['?', '#']).next()?;
    // `file:///path` and `file://localhost/path`; another host is a network share.
    let (host, path) = path.split_at(path.find('/')?);
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        let code = (byte == b'%')
            .then(|| tail.get(..2).and_then(|hex| std::str::from_utf8(hex).ok()))
            .flatten()
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        bytes.push(code.unwrap_or(byte));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    let path = String::from_utf8(bytes).ok()?;
    if path.contains('\0') {
        return None;
    }
    let local = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    if cfg!(windows) {
        let drive = path
            .strip_prefix('/')
            .filter(|p| p.as_bytes().get(1) == Some(&b':'));
        return match (local, drive) {
            (true, Some(drive)) => Some(PathBuf::from(drive.replace('/', "\\"))),
            (true, None) => None,
            (false, _) => Some(PathBuf::from(format!(
                "\\\\{host}{}",
                path.replace('/', "\\")
            ))),
        };
    }
    local.then(|| PathBuf::from(path))
}

/// Tells the model how to name a project, in the tools of a server that cannot know it.
pub(crate) fn offer_project(workspace: &Workspace, listed: &mut Value) {
    let refused = match workspace.usual() {
        Ok(_) if workspace.roots.len() < 2 => return,
        other => other.err(),
    };
    let tools = listed
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut);
    for tool in tools.into_iter().flatten() {
        if tool["name"] == "codaris_capabilities" {
            continue;
        }
        let Some(schema) = tool.get_mut("inputSchema") else {
            continue;
        };
        schema["properties"]["project"] = match &refused {
            Some(Refusal::Unknown) => json!({"type":"string","maxLength":4096,
                "description":"Absolute path of the project folder that is open in the editor"}),
            _ => json!({"type":"string","maxLength":4096,
                "enum": workspace.roots.iter().map(|p| name_of(p)).collect::<Vec<_>>(),
                "description":"Which of the open folders"}),
        };
        if refused.is_some() {
            match schema.get_mut("required").and_then(Value::as_array_mut) {
                Some(required) => required.push(json!("project")),
                None => schema["required"] = json!(["project"]),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::fs;

    fn project(disk: &Path, name: &str) -> PathBuf {
        let folder = disk.join(name);
        fs::create_dir_all(folder.join(".git")).expect("project");
        folder.canonicalize().expect("canonical")
    }

    fn uri(folder: &Path) -> String {
        let path = codaris_core::display_path(folder).replace('\\', "/");
        format!(
            "file://{}{}",
            if path.starts_with('/') { "" } else { "/" },
            path
        )
        .replace(' ', "%20")
    }

    fn roots(folders: &[&Path]) -> Value {
        let roots: Vec<Value> = folders.iter().map(|f| json!({"uri": uri(f)})).collect();
        json!({"id": ROOTS_REQUEST, "result": {"roots": roots}})
    }

    /// A server started in `/`, as some editors do.
    fn nowhere() -> Workspace {
        Workspace::new(&Start::Folder(PathBuf::from("/")))
    }

    #[test]
    fn a_server_started_nowhere_says_so_instead_of_reading_everything() {
        let workspace = nowhere();
        assert_eq!(workspace.resolve(None), Err(Refusal::Unknown));
        assert!(Refusal::Unknown.text().contains("NOT an empty project"));
        assert_eq!(workspace.describe()["found_by"], "none");
    }

    #[test]
    fn the_folder_the_client_has_open_is_the_project() {
        let disk = tempfile::tempdir().expect("disk");
        let open = project(disk.path(), "my shop");
        let mut workspace = nowhere();
        workspace.answered(&roots(&[&open]));
        assert_eq!(workspace.resolve(None), Ok(open));
        assert_eq!(workspace.describe()["found_by"], "client-roots");
    }

    #[test]
    fn an_open_folder_wins_over_the_one_the_editor_was_started_in() {
        let disk = tempfile::tempdir().expect("disk");
        let (started, open) = (project(disk.path(), "a"), project(disk.path(), "b"));
        let mut workspace = Workspace::new(&Start::Folder(started.clone()));
        assert_eq!(workspace.resolve(None), Ok(started.clone()));
        workspace.answered(&roots(&[&open]));
        assert_eq!(workspace.resolve(None), Ok(open.clone()));
        // The folder it was started in is then as foreign as any other.
        assert_eq!(
            workspace.resolve(Some(&json!(started))),
            Err(Refusal::Outside)
        );
        workspace.answered(&roots(&[&open, &started]));
        assert_eq!(workspace.resolve(None), Ok(started));
    }

    #[test]
    fn one_of_several_open_folders_has_to_be_named() {
        let disk = tempfile::tempdir().expect("disk");
        let (web, api) = (project(disk.path(), "web"), project(disk.path(), "api"));
        let mut workspace = nowhere();
        workspace.answered(&roots(&[&web, &api]));
        assert_eq!(
            workspace.resolve(None),
            Err(Refusal::Several(vec!["web".into(), "api".into()]))
        );
        assert_eq!(workspace.resolve(Some(&json!("api"))), Ok(api.clone()));
        assert_eq!(workspace.resolve(Some(&json!(uri(&api)))), Ok(api));
        assert_eq!(
            workspace.resolve(Some(&json!("other"))),
            Err(Refusal::Outside)
        );
    }

    #[test]
    fn a_known_project_cannot_be_left() {
        let disk = tempfile::tempdir().expect("disk");
        let (own, other) = (project(disk.path(), "own"), project(disk.path(), "other"));
        fs::create_dir_all(own.join("src")).expect("src");
        for start in [Start::Fixed(own.clone()), Start::Folder(own.clone())] {
            let workspace = Workspace::new(&start);
            assert_eq!(
                workspace.resolve(Some(&json!(own.join("src")))),
                Ok(own.clone())
            );
            for outside in [
                json!(other),
                json!(own.join("../other")),
                json!("/"),
                json!("gone"),
            ] {
                assert_eq!(
                    workspace.resolve(Some(&outside)),
                    Err(Refusal::Outside),
                    "{outside}"
                );
            }
        }
        // Not by the client's roots either, once the user has fixed it.
        let mut fixed = Workspace::new(&Start::Fixed(own.clone()));
        fixed.answered(&roots(&[&other]));
        assert_eq!(fixed.resolve(None), Ok(own));
        assert_eq!(fixed.resolve(Some(&json!(other))), Err(Refusal::Outside));
    }

    #[test]
    fn a_server_that_knows_no_project_takes_only_project_folders() {
        let disk = tempfile::tempdir().expect("disk");
        let open = project(disk.path(), "open");
        let plain = disk.path().join("plain");
        fs::create_dir_all(&plain).expect("plain");
        // "/" on Unix, a drive on Windows, where "/" alone is a relative path.
        let top = disk.path().ancestors().last().expect("root");
        let workspace = nowhere();
        assert_eq!(workspace.resolve(Some(&json!(open))), Ok(open.clone()));
        for refused in [json!(plain), json!(top), json!(disk.path().join("gone"))] {
            assert_eq!(
                workspace.resolve(Some(&refused)),
                Err(Refusal::NotAProject),
                "{refused}"
            );
        }
        assert_eq!(workspace.resolve(Some(&json!(7))), Err(Refusal::Invalid));
        // What a client leaves unexpanded is no name.
        let literal = json!("${workspaceFolder}");
        assert_eq!(workspace.resolve(Some(&literal)), Err(Refusal::Unknown));
        // Naming one project does not make it the answer to calls that name none.
        assert_eq!(workspace.resolve(None), Err(Refusal::Unknown));
    }

    #[test]
    fn roots_that_are_shared_folders_are_not_projects() {
        let mut workspace = nowhere();
        workspace.answered(&json!({"result":{"roots":[
            {"uri":"file:///"},{"uri":"https://example.com/x"},{"uri":7},{}]}}));
        assert_eq!(workspace.resolve(None), Err(Refusal::Unknown));
        workspace.answered(&json!({"error":{"code":-32601,"message":"Roots not supported"}}));
        assert_eq!(workspace.resolve(None), Err(Refusal::Unknown));
    }

    #[test]
    #[cfg(not(windows))]
    fn file_uris_become_paths() {
        for (uri, path) in [
            (
                "file:///home/ada/caf%C3%A9%20shop",
                Some("/home/ada/café shop"),
            ),
            ("FILE://localhost/srv/a%2Bb", Some("/srv/a+b")),
            ("file:///srv/100%", Some("/srv/100%")),
            ("file://server/share", None),
            ("https://a/b", None),
            ("/srv/a", None),
        ] {
            assert_eq!(file_uri(uri), path.map(PathBuf::from), "{uri}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn file_uris_become_paths() {
        for (uri, path) in [
            (
                "file:///c%3A/Users/Ada/my%20shop",
                Some(r"c:\Users\Ada\my shop"),
            ),
            ("file:///C:/src", Some(r"C:\src")),
            ("file://server/share/src", Some(r"\\server\share\src")),
        ] {
            assert_eq!(file_uri(uri), path.map(PathBuf::from), "{uri}");
        }
    }
}
