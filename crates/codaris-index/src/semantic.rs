//! Bridges the text index to `codaris-semantics`: which files hold a name, and their source, checked against its hash.
//!
//! No relationship is stored. Parsed files stay in memory while their hash is the same; answers are worked out again
//! whenever anything in the index changed.

use crate::{connect, db_identity, live_source, write_epoch, DbIdentity, Result};
use codaris_semantics::query::Tier;
use codaris_semantics::systems::{self, Systems};
use codaris_semantics::{supported, LinkKind, Program, Source};
use rusqlite::{params, Connection};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;

/// Parsed files are dropped after a question once they stand for more source than this.
const MAX_HELD: usize = 96 * 1024 * 1024;

/// (path, line, column) → (path, line) of the definitions a compiler named there.
pub type Compiled = dyn Fn(&str, u32, u32) -> Option<Vec<(String, u32)>>;

struct Indexed {
    root: PathBuf,
    conn: Rc<Connection>,
    /// Admitted files the resolver can use, with their hashes.
    files: BTreeMap<String, String>,
    compiled: Option<Rc<Compiled>>,
    /// A file changed on disk since it was indexed: what was answered without it is not kept.
    missed: Cell<bool>,
    /// Per-snapshot memo of `containing(word)` queries.
    containing_cache: RefCell<HashMap<String, Rc<Vec<String>>>>,
}

impl Source for Indexed {
    fn paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn read(&self, path: &str) -> Option<String> {
        let text = live_source(&self.root, path, self.files.get(path)?);
        if text.is_none() {
            self.missed.set(true);
        }
        text
    }

    fn version(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }

    fn compiled(&self, path: &str, line: u32, column: u32) -> Option<Vec<(String, u32)>> {
        self.compiled.as_ref()?(path, line, column)
    }

    fn containing(&self, word: &str) -> Vec<String> {
        if let Some(cached) = self.containing_cache.borrow().get(word) {
            return (**cached).clone();
        }
        let find = || -> Result<Vec<String>> {
            if !word.chars().any(char::is_alphanumeric) {
                return Ok(self.paths());
            }
            let mut stmt = self.conn.prepare_cached(
                "SELECT docs.path FROM docs
                 WHERE docs MATCH ?1
                   AND (
                     docs.path LIKE '%.ts' OR docs.path LIKE '%.tsx' OR docs.path LIKE '%.mts' OR docs.path LIKE '%.cts'
                     OR docs.path LIKE '%.js' OR docs.path LIKE '%.jsx' OR docs.path LIKE '%.mjs' OR docs.path LIKE '%.cjs'
                     OR docs.path LIKE '%.py' OR docs.path LIKE '%.pyi'
                   )
                   AND instr(docs.body, ?2) > 0
                 ORDER BY docs.path",
            )?;
            let phrase = format!("body : \"{}\"", word.replace('"', "\"\""));
            let rows = stmt.query_map(params![phrase, word], |row| row.get::<_, String>(0))?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        };
        let mut found = find().unwrap_or_default();
        found.retain(|p| supported(p) && self.files.contains_key(p));
        let mut cache = self.containing_cache.borrow_mut();
        if cache.len() >= 4_096 {
            cache.clear();
        }
        cache.insert(word.to_owned(), Rc::new(found.clone()));
        found
    }
}

/// The Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby files of the same index, with the build files that name their packages.
struct SystemsFiles {
    files: BTreeMap<String, String>,
    index: Rc<Indexed>,
}

impl Source for SystemsFiles {
    fn paths(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn read(&self, path: &str) -> Option<String> {
        let text = live_source(&self.index.root, path, self.files.get(path)?);
        if text.is_none() {
            self.index.missed.set(true);
        }
        text
    }

    fn version(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }

    fn containing(&self, word: &str) -> Vec<String> {
        let find = || -> Result<Vec<String>> {
            // Paths first: the text of a file is read only where the file counts.
            let mut paths = self
                .index
                .conn
                .prepare_cached("SELECT docs.rowid, docs.path FROM docs WHERE docs MATCH ?1")?;
            let mut holds = self.index.conn.prepare_cached(
                "SELECT instr(docs.body, ?2) > 0 FROM docs WHERE docs.rowid = ?1",
            )?;
            let phrase = format!("body : \"{}\"", word.replace('"', "\"\""));
            let rows = paths.query_map([phrase], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut found = Vec::new();
            for row in rows {
                let (id, path) = row?;
                if self.files.contains_key(&path)
                    && holds.query_row(params![id, word], |row| row.get(0))?
                {
                    found.push(path);
                }
            }
            found.sort_unstable();
            Ok(found)
        };
        find().unwrap_or_else(|_| self.paths())
    }
}

struct Engine {
    conn: Rc<Connection>,
    /// Changes whenever another connection commits.
    version: i64,
    /// Process-wide write epoch; catches same-process updates and invalidations.
    epoch: u64,
    /// On-disk database file identity; catches deleted/recreated SQLite caches.
    db_id: Option<DbIdentity>,
    source: Rc<Indexed>,
    program: Program,
    /// Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby. Read with the first question about them; `None` in `current` until they fit the index again.
    systems: Systems,
    current: Option<Rc<SystemsFiles>>,
    assisted: bool,
}

impl Engine {
    fn systems(&mut self) -> Result<(&mut Systems, Rc<SystemsFiles>)> {
        let files = match &self.current {
            Some(files) => files.clone(),
            None => {
                let wanted = |p: &str| systems::supported(p) || systems::is_manifest(p);
                let files = Rc::new(SystemsFiles {
                    files: indexed_files(&self.conn, wanted)?,
                    index: self.source.clone(),
                });
                self.systems = std::mem::take(&mut self.systems).renew(&*files);
                self.current = Some(files.clone());
                files
            }
        };
        Ok((&mut self.systems, files))
    }
}

/// Opens what a compiler's index knows. Runs on the worker, next to the parsed files.
pub type Snapshot = Box<dyn FnOnce() -> Result<Rc<Compiled>> + Send>;

/// Bounded number of simultaneously cached project engines on the worker thread.
const MAX_CACHED_ENGINES: usize = 3;

struct EnginePool {
    tick: u64,
    engines: HashMap<PathBuf, (u64, Engine)>,
}

impl EnginePool {
    fn new() -> Self {
        Self {
            tick: 0,
            engines: HashMap::new(),
        }
    }

    fn take(&mut self, database: &Path) -> Option<Engine> {
        self.engines.remove(database).map(|(_, engine)| engine)
    }

    fn put(&mut self, database: PathBuf, engine: Engine) {
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        if self.engines.len() >= MAX_CACHED_ENGINES && !self.engines.contains_key(&database) {
            if let Some(oldest) = self
                .engines
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(k, _)| k.clone())
            {
                self.engines.remove(&oldest);
            }
        }
        self.engines.insert(database, (now, engine));
    }
}

type Job = Box<dyn FnOnce(&mut EnginePool) + Send>;

/// Types and syntax are walked recursively, deeper than a default thread stack
/// allows on some platforms. Try bounded stack sizes in descending order so
/// constrained Linux/macOS environments (e.g. musl, RLIMIT_AS, containers)
/// never fail thread creation.
const STACK_CANDIDATES: &[usize] = &[32 * 1024 * 1024, 16 * 1024 * 1024, 8 * 1024 * 1024];

/// The thread that owns the parsed files. It starts with the first question and is replaced if a question fails in it.
static WORKER: Mutex<Option<Sender<Job>>> = Mutex::new(None);

fn worker() -> std::io::Result<Sender<Job>> {
    for &stack in STACK_CANDIDATES {
        let (jobs, waiting) = channel::<Job>();
        if std::thread::Builder::new()
            .name("codaris-semantics".to_owned())
            .stack_size(stack)
            .spawn(move || {
                let mut pool = EnginePool::new();
                for job in waiting {
                    job(&mut pool);
                }
            })
            .is_ok()
        {
            return Ok(jobs);
        }
    }
    let (jobs, waiting) = channel::<Job>();
    std::thread::Builder::new()
        .name("codaris-semantics".to_owned())
        .spawn(move || {
            let mut pool = EnginePool::new();
            for job in waiting {
                job(&mut pool);
            }
        })?;
    Ok(jobs)
}

fn admitted(conn: &Connection) -> Result<BTreeMap<String, String>> {
    indexed_files(conn, |path| {
        supported(path)
            || path.ends_with(".json")
            || path.ends_with("pyproject.toml")
            || path.ends_with("setup.cfg")
    })
}

fn indexed_files(
    conn: &Connection,
    wanted: impl Fn(&str) -> bool,
) -> Result<BTreeMap<String, String>> {
    let mut stmt = conn.prepare_cached("SELECT path, hash FROM files")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?;
    let mut files = BTreeMap::new();
    for row in rows {
        let (path, hash) = row?;
        if wanted(&path) {
            files.insert(path, hash);
        }
    }
    Ok(files)
}

/// Runs a question against the current index. With `compiled`, imported compiler answers come before inferred ones.
pub fn ask<T: Send + 'static>(
    project: &Path,
    database: &Path,
    compiled: Option<Snapshot>,
    question: impl FnOnce(&mut Program) -> T + Send + 'static,
) -> Result<T> {
    ask_engine(project, database, compiled, |engine| {
        Ok(question(&mut engine.program))
    })
}

/// Runs a question about Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby against the current index.
pub fn ask_systems<T: Send + 'static>(
    project: &Path,
    database: &Path,
    question: impl FnOnce(&mut Systems, &dyn Source) -> T + Send + 'static,
) -> Result<T> {
    ask_engine(project, database, None, |engine| {
        let (systems, files) = engine.systems()?;
        Ok(question(systems, &*files))
    })
}

fn ask_engine<T: Send + 'static>(
    project: &Path,
    database: &Path,
    compiled: Option<Snapshot>,
    question: impl FnOnce(&mut Engine) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (project, database) = (project.to_path_buf(), database.to_path_buf());
    let (reply, answer) = channel();
    let mut job: Job = Box::new(move |engine| {
        let _ = reply.send(run(engine, &project, &database, compiled, question));
    });
    let mut worker_slot = WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(running) = &*worker_slot {
        match running.send(job) {
            Ok(()) => {
                drop(worker_slot);
                return answer.recv().map_err(|_| STOPPED)?;
            }
            Err(unsent) => job = unsent.0,
        }
    }
    let started = worker()?;
    started.send(job).map_err(|_| STOPPED)?;
    *worker_slot = Some(started);
    drop(worker_slot);
    answer.recv().map_err(|_| STOPPED)?
}

const STOPPED: &str = "static analysis stopped before it had an answer";

fn run<T>(
    pool: &mut EnginePool,
    project: &Path,
    database: &Path,
    compiled: Option<Snapshot>,
    question: impl FnOnce(&mut Engine) -> Result<T>,
) -> Result<T> {
    let compiled = compiled.map(|open| open()).transpose()?;
    let current_db_id = db_identity(database);
    let current_epoch = write_epoch();
    let old = pool.take(database);
    let same_file = old
        .as_ref()
        .is_some_and(|e| current_db_id.is_some() && e.db_id == current_db_id);
    let (conn, old) = match old {
        Some(engine) if same_file => (engine.conn.clone(), Some(engine)),
        _ => {
            let conn = connect(database)?;
            let _ = conn.execute_batch("PRAGMA mmap_size=268435456; PRAGMA temp_store=MEMORY;");
            (Rc::new(conn), None)
        }
    };
    let db_id = db_identity(database);
    let version: i64 = conn.query_row("PRAGMA data_version", [], |row| row.get(0))?;
    let assisted = compiled.is_some();
    let same = |e: &Engine| {
        e.version == version
            && e.epoch == current_epoch
            && e.db_id == db_id
            && !e.source.missed.get()
            && !assisted
            && !e.assisted
    };
    let mut engine = match old {
        Some(engine) if same(&engine) => engine,
        old => {
            let source = Rc::new(Indexed {
                root: project.canonicalize()?,
                files: admitted(&conn)?,
                conn: conn.clone(),
                compiled,
                missed: Cell::new(false),
                containing_cache: RefCell::new(HashMap::new()),
            });
            let (program, systems) = match old {
                Some(engine) => (engine.program.renew(source.clone()), engine.systems),
                None => (Program::new(source.clone()), Systems::default()),
            };
            Engine {
                conn,
                version,
                epoch: current_epoch,
                db_id,
                source,
                program,
                systems,
                current: None,
                assisted,
            }
        }
    };
    let answer = question(&mut engine)?;
    if engine.program.held() <= MAX_HELD {
        pool.put(database.to_path_buf(), engine);
    }
    Ok(answer)
}

/// What the name on a line is bound to.
#[derive(Debug, Clone)]
pub(crate) enum Bound {
    /// Asked for: how it is used there, and the definition as `path:line`.
    To(&'static str, String),
    /// A call bound to a method that the one asked for replaces.
    Maybe(String),
    /// Not found out.
    Unknown,
    /// Another definition or a package.
    Elsewhere,
}

#[derive(Default)]
pub(crate) struct Bindings {
    lines: BTreeMap<(String, usize), Bound>,
    /// Uses under another name, such as an import alias.
    pub renamed: Vec<(String, usize)>,
    pub names: Vec<String>,
    /// Files that parsed in full: what they do not list is not a use.
    sound: BTreeSet<String>,
    pub capped: bool,
    typed: bool,
    systems: bool,
    pub(crate) system_targets: BTreeSet<(String, usize, usize)>,
}

impl Bindings {
    pub fn at(&self, path: &str, line: usize) -> Option<&Bound> {
        self.lines.get(&(path.to_owned(), line))
    }

    pub fn is_sound(&self, path: &str) -> bool {
        self.sound.contains(path)
    }

    pub(crate) fn supports(&self, path: &str) -> bool {
        (self.typed && supported(path)) || (self.systems && systems::supported(path))
    }
}

/// Definitions the resolver knows by a name, such as `const create = ((…) => …) as Create`: path, first and last line, kind.
pub(crate) fn declared(
    project: &Path,
    database: &Path,
    name: &str,
) -> Result<Vec<(String, usize, usize, &'static str)>> {
    let name = name.to_owned();
    ask(project, database, None, move |program| {
        let all = program.definitions_of(&name, None, None);
        let places = all.into_iter().take(16).map(|at| program.place(at));
        places
            .map(|p| (p.path, p.line as usize, p.end_line as usize, p.kind))
            .collect()
    })
}

/// Binds every use of `name` to one of its definitions, given as (path, first line, last line). `None` when the resolver
/// knows none of them. With `all`, a use of a definition that is not listed still counts as one asked for.
pub(crate) fn bindings(
    project: &Path,
    database: &Path,
    name: &str,
    definitions: &[(String, usize, usize)],
    all: bool,
    owner: Option<&str>,
) -> Result<Option<Bindings>> {
    let mut typed = typed_bindings(project, database, name, definitions, all)?;
    if definitions
        .iter()
        .any(|(path, ..)| systems::supported(path))
    {
        if let Some(other) = system_bindings(project, database, name, definitions, owner)? {
            let out = typed.get_or_insert_with(Bindings::default);
            out.lines.extend(other.lines);
            out.renamed.extend(other.renamed);
            out.names.extend(other.names);
            out.names.sort();
            out.names.dedup();
            out.systems = true;
            out.system_targets = other.system_targets;
            out.capped |= other.capped;
        }
    }
    Ok(typed)
}

fn typed_bindings(
    project: &Path,
    database: &Path,
    name: &str,
    definitions: &[(String, usize, usize)],
    all: bool,
) -> Result<Option<Bindings>> {
    let (name, definitions) = (name.to_owned(), definitions.to_vec());
    ask(project, database, None, move |program| {
        let name = name.as_str();
        let mut wanted = Vec::new();
        for (path, first, last) in definitions.iter().filter(|(p, ..)| supported(p)) {
            for at in program.definitions_of(name, None, Some(path)) {
                let line = program.place(at).line as usize;
                if *first <= line && line <= *last && !wanted.contains(&at) {
                    // Of a function and a namesake inside it, the outer one is meant.
                    wanted.push(at);
                    break;
                }
            }
        }
        if wanted.is_empty() {
            return None;
        }
        let found = program.uses(&wanted);
        let mut out = Bindings {
            capped: found.capped,
            typed: true,
            ..Bindings::default()
        };
        let mut renamed = BTreeSet::new();
        let place = |p: &codaris_semantics::Place| format!("{}:{}", p.path, p.line);
        for relation in &found.relations {
            let link = &relation.link;
            let bound = match relation.tier {
                Tier::Compiler | Tier::Inferred => {
                    let kind = match link.kind {
                        LinkKind::Call => "call",
                        LinkKind::Import => "import",
                        _ => "reference",
                    };
                    let target = relation.target.map(|i| program.place(wanted[i]));
                    Bound::To(kind, target.as_ref().map(place).unwrap_or_default())
                }
                Tier::Possible => {
                    Bound::Maybe(relation.through.as_ref().map(place).unwrap_or_default())
                }
                Tier::Unresolved => Bound::Unknown,
                Tier::Elsewhere => match link.to.iter().find(|t| all && t.name == name) {
                    Some(other) if link.kind == LinkKind::Call => Bound::To("call", place(other)),
                    Some(other) => Bound::To("reference", place(other)),
                    None => Bound::Elsewhere,
                },
            };
            let key = (link.path.clone(), link.line as usize);
            if link.name != name && !matches!(bound, Bound::Elsewhere | Bound::Unknown) {
                renamed.insert(key.clone());
            }
            // One answer per line: a call before a mention, a known use before an unknown one.
            let rank = |b: &Bound| match b {
                Bound::To("call", _) => 0,
                Bound::To(..) => 1,
                Bound::Maybe(_) => 2,
                Bound::Unknown => 3,
                Bound::Elsewhere => 4,
            };
            let better = out.lines.get(&key).is_none_or(|k| rank(&bound) < rank(k));
            if better {
                out.lines.insert(key, bound);
            }
        }
        out.renamed = renamed.into_iter().collect();
        let used: BTreeSet<&String> = found.relations.iter().map(|r| &r.link.name).collect();
        out.names = found
            .names
            .iter()
            .filter(|n| used.contains(n))
            .cloned()
            .collect();
        for path in program.source.containing(name) {
            if program.is_sound(&path) {
                out.sound.insert(path);
            }
        }
        Some(out)
    })
}

/// Bind system-language call sites using the same resolver as trace. A
/// manifest anchors package/module resolution; loose snippets retain lexical
/// evidence instead of claiming that an incomplete module graph is authoritative.
fn system_bindings(
    project: &Path,
    database: &Path,
    name: &str,
    definitions: &[(String, usize, usize)],
    owner: Option<&str>,
) -> Result<Option<Bindings>> {
    let name = name.to_owned();
    let definitions = definitions.to_vec();
    let owner = owner.map(str::to_owned);
    ask_systems(project, database, move |systems, source| {
        let paths = source.paths();
        let rust = paths
            .iter()
            .any(|p| p.rsplit('/').next() == Some("Cargo.toml"));
        let go = paths.iter().any(|p| p.rsplit('/').next() == Some("go.mod"));
        let mut wanted = systems.named(&name, owner.as_deref(), None);
        wanted.retain(|def| {
            let (path, first, last) = systems.place(*def);
            // These two find their names by way of the build file.
            let anchored = match path.rsplit('.').next() {
                Some("rs") => rust,
                Some("go") => go,
                _ => true,
            };
            anchored
                && definitions
                    .iter()
                    .any(|(p, a, b)| *p == path && *a <= last as usize && first as usize <= *b)
        });
        if wanted.is_empty() {
            return None;
        }
        let mut out = Bindings {
            systems: true,
            ..Bindings::default()
        };
        let rank = |b: &Bound| match b {
            Bound::To("call", _) => 0,
            Bound::To(..) => 1,
            Bound::Maybe(_) => 2,
            Bound::Unknown => 3,
            Bound::Elsewhere => 4,
        };
        let mut aliases = BTreeSet::new();
        for def in wanted.iter().copied() {
            let (path, first, last) = systems.place(def);
            out.system_targets
                .insert((path, first as usize, last as usize));
        }
        let asked: HashSet<_> = wanted.iter().copied().collect();
        for (usage, meant) in systems.name_uses(&wanted, source) {
            let target = meant.map(|def| {
                let (path, first, _) = systems.place(def);
                format!("{path}:{first}")
            });
            let bound = usage.through.is_none();
            let known = match (usage.bound, target, bound) {
                (systems::Bound::Unknown, _, _) => Bound::Unknown,
                (_, Some(target), false) => Bound::Maybe(target),
                // An overload that was not asked about may be the one meant.
                (systems::Bound::Known, Some(target), true)
                    if usage.to.iter().any(|to| !asked.contains(to)) =>
                {
                    Bound::Maybe(target)
                }
                (systems::Bound::Known, Some(target), true) => {
                    let kind = if usage.kind == systems::Use::Call {
                        "call"
                    } else {
                        "reference"
                    };
                    Bound::To(kind, target)
                }
                _ => Bound::Elsewhere,
            };
            let key = (usage.path, usage.line as usize);
            if usage.name.as_ref() != name.as_str()
                && matches!(known, Bound::To(..) | Bound::Maybe(_))
            {
                aliases.insert(key.clone());
                out.names.push(usage.name.to_string());
            }
            if out.lines.get(&key).is_none_or(|b| rank(&known) < rank(b)) {
                out.lines.insert(key, known);
            }
        }
        out.renamed = aliases.into_iter().collect();
        out.capped = systems.capped() || systems.unread() > 0;
        Some(out)
    })
}
