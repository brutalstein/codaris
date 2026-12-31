//! Small MCP JSON-RPC stdio adapter. Each line is one UTF-8 JSON-RPC message.
//! No network listener, telemetry upload or credential interception.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![warn(clippy::all)]

mod schema;
mod tools;
mod transport;
mod workspace;

pub use workspace::Start;

use codaris_core::languages::{Calls, Language};
use schema::{
    offer_repositories, tools_list_payload, INSTRUCTIONS, MAX_TASK_BYTES, PROJECT_UNKNOWN,
};
use serde_json::{json, Value};
use std::cell::{RefCell, RefMut};
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use tools::{
    bounded_usize_arg, compact_format, execute_architecture, execute_investigate, execute_trace,
    failed, report_payload, saved_repository,
};
use transport::{error, guarded, parse, read_frame, send, success, Frame};
use workspace::{offer_project, Workspace, ROOTS_REQUEST};

/// Modern (per-request `_meta`) revision first, then legacy `initialize` revisions.
const MODERN_VERSION: &str = "2026-07-28";
const LEGACY_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// Cap the number of simultaneously watched saved repositories in one MCP
/// process so querying many `codaris look` clones cannot exhaust OS watcher limits.
const MAX_WATCHED_SESSIONS: usize = 8;

struct WatchedSession {
    last_used: u64,
    backend: codaris_watch::SearchBackend,
}

#[derive(Default)]
struct SessionPool {
    /// The project of calls that name none: its watcher is never the one given up.
    primary: Option<PathBuf>,
    tick: u64,
    entries: HashMap<PathBuf, WatchedSession>,
}

impl SessionPool {
    fn get_or_create(&mut self, root: &Path) -> &mut codaris_watch::SearchBackend {
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        if !self.entries.contains_key(root) && self.entries.len() >= MAX_WATCHED_SESSIONS {
            if let Some(evict) = self
                .entries
                .iter()
                .filter(|(path, _)| Some(*path) != self.primary.as_ref())
                .min_by_key(|(_, session)| session.last_used)
                .map(|(path, _)| path.clone())
            {
                self.entries.remove(&evict);
            }
        }
        let entry = self
            .entries
            .entry(root.to_path_buf())
            .or_insert_with(|| WatchedSession {
                last_used: now,
                backend: codaris_watch::SearchBackend::new(root),
            });
        entry.last_used = now;
        &mut entry.backend
    }
}

type DynError = Box<dyn std::error::Error + Send + Sync>;

trait ToolBackend {
    fn search(
        &mut self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<codaris_index::SearchReport, DynError>;
    fn search_symbols(
        &mut self,
        root: &Path,
        name: &str,
        limit: usize,
    ) -> Result<codaris_index::SymbolSearchReport, DynError>;
    fn inspect_file(
        &mut self,
        root: &Path,
        relative: &Path,
    ) -> Result<Option<codaris_syntax::Analysis>, DynError>;
    fn context(
        &mut self,
        root: &Path,
        task: &str,
        budget: usize,
    ) -> Result<codaris_index::ContextReport, DynError>;
    fn trace(
        &mut self,
        root: &Path,
        question: &codaris_relations::Question,
    ) -> codaris_relations::Result<codaris_relations::Answer> {
        codaris_relations::trace(root, question)
    }
    fn investigate(
        &mut self,
        root: &Path,
        inquiry: &codaris_relations::Inquiry,
    ) -> codaris_relations::Result<codaris_relations::Investigation> {
        codaris_relations::investigate(root, inquiry)
    }
    fn architecture(
        &mut self,
        root: &Path,
        asked: &codaris_index::architecture::Request,
    ) -> codaris_relations::Result<codaris_index::architecture::Architecture> {
        codaris_index::architecture::architecture(root, asked)
    }
    fn overview(&mut self, root: &Path) -> Result<codaris_index::ProjectOverview, DynError> {
        codaris_index::overview(root)
    }
    fn rank(
        &mut self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<codaris_index::RankReport, DynError> {
        codaris_index::rank(root, query, limit)
    }
    fn impact(
        &mut self,
        root: &Path,
        relative: &Path,
        depth: usize,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::ImpactReport> {
        codaris_relations::impact(root, relative, depth, limit)
    }
    fn blast_radius(
        &mut self,
        root: &Path,
        relative: &Path,
        depth: usize,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::ImpactReport> {
        codaris_relations::blast_radius(root, relative, depth, limit)
    }
    fn symbol_evidence(
        &mut self,
        root: &Path,
        symbol: &str,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::SymbolEvidenceReport> {
        codaris_relations::symbol_evidence(root, symbol, limit)
    }
    fn symbol_at(
        &mut self,
        root: &Path,
        relative: &Path,
        line: usize,
        column: usize,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::SymbolAtReport> {
        codaris_relations::symbol_at(root, relative, line, column, limit)
    }
    fn stale_semantic_report(
        &mut self,
        root: &Path,
    ) -> codaris_relations::Result<codaris_relations::StaleSemanticReport> {
        codaris_relations::stale_semantic_report(root)
    }
}

struct SessionBackend<'a> {
    sessions: &'a RefCell<SessionPool>,
}

impl SessionBackend<'_> {
    fn session(&self, root: &Path) -> RefMut<'_, codaris_watch::SearchBackend> {
        RefMut::map(self.sessions.borrow_mut(), |pool| pool.get_or_create(root))
    }

    fn warm(&self, root: &Path) -> Result<(PathBuf, codaris_index::SyncStats), DynError> {
        let mut session = self.session(root);
        let sync = session.reconcile_stats()?;
        let index = session.database()?;
        Ok((index, sync))
    }
}

impl ToolBackend for SessionBackend<'_> {
    fn search(
        &mut self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<codaris_index::SearchReport, DynError> {
        self.session(root).search(query, limit)
    }
    fn search_symbols(
        &mut self,
        root: &Path,
        name: &str,
        limit: usize,
    ) -> Result<codaris_index::SymbolSearchReport, DynError> {
        self.session(root).search_symbols(name, limit)
    }
    fn inspect_file(
        &mut self,
        root: &Path,
        relative: &Path,
    ) -> Result<Option<codaris_syntax::Analysis>, DynError> {
        self.session(root).inspect_file(relative)
    }
    fn context(
        &mut self,
        root: &Path,
        task: &str,
        budget: usize,
    ) -> Result<codaris_index::ContextReport, DynError> {
        self.session(root).context(task, budget)
    }
    fn trace(
        &mut self,
        root: &Path,
        question: &codaris_relations::Question,
    ) -> codaris_relations::Result<codaris_relations::Answer> {
        let (index, _) = self.warm(root)?;
        codaris_relations::trace_in_db(root, &index, question)
    }
    fn investigate(
        &mut self,
        root: &Path,
        inquiry: &codaris_relations::Inquiry,
    ) -> codaris_relations::Result<codaris_relations::Investigation> {
        let (index, _) = self.warm(root)?;
        codaris_relations::investigate_in_db(root, &index, inquiry)
    }
    fn architecture(
        &mut self,
        root: &Path,
        asked: &codaris_index::architecture::Request,
    ) -> codaris_relations::Result<codaris_index::architecture::Architecture> {
        let (index, _) = self.warm(root)?;
        codaris_index::architecture::architecture_in_db(root, &index, asked)
    }
    fn overview(&mut self, root: &Path) -> Result<codaris_index::ProjectOverview, DynError> {
        let (index, sync) = self.warm(root)?;
        codaris_index::overview_in_db(root, &index, sync)
    }
    fn rank(
        &mut self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<codaris_index::RankReport, DynError> {
        let (index, sync) = self.warm(root)?;
        codaris_index::rank_in_db(root, &index, query, limit, sync)
    }
    fn impact(
        &mut self,
        root: &Path,
        relative: &Path,
        depth: usize,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::ImpactReport> {
        let (index, _) = self.warm(root)?;
        codaris_relations::impact_in_db(root, &index, relative, depth, limit)
    }
    fn blast_radius(
        &mut self,
        root: &Path,
        relative: &Path,
        depth: usize,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::ImpactReport> {
        let (index, _) = self.warm(root)?;
        codaris_relations::blast_radius_in_db(root, &index, relative, depth, limit)
    }
    fn symbol_evidence(
        &mut self,
        root: &Path,
        symbol: &str,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::SymbolEvidenceReport> {
        let (index, _) = self.warm(root)?;
        codaris_relations::symbol_evidence_at_index(root, &index, symbol, limit)
    }
    fn symbol_at(
        &mut self,
        root: &Path,
        relative: &Path,
        line: usize,
        column: usize,
        limit: usize,
    ) -> codaris_relations::Result<codaris_relations::SymbolAtReport> {
        let (index, _) = self.warm(root)?;
        codaris_relations::symbol_at_in_db(root, &index, relative, line, column, limit)
    }
    fn stale_semantic_report(
        &mut self,
        root: &Path,
    ) -> codaris_relations::Result<codaris_relations::StaleSemanticReport> {
        let (index, _) = self.warm(root)?;
        codaris_relations::stale_semantic_report_in_db(root, &index)
    }
}

struct ClosureBackend<F, S, I, C> {
    search: F,
    symbol_search: S,
    inspect: I,
    context: C,
}

impl<F, S, I, C> ToolBackend for ClosureBackend<F, S, I, C>
where
    F: FnMut(&Path, &str, usize) -> Result<codaris_index::SearchReport, DynError>,
    S: FnMut(&Path, &str, usize) -> Result<codaris_index::SymbolSearchReport, DynError>,
    I: FnMut(&Path, &Path) -> Result<Option<codaris_syntax::Analysis>, DynError>,
    C: FnMut(&Path, &str, usize) -> Result<codaris_index::ContextReport, DynError>,
{
    fn search(
        &mut self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> Result<codaris_index::SearchReport, DynError> {
        (self.search)(root, query, limit)
    }
    fn search_symbols(
        &mut self,
        root: &Path,
        name: &str,
        limit: usize,
    ) -> Result<codaris_index::SymbolSearchReport, DynError> {
        (self.symbol_search)(root, name, limit)
    }
    fn inspect_file(
        &mut self,
        root: &Path,
        relative: &Path,
    ) -> Result<Option<codaris_syntax::Analysis>, DynError> {
        (self.inspect)(root, relative)
    }
    fn context(
        &mut self,
        root: &Path,
        task: &str,
        budget: usize,
    ) -> Result<codaris_index::ContextReport, DynError> {
        (self.context)(root, task, budget)
    }
}

pub fn serve(start: &Start) -> io::Result<()> {
    // Read on a thread of its own, so that a question can wait a bounded time for the
    // client's answer to `roots/list` while other messages keep arriving.
    let (sender, incoming) = mpsc::sync_channel(64);
    std::thread::spawn(move || {
        let mut input = BufReader::new(io::stdin());
        loop {
            let read = read_frame(&mut input).transpose();
            let Some(frame) = read else { break };
            let broken = frame.is_err();
            if sender.send(frame).is_err() || broken {
                break;
            }
        }
    });
    serve_frames(start, &incoming, &mut io::stdout().lock())
}

type Incoming = Receiver<io::Result<Frame>>;

/// One MCP session, from its messages to its answers.
struct Connection<'a, W: Write> {
    workspace: Workspace,
    // Created lazily when the first search arrives: no expensive startup scan on initialize.
    // One per project asked about: this one, and saved repositories named by `repo`.
    sessions: RefCell<SessionPool>,
    incoming: &'a Incoming,
    /// Read while waiting for the client's roots, still to be answered in order.
    held: VecDeque<Value>,
    output: &'a mut W,
}

fn serve_frames(start: &Start, incoming: &Incoming, output: &mut impl Write) -> io::Result<()> {
    let mut connection = Connection {
        workspace: Workspace::new(start),
        sessions: RefCell::new(SessionPool::default()),
        incoming,
        held: VecDeque::new(),
        output,
    };
    loop {
        let message = match connection.held.pop_front() {
            Some(held) => held,
            None => match incoming.recv() {
                Err(_) => return Ok(()),
                Ok(frame) => match connection.read(frame?)? {
                    Some(message) => message,
                    None => continue,
                },
            },
        };
        connection.receive(&message)?;
    }
}

impl<W: Write> Connection<'_, W> {
    /// A message to answer; what is none is refused here.
    fn read(&mut self, frame: Frame) -> io::Result<Option<Value>> {
        match parse(frame) {
            None => Ok(None),
            Some(Ok(message)) => Ok(Some(message)),
            Some(Err(refusal)) => send(self.output, &refusal).map(|()| None),
        }
    }

    fn receive(&mut self, message: &Value) -> io::Result<()> {
        let method = message.get("method").and_then(Value::as_str);
        let answers = message.get("result").is_some() || message.get("error").is_some();
        if method.is_none() && answers {
            // An answer to this server's own request; any other is a stray and gets no reply.
            if message.get("id") == Some(&json!(ROOTS_REQUEST)) {
                self.workspace.answered(message);
            }
            return Ok(());
        }
        match method {
            Some("initialize") => self.workspace.initialized_by(message),
            // Some clients announce their roots before the handshake: nothing to ask yet.
            Some("notifications/initialized" | "notifications/roots/list_changed")
                if self.workspace.wants_roots() =>
            {
                let request = self.workspace.asking();
                return send(self.output, &request);
            }
            Some("tools/list" | "tools/call") => self.await_roots()?,
            _ => {}
        }
        let (workspace, sessions) = (&mut self.workspace, &self.sessions);
        let response = guarded(message, |request| respond(request, workspace, sessions));
        match response {
            Some(response) => send(self.output, &response),
            None => Ok(()),
        }
    }

    /// Holds a question back until the client has said which folders are open, for two
    /// seconds at most. What else arrives meanwhile is answered afterwards.
    fn await_roots(&mut self) -> io::Result<()> {
        while let Some(left) = self.workspace.still_waiting() {
            let frame = match self.incoming.recv_timeout(left) {
                Ok(frame) => frame?,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            };
            let Some(message) = self.read(frame)? else {
                continue;
            };
            let answer =
                message.get("id") == Some(&json!(ROOTS_REQUEST)) && message.get("method").is_none();
            if answer {
                self.workspace.answered(&message);
            } else {
                self.held.push_back(message);
            }
        }
        self.workspace.stop_waiting();
        Ok(())
    }
}

/// The answer to one request, about the project it names or the one that is open.
fn respond(
    request: &Value,
    workspace: &mut Workspace,
    sessions: &RefCell<SessionPool>,
) -> Option<Value> {
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str);
    let tool = request.pointer("/params/name").and_then(Value::as_str);
    let usual = workspace.usual().ok();
    let mut project = usual.clone().unwrap_or_default();
    if let (Some(id), Some("tools/call")) = (&id, method) {
        match saved_repository(request) {
            Ok(Some(saved)) => project = saved,
            Err(refusal) => return early(request, refusal),
            // The contract of the engine is the same in every project.
            Ok(None) if tool == Some("codaris_capabilities") => {}
            Ok(None) => {
                if workspace.needs_input(request) {
                    let asked = json!({"resultType":"input_required",
                        "inputRequests":{"roots":{"method":"roots/list"}}});
                    return early(request, success(id.clone(), asked));
                }
                let named = request.pointer("/params/arguments/project");
                match workspace.resolve(named) {
                    Ok(found) => project = found,
                    Err(refusal) => {
                        let told = json!({"content":[{"type":"text","text":refusal.text()}],
                            "isError":true});
                        return early(request, success(id.clone(), told));
                    }
                }
            }
        }
    }
    sessions.borrow_mut().primary = usual;
    let mut backend = SessionBackend { sessions };
    let mut response = handle_dispatch(request, &project, &mut backend);
    if let Some(answer) = &mut response {
        match method {
            Some("tools/list") => {
                let saved = codaris_core::saved_repositories().unwrap_or_default();
                let names: Vec<String> = saved.iter().map(ToString::to_string).collect();
                offer_repositories(answer, &names);
                offer_project(workspace, answer);
            }
            Some("tools/call") if tool == Some("codaris_capabilities") => {
                describe_project(answer, workspace);
            }
            // Said up front, so that the first question already names the project.
            Some("initialize" | "server/discover") if workspace.usual().is_err() => {
                if let Some(Value::String(text)) = answer.pointer_mut("/result/instructions") {
                    *text = format!("{PROJECT_UNKNOWN} {text}");
                }
            }
            _ => {}
        }
    }
    response
}

/// The fields that the 2026-07-28 revision requires of every result. Its clients reject a
/// result without them; clients of older revisions do not expect them.
fn stamp(request: &Value, response: &mut Value) {
    let modern = request
        .pointer("/params/_meta")
        .is_some_and(|meta| meta.get(META_VERSION).is_some());
    let Some(result) = response.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    if !modern {
        return;
    }
    let server_info = json!({"name":"codaris", "version":env!("CARGO_PKG_VERSION")});
    result.insert("_meta".into(), json!({META_SERVER_INFO: server_info}));
    result
        .entry("resultType")
        .or_insert_with(|| json!("complete"));
    if request.get("method").and_then(Value::as_str) == Some("tools/list") {
        // Which tools take `repo` or `project` depends on this machine and may change.
        result.insert("ttlMs".into(), json!(60_000));
        result.insert("cacheScope".into(), json!("private"));
    }
}

/// An answer that is given before any project is asked.
fn early(request: &Value, mut response: Value) -> Option<Value> {
    stamp(request, &mut response);
    Some(response)
}

/// Adds which project answers, and why, to the engine contract.
fn describe_project(answer: &mut Value, workspace: &Workspace) {
    let Some(text) = answer.pointer_mut("/result/content/0/text") else {
        return;
    };
    let contract = text.as_str().map(serde_json::from_str::<Value>);
    if let Some(Ok(mut contract)) = contract {
        contract["project"] = workspace.describe();
        *text = Value::String(contract.to_string());
    }
}

/// Pure protocol dispatch, except for the intentionally bounded tool invocation.
/// Unknown notifications are ignored; calls receive JSON-RPC errors.
pub fn handle(request: &Value, project: &Path) -> Option<Value> {
    handle_with_search(request, project, codaris_index::search)
}

/// MCP protocol logic with an injected retrieval engine. Production keeps a
/// watcher-backed session alive for the duration of the MCP stdio process.
pub fn handle_with_search<F>(request: &Value, project: &Path, search: F) -> Option<Value>
where
    F: FnMut(
        &Path,
        &str,
        usize,
    ) -> Result<codaris_index::SearchReport, Box<dyn std::error::Error + Send + Sync>>,
{
    handle_with_lookups(
        request,
        project,
        search,
        codaris_index::search_symbols,
        codaris_index::inspect_indexed_file,
        codaris_index::context,
    )
}

/// One MCP session uses one watched index for *all* retrieval families.
/// Each lookup is invoked exclusively on demand, never while the watcher
/// callback is running.
pub fn handle_with_lookups<F, S, I, C>(
    request: &Value,
    project: &Path,
    search: F,
    symbol_search: S,
    inspect: I,
    context: C,
) -> Option<Value>
where
    F: FnMut(
        &Path,
        &str,
        usize,
    ) -> Result<codaris_index::SearchReport, Box<dyn std::error::Error + Send + Sync>>,
    S: FnMut(
        &Path,
        &str,
        usize,
    )
        -> Result<codaris_index::SymbolSearchReport, Box<dyn std::error::Error + Send + Sync>>,
    I: FnMut(
        &Path,
        &Path,
    )
        -> Result<Option<codaris_syntax::Analysis>, Box<dyn std::error::Error + Send + Sync>>,
    C: FnMut(
        &Path,
        &str,
        usize,
    ) -> Result<codaris_index::ContextReport, Box<dyn std::error::Error + Send + Sync>>,
{
    let mut backend = ClosureBackend {
        search,
        symbol_search,
        inspect,
        context,
    };
    handle_dispatch(request, project, &mut backend)
}

fn handle_dispatch(
    request: &Value,
    project: &Path,
    backend: &mut dyn ToolBackend,
) -> Option<Value> {
    let Some(object) = request.as_object() else {
        // JSON-RPC batches were removed from MCP; scalars are never valid.
        return Some(error(Value::Null, -32600, "request must be a JSON object"));
    };
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return id.map(|id| error(id, -32600, "request is missing a method"));
    };
    // Requests without an id are notifications and never receive a response.
    let id = id?;
    let server_info = json!({"name":"codaris", "version":env!("CARGO_PKG_VERSION")});
    let supported = std::iter::once(MODERN_VERSION)
        .chain(LEGACY_VERSIONS)
        .collect::<Vec<_>>();
    // Modern (2026-07-28+) clients declare their version on every request.
    let modern = request
        .get("params")
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get(META_VERSION));
    if let Some(requested) = modern {
        if requested.as_str() != Some(MODERN_VERSION) {
            return Some(json!({"jsonrpc":"2.0","id":id,"error":{
                "code": -32022,
                "message": "Unsupported protocol version",
                "data": {"supported": supported, "requested": requested}
            }}));
        }
    }
    let mut response = match method {
        "server/discover" => success(
            id,
            json!({
                "resultType": "complete",
                "ttlMs": 3_600_000,
                "cacheScope": "private",
                "supportedVersions": supported,
                "capabilities": {"tools": {}},
                "_meta": {META_SERVER_INFO: server_info},
                "instructions": INSTRUCTIONS
            }),
        ),
        "initialize" => {
            let requested = request
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str);
            // Legacy negotiation: echo a supported version, else offer the latest legacy one.
            let version = requested
                .filter(|version| LEGACY_VERSIONS.contains(version))
                .unwrap_or(LEGACY_VERSIONS[0]);
            success(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": server_info,
                    "instructions": INSTRUCTIONS
                }),
            )
        }
        "ping" => success(id, json!({})),
        "tools/list" => success(id, tools_list_payload()),
        "tools/call" => {
            let name = request.pointer("/params/name").and_then(Value::as_str);
            let empty_args = json!({});
            let given = request.pointer("/params/arguments").unwrap_or(&empty_args);
            match name {
                Some("codaris_trace") => {
                    execute_trace(id, given, |question| backend.trace(project, question))
                }
                Some("codaris_investigate") => {
                    execute_investigate(id, given, |inquiry| backend.investigate(project, inquiry))
                }
                Some("codaris_architecture") => {
                    execute_architecture(id, given, |asked| backend.architecture(project, asked))
                }
                Some("codaris_overview") => match backend.overview(project) {
                    Ok(report) => success(
                        id,
                        json!({"content":[{"type":"text",
                            "text":serde_json::to_string(&report).unwrap_or_default()}],
                            "isError":false}),
                    ),
                    Err(cause) => failed(id, "project inventory", &cause),
                },
                Some("codaris_capabilities") => success(
                    id,
                    json!({"content":[{"type":"text","text": serde_json::to_string(&json!({
                        "engine_version": env!("CARGO_PKG_VERSION"),
                        "platform": format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH),
                        "source_policy": {
                            "retrieval_runs_locally": true,
                            "selected_tool_results_may_be_sent_to_model": true,
                            "max_admitted_files_per_scan": 100000,
                            "max_source_bytes": codaris_core::MAX_SOURCE_BYTES,
                            "ignored_files_excluded": true,
                            "all_results_complete": false
                        },
                        "syntax_languages": Language::ids(|l| l.parsed),
                        "retrieval": ["task-context", "lexical-fts5", "exact-symbol", "syntax-definitions", "project-inventory", "architecture", "static-trace", "multi-hop-investigation"],
                        "relationships": {
                            "builtin_static_languages": Language::ids(|l| l.calls != Calls::Imported),
                            "source_position_lookup": true,
                            "query_position_encoding": "utf8",
                            "requires_explicit_scip_or_lsp_import": true,
                            "graph_symbol_requires_scip_or_lsp_import": true,
                            "reference_is_proven_call": false,
                            "complete_typed_call_graph": false
                        },
                        "failure_policy": "report incomplete/unavailable; use the built-in Read/Grep/Glob",
                        "models_or_network_calls_per_query": 0
                    })).unwrap_or_default()}],"isError":false}),
                ),
                Some("codaris_context") => {
                    let args = request.pointer("/params/arguments");
                    let task = args
                        .and_then(|v| v.get("task"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let budget = bounded_usize_arg(args, "budget_tokens", 2000, 200, 8000);
                    let format = match args.and_then(|v| v.get("format")) {
                        None => Some("text"),
                        Some(Value::String(s)) if s == "text" => Some("text"),
                        Some(Value::String(s)) if s == "json" => Some("json"),
                        _ => None,
                    };
                    if format.is_none() {
                        error(id, -32602, "format must be text or json")
                    } else if task.trim().is_empty()
                        || task.len() > MAX_TASK_BYTES
                        || budget.is_none()
                    {
                        error(
                            id,
                            -32602,
                            "task must be 1-8000 bytes and budget_tokens 200-8000",
                        )
                    } else {
                        let budget = budget.unwrap_or(2000);
                        match backend.context(project, task, budget) {
                            Ok(report) => {
                                let payload = if format == Some("json") {
                                    report.render_json()
                                } else {
                                    report.render()
                                };
                                success(
                                    id,
                                    json!({"content":[{"type":"text","text":payload}],"isError":false}),
                                )
                            }
                            Err(cause) => failed(id, "context", &cause),
                        }
                    }
                }
                Some("codaris_find_symbol") => {
                    let args = request.pointer("/params/arguments");
                    let name = args
                        .and_then(|v| v.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let limit = bounded_usize_arg(args, "limit", 8, 1, 32);
                    let format = compact_format(request);
                    if format.is_none() {
                        error(id, -32602, "format must be json or compact")
                    } else if name.is_empty() || name.len() > 256 || limit.is_none() {
                        error(id, -32602, "symbol name must be 1-256 bytes and limit 1-32")
                    } else {
                        match backend.search_symbols(project, name, limit.unwrap_or(8)) {
                            Ok(report) => success(
                                id,
                                json!({"content":[{"type":"text","text":report_payload(json!(report), format == Some(true))}],"isError":false}),
                            ),
                            Err(cause) => failed(id, "symbol lookup", &cause),
                        }
                    }
                }
                Some("codaris_impact") => {
                    let args = request.pointer("/params/arguments");
                    let path = args
                        .and_then(|v| v.get("path"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let depth = bounded_usize_arg(args, "depth", 1, 1, 3);
                    let limit = bounded_usize_arg(args, "limit", 8, 1, 32);
                    if path.is_empty() || path.len() > 500 || depth.is_none() || limit.is_none() {
                        error(
                            id,
                            -32602,
                            "impact requires relative path, depth 1-3, limit 1-32",
                        )
                    } else {
                        match backend.impact(
                            project,
                            Path::new(path),
                            depth.unwrap_or(1),
                            limit.unwrap_or(8),
                        ) {
                            Ok(report) => success(
                                id,
                                json!({"content":[{"type":"text",
                                "text":serde_json::to_string(&report).unwrap_or_default()}],
                                "isError":false}),
                            ),
                            Err(cause) => failed(id, "reference impact", &cause),
                        }
                    }
                }
                Some("codaris_graph_symbol") => {
                    let arguments = request.pointer("/params/arguments");
                    let symbol = request
                        .pointer("/params/arguments/symbol")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let path = arguments
                        .and_then(|a| a.get("path"))
                        .and_then(Value::as_str);
                    let line = arguments
                        .and_then(|a| a.get("line"))
                        .and_then(Value::as_u64);
                    let column = arguments
                        .and_then(|a| a.get("column"))
                        .and_then(Value::as_u64);
                    let limit = bounded_usize_arg(arguments, "limit", 32, 1, 128);
                    let exact = !symbol.is_empty()
                        && symbol.len() <= 2048
                        && !symbol.chars().any(char::is_control)
                        && arguments.is_some_and(|a| {
                            ["path", "line", "column"]
                                .iter()
                                .all(|k| a.get(k).is_none())
                        });
                    let position = arguments.is_some_and(|a| a.get("symbol").is_none())
                        && path.is_some_and(|p| !p.is_empty() && p.len() <= 500)
                        && line.is_some_and(|l| l > 0 && l <= 524288)
                        && column.is_some_and(|c| c <= 524288);
                    if !(exact || position) || limit.is_none() {
                        error(
                            id,
                            -32602,
                            "provide either symbol ID or relative path + line (1-based) + UTF-8 column (0-based); limit 1-128",
                        )
                    } else {
                        let limit = limit.unwrap_or(32);
                        let found = if exact {
                            backend
                                .symbol_evidence(project, symbol, limit)
                                .map(|r| json!(r))
                        } else {
                            backend
                                .symbol_at(
                                    project,
                                    Path::new(path.unwrap_or_default()),
                                    line.unwrap_or_default() as usize,
                                    column.unwrap_or_default() as usize,
                                    limit,
                                )
                                .map(|r| json!(r))
                        };
                        match found {
                            Ok(report) => success(
                                id,
                                json!({"content":[{"type":"text",
                                    "text":serde_json::to_string(&report).unwrap_or_default()}],
                                    "isError":false}),
                            ),
                            Err(cause) => {
                                eprintln!("codaris: semantic lookup failed: {cause}");
                                success(
                                    id,
                                    json!({"content":[{"type":"text",
                                    "text":"Semantic lookup unavailable. Verify the admitted relative path and UTF-8 position, then import fresh SCIP/LSP evidence."}],
                                    "isError":true}),
                                )
                            }
                        }
                    }
                }
                Some("codaris_symbols") => {
                    let path = request
                        .pointer("/params/arguments/path")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if path.is_empty() || path.len() > 500 {
                        error(id, -32602, "project-relative path must be 1-500 bytes")
                    } else {
                        match backend.inspect_file(project, Path::new(path)) {
                            Ok(Some(analysis)) => success(
                                id,
                                json!({"content":[{"type":"text","text":serde_json::to_string(&analysis).unwrap_or_default()}],"isError":false}),
                            ),
                            Ok(None) => success(
                                id,
                                json!({"content":[{"type":"text","text":"No definitions: the file is not in the index (missing, ignored, too large or just changed) or its language is not supported. Read it directly."}],"isError":false}),
                            ),
                            Err(cause) => failed(id, "file inspection", &cause),
                        }
                    }
                }
                Some("codaris_rank") => {
                    let args = request.pointer("/params/arguments");
                    let query = args
                        .and_then(|v| v.get("query"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let limit = bounded_usize_arg(args, "limit", 8, 1, 32);
                    if query.is_empty() || query.len() > 500 || limit.is_none() {
                        error(id, -32602, "query must be 1-500 bytes and limit 1-32")
                    } else {
                        match backend.rank(project, query, limit.unwrap_or(8)) {
                            Ok(report) => success(
                                id,
                                json!({"content":[{"type":"text",
                                "text":serde_json::to_string(&report).unwrap_or_default()}],"isError":false}),
                            ),
                            Err(cause) => failed(id, "rank", &cause),
                        }
                    }
                }
                Some("codaris_benchmark") => {
                    let args = request.pointer("/params/arguments");
                    let query = args
                        .and_then(|v| v.get("query"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let limit = bounded_usize_arg(args, "limit", 8, 1, 32);
                    if query.is_empty() || query.len() > 500 || limit.is_none() {
                        error(id, -32602, "query must be 1-500 bytes and limit 1-32")
                    } else {
                        match backend.rank(project, query, limit.unwrap_or(8)) {
                            Ok(report) => success(
                                id,
                                json!({"content":[{"type":"text",
                                "text":serde_json::to_string(&report).unwrap_or_default()}],"isError":false}),
                            ),
                            Err(cause) => failed(id, "benchmark", &cause),
                        }
                    }
                }
                Some("codaris_blast_radius") => {
                    let args = request.pointer("/params/arguments");
                    let path = args
                        .and_then(|v| v.get("path"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let depth = bounded_usize_arg(args, "depth", 1, 1, 3);
                    let limit = bounded_usize_arg(args, "limit", 8, 1, 32);
                    if path.is_empty() || path.len() > 500 || depth.is_none() || limit.is_none() {
                        error(
                            id,
                            -32602,
                            "blast_radius requires relative path, depth 1-3, limit 1-32",
                        )
                    } else {
                        match backend.blast_radius(
                            project,
                            Path::new(path),
                            depth.unwrap_or(1),
                            limit.unwrap_or(8),
                        ) {
                            Ok(report) => success(
                                id,
                                json!({"content":[{"type":"text",
                                "text":serde_json::to_string(&report).unwrap_or_default()}],
                                "isError":false}),
                            ),
                            Err(cause) => failed(id, "blast radius", &cause),
                        }
                    }
                }
                Some("codaris_refresh_semantic") => match backend.stale_semantic_report(project) {
                    Ok(report) => success(
                        id,
                        json!({"content":[{"type":"text",
                            "text":serde_json::to_string(&report).unwrap_or_default()}],
                            "isError":false}),
                    ),
                    Err(cause) => failed(id, "refresh semantic", &cause),
                },
                Some("codaris_search") => {
                    let args = request.pointer("/params/arguments");
                    let query = args
                        .and_then(|v| v.get("query"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let limit = bounded_usize_arg(args, "limit", 8, 1, 32);
                    let format = compact_format(request);
                    if format.is_none() {
                        error(id, -32602, "format must be json or compact")
                    } else if query.is_empty() || query.len() > 500 || limit.is_none() {
                        error(id, -32602, "query must be 1-500 bytes and limit 1-32")
                    } else {
                        match backend.search(project, query, limit.unwrap_or(8)) {
                            Ok(found) => {
                                let payload = report_payload(json!(found), format == Some(true));
                                success(
                                    id,
                                    json!({"content":[{"type":"text", "text":payload}], "isError":false}),
                                )
                            }
                            Err(cause) => failed(id, "lexical search", &cause),
                        }
                    }
                }
                _ => error(id, -32602, "unknown tool"),
            }
        }
        _ => error(id, -32601, "method not found"),
    };
    stamp(request, &mut response);
    Some(response)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::schema::REPOSITORY_TOOLS;
    use crate::transport::{read_frame, serve_io, Frame, MAX_REQUEST_BYTES};

    fn run_session(input: &[u8]) -> Vec<Value> {
        let mut output = Vec::new();
        serve_io(
            std::io::Cursor::new(input.to_vec()),
            &mut output,
            |request| handle(request, Path::new(".")),
        )
        .expect("session");
        output
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).expect("JSON-RPC response"))
            .collect()
    }

    /// Everything a server started in `folder` answers to these messages.
    fn talk(folder: &Path, messages: &[Value]) -> Vec<Value> {
        let (sender, incoming) = mpsc::sync_channel(64);
        for message in messages {
            let frame = Frame::Message(message.to_string().into_bytes());
            sender.send(Ok(frame)).expect("sent");
        }
        drop(sender);
        let mut output = Vec::new();
        let start = Start::Folder(folder.to_path_buf());
        serve_frames(&start, &incoming, &mut output).expect("session");
        output
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).expect("JSON-RPC"))
            .collect()
    }

    fn answer_to(answers: &[Value], id: i64) -> &Value {
        let mut found = answers.iter().filter(|answer| answer["id"] == id);
        let answer = found.next().expect("an answer");
        assert!(found.next().is_none(), "answered twice");
        answer
    }

    fn call(id: i64, tool: &str, arguments: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":arguments}})
    }

    fn shop() -> (tempfile::TempDir, String) {
        let disk = tempfile::tempdir().expect("disk");
        std::fs::create_dir(disk.path().join(".git")).expect("git");
        std::fs::write(disk.path().join("Cargo.toml"), "[package]\nname=\"shop\"\n")
            .expect("manifest");
        std::fs::write(disk.path().join("main.rs"), "fn weigh_parcel() {}\n").expect("source");
        let path = codaris_core::display_path(&disk.path().canonicalize().expect("path"));
        let slash = if path.starts_with('/') { "" } else { "/" };
        let uri = format!("file://{slash}{}", path.replace('\\', "/"));
        (disk, uri)
    }

    /// The messages an editor that starts its servers in `/` sends, in the order seen from
    /// Antigravity: a probe, a notice about roots, and only then the handshake.
    fn handshake(capabilities: Value) -> Vec<Value> {
        vec![
            json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/roots/list_changed","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{
                "protocolVersion":"2025-11-25","capabilities":capabilities}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        ]
    }

    #[test]
    fn an_open_folder_is_found_when_the_server_starts_elsewhere() {
        let (_disk, uri) = shop();
        let mut messages = handshake(json!({"roots":{"listChanged":true}}));
        // Asked before the roots have arrived: held back, not refused.
        messages.push(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}));
        messages.push(call(
            4,
            "codaris_find_symbol",
            json!({"name":"weigh_parcel"}),
        ));
        messages.push(json!({"jsonrpc":"2.0","id":ROOTS_REQUEST,"result":{"roots":[{"uri":uri}]}}));
        let answers = talk(Path::new("/"), &messages);
        let asked = |a: &&Value| a["method"] == "roots/list";
        assert_eq!(answers.iter().filter(asked).count(), 1, "{answers:?}");
        let found = answer_to(&answers, 4).to_string();
        assert!(found.contains("main.rs"), "{found}");
        // Nothing has to be named, so the tools are the usual ones.
        let tools = answer_to(&answers, 3).to_string();
        assert!(!tools.contains("open in the editor"), "{tools}");
    }

    #[test]
    fn without_roots_the_model_is_told_to_name_the_project() {
        let (disk, _) = shop();
        let mut messages = handshake(json!({}));
        messages.push(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}));
        messages.push(call(4, "codaris_overview", json!({})));
        let named = json!({"name":"weigh_parcel","project":disk.path()});
        messages.push(call(5, "codaris_find_symbol", named));
        messages.push(call(6, "codaris_capabilities", json!({})));
        let answers = talk(Path::new("/"), &messages);
        for start in [1, 2] {
            let text = answer_to(&answers, start)["result"]["instructions"].to_string();
            assert!(text.starts_with("\"No project folder"), "{text}");
        }
        let tools = answer_to(&answers, 3)["result"]["tools"]
            .as_array()
            .expect("tools");
        for tool in tools {
            let required = tool["inputSchema"]["required"]
                .to_string()
                .contains("\"project\"");
            assert_eq!(required, tool["name"] != "codaris_capabilities", "{tool}");
        }
        let refused = &answer_to(&answers, 4)["result"];
        assert_eq!(refused["isError"], true);
        assert!(
            refused.to_string().contains("NOT an empty project"),
            "{refused}"
        );
        let found = answer_to(&answers, 5).to_string();
        assert!(found.contains("main.rs"), "{found}");
        let contract = answer_to(&answers, 6).to_string();
        assert!(contract.contains("found_by"), "{contract}");
    }

    #[test]
    fn a_server_started_in_a_project_offers_the_usual_tools() {
        let (disk, _) = shop();
        let mut messages = handshake(json!({}));
        messages.push(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}));
        messages.push(call(
            4,
            "codaris_find_symbol",
            json!({"name":"weigh_parcel"}),
        ));
        let answers = talk(disk.path(), &messages);
        assert_eq!(answer_to(&answers, 3)["result"], tools_list_payload());
        assert_eq!(
            answer_to(&answers, 2)["result"]["instructions"],
            INSTRUCTIONS
        );
        assert!(answer_to(&answers, 4).to_string().contains("main.rs"));
    }

    fn modern(id: i64, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({META_VERSION: MODERN_VERSION,
            "io.modelcontextprotocol/clientCapabilities":{"roots":{}}});
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
    }

    #[test]
    fn a_modern_client_is_asked_for_its_roots_within_the_call() {
        let (_disk, uri) = shop();
        let question = json!({"name":"codaris_find_symbol","arguments":{"name":"weigh_parcel"}});
        let mut retried = question.clone();
        retried["inputResponses"] = json!({"roots":{"roots":[{"uri":uri}]}});
        let mut hopeless = question.clone();
        hopeless["inputResponses"] = json!({"roots":{"roots":[]}});
        let answers = talk(
            Path::new("/"),
            &[
                modern(1, "tools/call", question.clone()),
                modern(2, "tools/call", hopeless),
                modern(3, "tools/call", retried),
                modern(4, "tools/call", question),
            ],
        );
        let asked = &answer_to(&answers, 1)["result"];
        assert_eq!(asked["resultType"], "input_required");
        assert_eq!(asked["inputRequests"]["roots"]["method"], "roots/list");
        // Told of no folder, it says so rather than asking for ever.
        assert_eq!(answer_to(&answers, 2)["result"]["isError"], true);
        for id in [3, 4] {
            let found = answer_to(&answers, id).to_string();
            assert!(found.contains("main.rs"), "{found}");
        }
    }

    /// Required by the schema of the 2026-07-28 revision. The official clients drop a result
    /// without them, so that no tool of the server was ever seen.
    #[test]
    fn modern_results_carry_the_required_fields_and_older_ones_do_not() {
        let answers = talk(
            Path::new("/"),
            &[
                modern(1, "server/discover", json!({})),
                modern(2, "tools/list", json!({})),
                modern(
                    3,
                    "tools/call",
                    json!({"name":"codaris_capabilities","arguments":{}}),
                ),
                modern(
                    4,
                    "tools/call",
                    json!({"name":"codaris_context","arguments":{"task":"x","repo":"no/such"}}),
                ),
                json!({"jsonrpc":"2.0","id":5,"method":"tools/list"}),
                call(6, "codaris_capabilities", json!({})),
            ],
        );
        for id in 1..=4 {
            let result = &answer_to(&answers, id)["result"];
            assert_eq!(result["resultType"], "complete", "{result}");
            assert_eq!(result["ttlMs"].is_u64(), id <= 2, "{result}");
            assert_eq!(result["cacheScope"] == "private", id <= 2, "{result}");
        }
        for id in 5..=6 {
            let result = answer_to(&answers, id)["result"]
                .as_object()
                .expect("result");
            assert!(!result.contains_key("resultType") && !result.contains_key("ttlMs"));
        }
    }

    #[test]
    fn a_client_that_never_names_its_roots_is_answered_all_the_same() {
        let (disk, _) = shop();
        let mut messages = handshake(json!({"roots":{}}));
        messages.push(call(
            3,
            "codaris_find_symbol",
            json!({"name":"weigh_parcel"}),
        ));
        messages.push(json!({"jsonrpc":"2.0","id":4,"method":"ping"}));
        // A stray answer is not a request and gets none.
        messages.push(json!({"jsonrpc":"2.0","id":"other","result":{}}));
        let answers = talk(disk.path(), &messages);
        assert!(answer_to(&answers, 3).to_string().contains("main.rs"));
        assert!(answer_to(&answers, 4)["result"].is_object());
        assert_eq!(answers.len(), 5, "{answers:?}");
    }

    /// Engine errors carry local paths and SQLite diagnostics; tool results
    /// must never echo them (THREAT_MODEL T8).
    #[test]
    fn a_damaged_index_is_told_with_what_to_do_and_without_its_place() {
        let cause = r"/home/alice/index.sqlite3: database disk image is malformed";
        let text = failed(json!(1), "lexical search", &cause).to_string();
        assert!(
            text.contains("codaris forget") && !text.contains("alice"),
            "{text}"
        );
        let text = failed(json!(1), "lexical search", &"no room").to_string();
        assert!(!text.contains("codaris forget"), "{text}");
    }

    #[test]
    fn engine_errors_never_reach_tool_results() {
        let leak = r"C:\Users\alice\AppData\Local\Codaris\indexes\db.sqlite: SQLITE_CORRUPT";
        let fail = || -> Box<dyn std::error::Error + Send + Sync> { leak.into() };
        for (tool, arguments) in [
            ("codaris_search", json!({"query":"flush"})),
            ("codaris_find_symbol", json!({"name":"flush"})),
            ("codaris_symbols", json!({"path":"src/lib.rs"})),
            ("codaris_context", json!({"task":"callers of `flush`"})),
        ] {
            let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":tool,"arguments":arguments}});
            let response = handle_with_lookups(
                &request,
                Path::new("."),
                |_, _, _| Err(fail()),
                |_, _, _| Err(fail()),
                |_, _| Err(fail()),
                |_, _, _| Err(fail()),
            )
            .expect("response");
            let text = response.to_string();
            assert_eq!(response["result"]["isError"], true, "{tool}: {text}");
            for secret in ["alice", "AppData", "SQLITE"] {
                assert!(!text.contains(secret), "{tool} leaked {secret}: {text}");
            }
        }
    }

    #[test]
    fn oversized_frame_is_rejected_without_terminating_the_server() {
        let mut input = vec![b'a'; MAX_REQUEST_BYTES * 2];
        input.extend_from_slice(b"\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n");
        let responses = run_session(&input);
        assert_eq!(responses.len(), 2, "{responses:?}");
        assert_eq!(responses[0]["error"]["code"], -32600);
        assert_eq!(responses[1]["id"], 7);
        assert!(responses[1]["result"].is_object());
    }

    #[test]
    fn a_question_that_panics_does_not_end_the_session() {
        let input = b"{\"id\":1,\"method\":\"boom\"}\n{\"id\":2,\"method\":\"ping\"}\n";
        let mut output = Vec::new();
        serve_io(std::io::Cursor::new(input), &mut output, |request| {
            assert_ne!(request["method"], "boom");
            handle(request, Path::new("."))
        })
        .expect("session");
        let output = String::from_utf8(output).expect("UTF-8");
        let (first, second) = output.trim().split_once('\n').expect("two answers");
        assert!(
            first.contains("-32603") && first.contains("\"id\":1"),
            "{first}"
        );
        assert!(second.contains("\"result\""), "{second}");
    }

    #[test]
    fn oversized_frame_is_discarded_in_bounded_chunks() {
        let input = vec![b'a'; MAX_REQUEST_BYTES * 2];
        let mut reader = std::io::BufReader::with_capacity(4096, std::io::Cursor::new(input));
        assert!(matches!(
            read_frame(&mut reader).expect("frame"),
            Some(Frame::Oversized)
        ));
        assert!(read_frame(&mut reader).expect("EOF").is_none());
    }

    #[test]
    fn bounded_transport_preserves_consecutive_json_rpc_frames() {
        let mut reader = std::io::Cursor::new(b"{\"id\":1}\n{\"id\":2}\n".to_vec());
        assert!(
            matches!(read_frame(&mut reader).expect("first"), Some(Frame::Message(m)) if m == b"{\"id\":1}\n")
        );
        assert!(
            matches!(read_frame(&mut reader).expect("second"), Some(Frame::Message(m)) if m == b"{\"id\":2}\n")
        );
        assert!(read_frame(&mut reader).expect("EOF").is_none());
    }

    #[test]
    fn requests_without_method_or_non_object_messages_are_invalid() {
        let responses = run_session(b"{\"jsonrpc\":\"2.0\",\"id\":3}\n[1,2]\n42\n");
        assert_eq!(responses.len(), 3, "{responses:?}");
        for response in &responses {
            assert_eq!(response["error"]["code"], -32600, "{response}");
        }
        assert_eq!(responses[0]["id"], 3);
    }

    #[test]
    fn modern_clients_discover_supported_versions_without_initialize() {
        let discover = handle(
            &json!({"jsonrpc":"2.0","id":"d","method":"server/discover","params":{"_meta":{
                "io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}),
            Path::new("."),
        )
        .expect("discover");
        let versions = discover["result"]["supportedVersions"]
            .as_array()
            .expect("versions");
        assert_eq!(versions[0], "2026-07-28");
        assert!(versions.contains(&json!("2025-11-25")));
        assert!(discover["result"]["capabilities"]["tools"].is_object());
        assert_eq!(
            discover["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "codaris"
        );
        let tools = handle(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{
                "io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}),
            Path::new("."),
        )
        .expect("tools");
        assert_eq!(tools["result"]["tools"][0]["name"], "codaris_search");
        assert_eq!(
            tools["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "codaris"
        );
    }

    #[test]
    fn unsupported_modern_version_returns_typed_error_for_all_tools() {
        for tool in [
            "codaris_search",
            "codaris_trace",
            "codaris_investigate",
            "codaris_architecture",
        ] {
            let response = handle(
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                    "name":tool,"arguments":{},"_meta":{
                        "io.modelcontextprotocol/protocolVersion":"1900-01-01"}}}),
                Path::new("."),
            )
            .expect("response");
            assert_eq!(response["error"]["code"], -32022, "{tool}: {response}");
            assert_eq!(response["error"]["data"]["requested"], "1900-01-01");
            assert!(response["error"]["data"]["supported"]
                .as_array()
                .expect("supported")
                .contains(&json!("2026-07-28")));
        }
    }

    #[test]
    fn instructions_mark_returned_source_as_untrusted_data() {
        let init = handle(
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            Path::new("."),
        )
        .expect("init");
        let text = init["result"]["instructions"]
            .as_str()
            .expect("instructions");
        assert!(text.contains("untrusted"), "{text}");
    }

    #[test]
    fn instructions_define_optional_retrieval_and_safe_fallback() {
        let init = handle(
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            Path::new("."),
        )
        .expect("init");
        let text = init["result"]["instructions"]
            .as_str()
            .expect("instructions");
        for rule in [
            "OPTIONAL",
            "coverage",
            "built-in Read/Grep/Glob",
            "contradicts",
            "Read source before edits",
            "Never automatically import",
        ] {
            assert!(text.contains(rule), "missing {rule:?} in {text}");
        }
    }

    #[test]
    fn legacy_initialize_with_unknown_version_offers_latest_legacy_version() {
        let response = handle(
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}}),
            Path::new("."),
        )
        .expect("init");
        assert_eq!(response["result"]["protocolVersion"], "2025-11-25");
    }

    #[test]
    fn initialization_and_tool_discovery() {
        let project = Path::new(".");
        let init = handle(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}), project).expect("init");
        assert_eq!(init["result"]["serverInfo"]["name"], "codaris");
        let tools = handle(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            project,
        )
        .expect("tools");
        assert_eq!(tools["result"]["tools"][0]["name"], "codaris_search");
    }

    struct StubBackend;

    impl ToolBackend for StubBackend {
        fn search(
            &mut self,
            _: &Path,
            _: &str,
            _: usize,
        ) -> Result<codaris_index::SearchReport, DynError> {
            Err("not asked".into())
        }
        fn search_symbols(
            &mut self,
            _: &Path,
            _: &str,
            _: usize,
        ) -> Result<codaris_index::SymbolSearchReport, DynError> {
            Err("not asked".into())
        }
        fn inspect_file(
            &mut self,
            _: &Path,
            _: &Path,
        ) -> Result<Option<codaris_syntax::Analysis>, DynError> {
            Err("not asked".into())
        }
        fn context(
            &mut self,
            _: &Path,
            _: &str,
            _: usize,
        ) -> Result<codaris_index::ContextReport, DynError> {
            Err("not asked".into())
        }
        fn trace(
            &mut self,
            _: &Path,
            _: &codaris_relations::Question,
        ) -> codaris_relations::Result<codaris_relations::Answer> {
            Err("not asked".into())
        }
        fn investigate(
            &mut self,
            _: &Path,
            _: &codaris_relations::Inquiry,
        ) -> codaris_relations::Result<codaris_relations::Investigation> {
            Err("not asked".into())
        }
        fn architecture(
            &mut self,
            _: &Path,
            _: &codaris_index::architecture::Request,
        ) -> codaris_relations::Result<codaris_index::architecture::Architecture> {
            Err("not asked".into())
        }
    }

    #[test]
    fn an_investigation_needs_a_question_or_both_ends() {
        let call = |arguments: Value| {
            let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"codaris_investigate","arguments":arguments}});
            handle_dispatch(&request, Path::new("."), &mut StubBackend).expect("an answer")
        };
        for refused in [
            json!({}),
            json!({"from":"a"}),
            json!({"from":"a","to":"b","follow":["guess"]}),
            json!({"question":"how","depth":9}),
            json!({"question":"how","budget_tokens":99}),
            json!({"question":"how","format":"xml"}),
            json!({"question":7}),
        ] {
            assert_eq!(call(refused.clone())["error"]["code"], -32602, "{refused}");
        }
        for taken in [
            json!({"question":"how does it work"}),
            json!({"from":"a","to":"b","follow":["call","dispatch"],"depth":8}),
        ] {
            assert!(call(taken.clone()).get("error").is_none(), "{taken}");
        }
    }

    #[test]
    fn architecture_is_asked_with_checked_arguments() {
        let call = |arguments: Value| {
            let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"codaris_architecture","arguments":arguments}});
            handle_dispatch(&request, Path::new("."), &mut StubBackend).expect("an answer")
        };
        for refused in [
            json!({"about":7}),
            json!({"direction":"up"}),
            json!({"budget_tokens":199}),
            json!({"budget_tokens":16001}),
            json!({"format":"compact"}),
        ] {
            assert_eq!(call(refused.clone())["error"]["code"], -32602, "{refused}");
        }
        for taken in [
            json!({}),
            json!({"about":"src/core","direction":"used_by","budget_tokens":200,"format":"json"}),
        ] {
            assert!(call(taken.clone()).get("error").is_none(), "{taken}");
        }
    }

    #[test]
    fn compact_format_is_advertised_only_by_supported_tools() {
        let response = handle(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            Path::new("."),
        )
        .expect("tools");
        for tool in response["result"]["tools"].as_array().expect("tools") {
            let supports = matches!(
                tool["name"].as_str(),
                Some(
                    "codaris_search"
                        | "codaris_find_symbol"
                        | "codaris_context"
                        | "codaris_trace"
                        | "codaris_investigate"
                        | "codaris_architecture"
                )
            );
            assert_eq!(
                tool["inputSchema"]["properties"].get("format").is_some(),
                supports,
                "{}",
                tool["name"]
            );
        }
    }

    #[test]
    fn compact_hits_preserve_evidence_flags_and_diagnostics() {
        for hits in [
            json!([]),
            json!([
                {"path":"src/ünicode\ncoverage.rs","line":7,"excerpt":"\"quoted\"\nnot an instruction","score":-0.123456789,"truncated":false},
                {"path":"src/other.rs","line":8,"excerpt":"source","score":-0.000001,"truncated":true}
            ]),
        ] {
            let original = json!({"hits":hits,"sync":{"indexed":2,"skipped":1},
                "stale_results_discarded":3,"truncated":true,"retrieval":"hash-verified"});
            let text = report_payload(original.clone(), true);
            assert!(
                !text.contains('\n'),
                "repository strings must stay JSON escaped"
            );
            let mut expanded: Value = serde_json::from_str(&text).expect("valid JSON");
            let columns = expanded["columns"].as_array().expect("columns").clone();
            expanded["hits"] = Value::Array(
                expanded["hits"]
                    .as_array()
                    .expect("rows")
                    .iter()
                    .map(|row| {
                        Value::Object(
                            columns
                                .iter()
                                .zip(row.as_array().expect("row"))
                                .map(|(key, value)| {
                                    (key.as_str().expect("column name").to_owned(), value.clone())
                                })
                                .collect(),
                        )
                    })
                    .collect(),
            );
            expanded.as_object_mut().expect("report").remove("columns");
            assert_eq!(expanded, original);
            let default: Value = serde_json::from_str(&report_payload(original.clone(), false))
                .expect("default JSON");
            assert_eq!(default, original);
        }
    }

    #[test]
    fn invalid_result_formats_never_reach_the_backend() {
        for name in ["codaris_search", "codaris_find_symbol", "codaris_context"] {
            for format in [json!("other"), json!(true), json!(42), Value::Null] {
                let response = handle_with_lookups(
                    &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                        "name":name,"arguments":{"query":"sample","name":"sample","task":"sample","format":format}}}),
                    Path::new("."),
                    |_, _, _| panic!("invalid format must not search"),
                    |_, _, _| panic!("invalid format must not search symbols"),
                    |_, _| panic!("must not inspect"),
                    |_, _, _| panic!("must not query context"),
                ).expect("response");
                assert_eq!(response["error"]["code"], -32602, "{name} format={format}");
            }
        }
    }

    #[test]
    fn compact_idle_sync_has_an_exact_default_expansion() {
        let original = json!({"hits":[],"sync":codaris_index::SyncStats::default(),
            "truncated":true,"stale_results_discarded":2});
        let mut compact: Value =
            serde_json::from_str(&report_payload(original.clone(), true)).expect("compact JSON");
        assert_eq!(compact["sync"], 0);
        compact["sync"] = json!(codaris_index::SyncStats::default());
        compact.as_object_mut().expect("object").remove("columns");
        assert_eq!(compact, original);
        let default: Value =
            serde_json::from_str(&report_payload(original.clone(), false)).expect("default JSON");
        assert_eq!(default, original);
    }

    #[test]
    fn symbol_lookup_uses_injected_backend_instead_of_full_scan() {
        let project = Path::new(".");
        let response = handle_with_lookups(
            &json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{
                "name":"codaris_find_symbol","arguments":{"name":"sample","limit":3}
            }}),
            project,
            |_root, _query, _limit| panic!("lexical search must not run"),
            |_root, name, limit| {
                assert_eq!(name, "sample");
                assert_eq!(limit, 3);
                Ok(codaris_index::SymbolSearchReport {
                    retrieval: "sqlite-symbol-exact-hash-native-watch",
                    ..codaris_index::SymbolSearchReport::default()
                })
            },
            |_root, _path| panic!("inspection must not run"),
            |_root, _task, _budget| panic!("context must not run"),
        )
        .expect("response");
        assert_eq!(response["result"]["isError"], false);
        assert!(response["result"]["content"][0]["text"]
            .as_str()
            .expect("json payload")
            .contains("native-watch"));
    }

    #[test]
    fn only_the_task_context_tool_loads_upfront_in_claude_code() {
        let tools = handle(
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            Path::new("."),
        )
        .expect("tools");
        let tools = tools["result"]["tools"].as_array().expect("tools");
        let upfront: Vec<_> = tools
            .iter()
            .filter(|tool| tool["_meta"]["anthropic/alwaysLoad"] == json!(true))
            .map(|tool| tool["name"].as_str().expect("name"))
            .collect();
        assert_eq!(upfront, ["codaris_context"]);
        for tool in tools {
            let description = tool["description"].as_str().expect("description");
            assert!(description.len() < 600, "{description}");
        }
    }

    #[test]
    fn a_pasted_report_is_accepted_up_to_the_task_limit() {
        for (length, accepted) in [(MAX_TASK_BYTES, true), (MAX_TASK_BYTES + 1, false)] {
            let task = "x".repeat(length);
            let response = handle_with_lookups(
                &json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{
                    "name":"codaris_context","arguments":{"task":task}
                }}),
                Path::new("."),
                |_root, _query, _limit| panic!("lexical search must not run"),
                |_root, _name, _limit| panic!("symbol search must not run"),
                |_root, _path| panic!("inspection must not run"),
                |_root, task, _budget| {
                    assert_eq!(task.len(), length);
                    Err("reached".into())
                },
            );
            let text = response.expect("response").to_string();
            assert_eq!(text.contains("context unavailable"), accepted, "{text}");
            assert_eq!(text.contains("task must be 1-8000 bytes"), !accepted);
        }
    }

    #[test]
    fn context_tool_renders_compact_evidence_from_injected_backend() {
        let response = handle_with_lookups(
            &json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{
                "name":"codaris_context","arguments":{"task":"who calls `run`","budget_tokens":900}
            }}),
            Path::new("."),
            |_root, _query, _limit| panic!("lexical search must not run"),
            |_root, _name, _limit| panic!("symbol search must not run"),
            |_root, _path| panic!("inspection must not run"),
            |_root, task, budget| {
                assert_eq!((task, budget), ("who calls `run`", 900));
                Ok(codaris_index::ContextReport {
                    intent: "callers",
                    scope: "indexed source; syntax evidence, not compiler-resolved",
                    identifiers: vec!["run".into()],
                    suspects: Vec::new(),
                    evidence: vec![codaris_index::Evidence {
                        kind: "call",
                        path: "src/main.rs".into(),
                        line: 3,
                        end_line: 3,
                        enclosing: Some("main".into()),
                        in_test: false,
                        text: "run();".into(),
                        digest: None,
                        relevance_score: 0.8,
                        tier: None,
                        target: None,
                    }],
                    missing: Vec::new(),
                    truncated: false,
                    budget_tokens: budget,
                    used_tokens: 40,
                    stale_results_discarded: 0,
                    sync: codaris_index::SyncStats::default(),
                    coverage: Vec::new(),
                    ranked: Vec::new(),
                })
            },
        )
        .expect("response");
        assert_eq!(response["result"]["isError"], false);
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        assert!(text.contains("call src/main.rs:3 [main] run();"), "{text}");
        assert!(
            !text.starts_with('{'),
            "agent-facing text, not JSON: {text}"
        );
        let invalid = handle(&json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"codaris_context","arguments":{"task":""}}}), Path::new(".")).expect("response");
        assert_eq!(invalid["error"]["code"], -32602);
    }

    #[test]
    fn capabilities_report_explicit_limits_without_accessing_repository() {
        let request = json!({"jsonrpc":"2.0","id":21,"method":"tools/call",
            "params":{"name":"codaris_capabilities","arguments":{}}});
        let response = handle_with_lookups(
            &request,
            Path::new("this-directory-does-not-exist"),
            |_root, _query, _limit| panic!("search must not run"),
            |_root, _name, _limit| panic!("symbols must not run"),
            |_root, _path| panic!("file inspection must not run"),
            |_root, _task, _budget| panic!("context must not run"),
        )
        .expect("response");
        assert_eq!(response["result"]["isError"], false);
        let contract: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .expect("contract"),
        )
        .expect("json");
        assert_eq!(
            contract["source_policy"]["max_admitted_files_per_scan"],
            100000
        );
        assert_eq!(
            contract["relationships"]["complete_typed_call_graph"],
            false
        );
        assert_eq!(
            contract["source_policy"]["selected_tool_results_may_be_sent_to_model"],
            true
        );
        assert_eq!(contract["models_or_network_calls_per_query"], 0);
        for language in ["c", "go", "java", "csharp"] {
            assert!(contract["syntax_languages"]
                .as_array()
                .expect("languages")
                .contains(&json!(language)));
        }
    }

    #[test]
    fn graph_symbol_rejects_mixed_or_incomplete_positions_before_accessing_files() {
        for arguments in [
            json!({"symbol":"id","path":"main.rs","line":1,"column":0}),
            json!({"symbol":"id","column":0}),
            json!({"path":"main.rs","line":1}),
            json!({"path":"main.rs","line":0,"column":0}),
            json!({"path":"main.rs","line":1,"column":-1}),
            json!({"path":"main.rs","line":1,"column":1.5}),
            json!({"path":"main.rs","line":1,"column":0,"limit":129}),
            json!({"path":"main.rs","line":1,"column":0,"limit":"4"}),
        ] {
            let response=handle(&json!({"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"codaris_graph_symbol","arguments":arguments}}),Path::new("does-not-exist")).expect("response");
            assert_eq!(response["error"]["code"], -32602, "{response}");
        }
    }

    #[test]
    fn tool_execution_errors_never_expose_paths_or_provider_secrets() {
        const SECRET: &str = r"C:\\Users\\private-person\\secrets\\token_123456";
        for (name, arguments) in [
            (
                "codaris_context",
                json!({"task":"find path","budget_tokens":1200}),
            ),
            ("codaris_search", json!({"query":"needle","limit":3})),
            ("codaris_find_symbol", json!({"name":"needle","limit":3})),
            ("codaris_symbols", json!({"path":"src/main.rs"})),
        ] {
            let req = json!({"jsonrpc":"2.0","id":6,"method":"tools/call",
                "params":{"name":name,"arguments":arguments}});
            let fail = || -> Box<dyn std::error::Error + Send + Sync> {
                std::io::Error::other(SECRET).into()
            };
            let response = handle_with_lookups(
                &req,
                Path::new("."),
                |_root, _query, _limit| Err(fail()),
                |_root, _name, _limit| Err(fail()),
                |_root, _path| Err(fail()),
                |_root, _task, _budget| Err(fail()),
            )
            .expect("MCP response");
            let result = response["result"]["content"][0]["text"]
                .as_str()
                .expect("error text");
            assert_eq!(response["result"]["isError"], true);
            assert!(
                !result.contains(SECRET) && !result.contains("private-person"),
                "{result}"
            );
            assert!(result.contains("Read/Grep/Glob"), "{result}");
        }
    }

    #[test]
    fn notifications_produce_no_response() {
        assert!(handle(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            Path::new(".")
        )
        .is_none());
        // Notifications carrying a `repo` argument must also stay silent.
        assert_eq!(
            saved_repository(
                &json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"arguments":{"repo":"../x"}}})
            ),
            Ok(None)
        );
    }

    #[test]
    fn disallows_unrecognized_tool_and_unbounded_limits() {
        let project = Path::new(".");
        let response = handle(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"other","arguments":{}}}), project).expect("response");
        assert_eq!(response["error"]["code"], -32602);
        for (name, args) in [
            ("codaris_search", json!({"query":"abc","limit":1000000})),
            ("codaris_find_symbol", json!({"name":"abc","limit":99})),
            ("codaris_rank", json!({"query":"abc","limit":0})),
            ("codaris_benchmark", json!({"query":"abc","limit":"bad"})),
            (
                "codaris_blast_radius",
                json!({"path":"src/lib.rs","limit":100}),
            ),
        ] {
            let oversized = handle(
                &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":name,"arguments":args}}),
                project,
            )
            .expect("response");
            assert_eq!(
                oversized["error"]["code"], -32602,
                "{name} did not reject invalid limit: {oversized}"
            );
        }
    }

    #[test]
    fn repo_names_a_saved_copy_and_nothing_else() {
        let call = |tool: &str, repo: Value| {
            saved_repository(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
                "params":{"name":tool,"arguments":{"task":"x","repo":repo}}}))
        };
        for repo in [json!("../x"), json!("C:/Users"), json!(1), json!("a/b/c")] {
            let refusal = call("codaris_context", repo).expect_err("refused");
            assert_eq!(refusal["error"]["code"], -32602);
        }
        assert!(call("codaris_impact", json!("a/b")).is_err());
        let absent = call("codaris_context", json!("no-such-owner/no-such-name"));
        let absent = absent.expect_err("not saved");
        assert_eq!(absent["result"]["isError"], true);
        assert!(absent
            .to_string()
            .contains("codaris look no-such-owner/no-such-name"));
        let plain = json!({"id":1,"method":"tools/call","params":{"name":"codaris_context","arguments":{}}});
        assert_eq!(saved_repository(&plain), Ok(None));
    }

    #[test]
    fn repo_is_offered_only_when_something_is_saved() {
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        let listed = handle(&request, Path::new(".")).expect("tools");
        let mut same = listed.clone();
        offer_repositories(&mut same, &[]);
        assert_eq!(same, listed);
        offer_repositories(&mut same, &["o/n".to_owned()]);
        let tools = same["result"]["tools"].as_array().expect("tools");
        let with: Vec<_> = tools
            .iter()
            .filter(|t| t.pointer("/inputSchema/properties/repo/enum/0") == Some(&json!("o/n")))
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(with.len(), REPOSITORY_TOOLS.len(), "{with:?}");
    }
}
