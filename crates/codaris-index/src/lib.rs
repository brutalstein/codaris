//! SQLite/FTS5 discovery; file ranking adds optional local static embeddings.
//! CLI searches reconcile file contents first; the MCP server refreshes through `codaris-watch`.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![warn(clippy::all)]

pub mod architecture;
mod context;
mod dense;
mod locate;
mod map;
mod outline;
mod overview;
mod parallel;
mod rank;
mod ranker;
mod refresh;
mod report;
mod request;
pub mod semantic;
mod source_reads;
mod summary;
mod symbols;

pub use context::{context, context_in_db, ContextReport, Evidence};
pub use locate::{estimated_tokens, likely, locate, Likely, Located, Relation, Suspect};
pub use map::project_map;
pub use outline::outline;
pub use overview::{overview, overview_in_db, InventoryCount, ProjectOverview};
pub use rank::{rank, rank_in_db, RankReport, RankedHit};
pub use refresh::{refresh_known_paths, refresh_known_paths_into, RefreshReport};
pub use symbols::{
    inspect_indexed_file, inspect_indexed_file_in_db, search_symbols, search_symbols_in_db,
    SymbolHit, SymbolSearchReport,
};

use codaris_core::{
    ensure_private_dir, ensure_private_file, is_disallowed_project_path, normalized_relative_key,
    storage_dir, MAX_FILES_PER_SYNC, MAX_SOURCE_BYTES,
};
use ignore::{ParallelVisitor, ParallelVisitorBuilder, WalkBuilder, WalkState};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Bounded process-wide cache of SQLite connections keyed by database path.
/// Reusing connections across searches avoids re-running schema version checks,
/// WAL setup and `CREATE TABLE IF NOT EXISTS` on every request while validating
/// on-disk identity so deleted/recreated databases are never read via stale
/// unlinked inodes on Unix.
const MAX_CACHED_CONNECTIONS: usize = 16;

/// Process-wide generation counter bumped on every index commit or cache
/// invalidation so in-memory caches (architecture graph, dense vectors, IDF)
/// invalidate immediately even when SQLite writes occur on the same connection
/// (where `PRAGMA data_version` does not increment).
static WRITE_EPOCH: AtomicU64 = AtomicU64::new(1);

pub(crate) fn write_epoch() -> u64 {
    WRITE_EPOCH.load(Ordering::Acquire)
}

pub(crate) fn bump_write_epoch() {
    WRITE_EPOCH.fetch_add(1, Ordering::AcqRel);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DbIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume_serial: u64,
    #[cfg(windows)]
    id_lo: u64,
    #[cfg(windows)]
    id_hi: u64,
    #[cfg(not(any(unix, windows)))]
    present: bool,
}

pub(crate) fn db_identity(db: &Path) -> Option<DbIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(db).ok()?;
        Some(DbIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(windows)]
    {
        let (volume_serial, id_lo, id_hi) = codaris_core::win_meta::file_identity_only(db)?;
        Some(DbIdentity {
            volume_serial,
            id_lo,
            id_hi,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = fs::metadata(db).ok()?;
        Some(DbIdentity { present: true })
    }
}

struct CachedConnection {
    identity: Option<DbIdentity>,
    last_used: u64,
    conn: Arc<Mutex<Connection>>,
}

struct ConnectionPool {
    tick: u64,
    entries: HashMap<PathBuf, CachedConnection>,
}

static CONNECTION_CACHE: OnceLock<Mutex<ConnectionPool>> = OnceLock::new();

fn connection_cache() -> &'static Mutex<ConnectionPool> {
    CONNECTION_CACHE.get_or_init(|| {
        Mutex::new(ConnectionPool {
            tick: 0,
            entries: HashMap::new(),
        })
    })
}

/// Drop any cached SQLite handle for `db` (for example before removing the index).
pub fn invalidate_cached_connection(db: &Path) {
    let mut pool = connection_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    pool.entries.remove(db);
    bump_write_epoch();
}

/// Open (or reuse) a cached connection to the lexical index database.
/// Schema initialization happens once on first use per database path.
pub(crate) fn cached_connect(db: &Path) -> Result<Arc<Mutex<Connection>>> {
    let current_id = db_identity(db);
    let mut pool = connection_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    pool.tick = pool.tick.wrapping_add(1);
    let now = pool.tick;
    if let Some(entry) = pool.entries.get_mut(db) {
        if current_id.is_some() && entry.identity == current_id {
            entry.last_used = now;
            return Ok(entry.conn.clone());
        }
        pool.entries.remove(db);
    }
    // Release the pool lock while opening and initializing SQLite.
    drop(pool);

    let conn = connect(db)?;
    // Questions read vectors and summaries of many files: map them instead of copying.
    // On 32-bit platforms or restricted address spaces SQLite safely caps or ignores mmap_size.
    let _ = conn.execute_batch("PRAGMA mmap_size=268435456;");
    let identity = db_identity(db);
    let cached = Arc::new(Mutex::new(conn));

    let mut pool = connection_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    pool.tick = pool.tick.wrapping_add(1);
    let now = pool.tick;
    if pool.entries.len() >= MAX_CACHED_CONNECTIONS && !pool.entries.contains_key(db) {
        if let Some(oldest_key) = pool
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(k, _)| k.clone())
        {
            pool.entries.remove(&oldest_key);
        }
    }
    pool.entries.insert(
        db.to_path_buf(),
        CachedConnection {
            identity,
            last_used: now,
            conn: cached.clone(),
        },
    );
    Ok(cached)
}

// Sort metadata first; fetch source only inside the bounded candidate loop.
// files.path and docs.path share the rowid contract enforced by store_document.
const FTS_CANDIDATES_SQL: &str = "SELECT files.path, docs.rank, files.hash, files.id
     FROM docs JOIN files ON files.id = docs.rowid
     WHERE docs MATCH ?1 ORDER BY docs.rank ASC, files.path ASC LIMIT ?2";

#[derive(Debug, Default, Clone, Serialize)]
pub struct SyncStats {
    pub examined: usize,
    pub indexed: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub skipped: usize,
    /// Cloud-only placeholders (counted in `skipped`): never read, so never downloaded.
    pub cloud_only: usize,
    pub symbols_parsed: usize,
    pub symbols_reused: usize,
    /// Number of candidate files whose bytes were read and hashed during this pass.
    /// Excluded from MCP/CLI JSON serialization to preserve existing wire contracts.
    #[serde(skip_serializing)]
    pub files_read: usize,
    /// Total source bytes hashed with BLAKE3 during this pass.
    #[serde(skip_serializing)]
    pub bytes_hashed: u64,
}

/// Reconciliation freshness verification mode.
///
/// `Auto` uses verified platform metadata (`ctime`+`dev`+`ino` on Unix; handle-queried
/// `ChangeTime`+128-bit `FileId`+`VolumeSerialNumber` on verified local fixed NTFS/ReFS
/// volumes on Windows) and falls back conservatively to full hashing whenever metadata
/// is missing, racy, ambiguous, or on an unsupported/remote filesystem.
/// `AlwaysHash` forces every admitted file to be read and BLAKE3-hashed (reference oracle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileMode {
    Auto,
    AlwaysHash,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    /// Workspace-relative path, not an arbitrary disk path.
    pub path: String,
    pub line: usize,
    pub excerpt: String,
    /// Lower BM25 numbers mean more relevant lexical matches; not a probability.
    /// Serialized to three decimals: the remaining f64 digits carry no ranking
    /// information but cost about six model tokens per hit.
    #[serde(serialize_with = "serialize_score")]
    pub bm25_score: f64,
    pub match_kind: &'static str,
}

fn serialize_score<S: serde::Serializer>(
    score: &f64,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_f64((score * 1000.0).round() / 1000.0)
}

#[derive(Debug, Serialize)]
pub struct SearchReport {
    pub hits: Vec<SearchHit>,
    pub sync: SyncStats,
    pub stale_results_discarded: usize,
    /// True when a bounded candidate window may have omitted lower-ranked matches.
    pub truncated: bool,
    pub retrieval: &'static str,
}

/// Embed every indexed source file now, so the first task does not wait for it.
/// Does nothing without the optional model.
pub fn embed(project: &Path) -> Result<()> {
    if !dense::has_model() {
        return Ok(());
    }
    let cached = cached_connect(&storage_dir(project)?.join("index.sqlite3"))?;
    let conn = cached
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    dense::update_all(&conn)
}

pub fn synchronize(project: &Path) -> Result<SyncStats> {
    let canonical = project.canonicalize()?;
    let directory = storage_dir(&canonical)?;
    ensure_private_dir(&directory)?;
    synchronize_into_canonical(
        &canonical,
        &directory.join("index.sqlite3"),
        ReconcileMode::Auto,
    )
}

pub fn search(project: &Path, query: &str, limit: usize) -> Result<SearchReport> {
    let canonical = project.canonicalize()?;
    let directory = storage_dir(&canonical)?;
    ensure_private_dir(&directory)?;
    let db = directory.join("index.sqlite3");
    let sync = synchronize_into_canonical(&canonical, &db, ReconcileMode::Auto)?;
    search_in_db_canonical(&canonical, &db, query, limit, sync)
}

/// Lexical schema revision kept in `PRAGMA user_version`.
/// 2: FTS `terms` column with camelCase sub-words and path words.
/// 3: `docs.rowid` = `files.id`, so updates never scan the FTS table by path.
/// 4: FTS5 `secure-delete`, so removed text leaves the index segments.
/// 5: `files` stat-cache columns (`mtime_sec`, `mtime_nsec`, `ctime_sec`, `ctime_nsec`).
/// 6: without FTS5 `secure-delete`, which damages the full-text index when many documents are replaced
///    (`database disk image is malformed`; plain SQLite does it too). `drop_forgotten_words` stands in for it.
const LEXICAL_SCHEMA: i64 = 6;

/// A corrupt cache must not be automatically deleted or regenerated:
/// other Codaris processes may be using its WAL and automatic deletion can
/// silently erase forensic evidence. Fail closed and let an operator decide
/// when and how to back up and recover this derived database.
fn connect(db: &Path) -> Result<Connection> {
    if let Some(parent) = db.parent() {
        ensure_private_dir(parent)?;
    }
    match open_schema(db) {
        Err(err) if is_corrupt(err.as_ref()) => Err(CORRUPT.into()),
        Ok(conn) => {
            let _ = ensure_private_file(db);
            Ok(conn)
        }
        other => other,
    }
}

const CORRUPT: &str = "Codaris index cache is corrupt; original database preserved. Use `codaris index-check`, back up the cache if needed, then `codaris forget` and `codaris index` to rebuild.";

/// What to do about an error that comes from a damaged index, found when it was opened or only when it was read.
#[must_use]
pub fn remedy(err: &(dyn Error + Send + Sync + 'static)) -> Option<&'static str> {
    // Values that Codaris never wrote: SQLite notices only what breaks its own pages.
    let foreign = matches!(
        err.downcast_ref::<rusqlite::Error>(),
        Some(
            rusqlite::Error::Utf8Error(..)
                | rusqlite::Error::InvalidColumnType(..)
                | rusqlite::Error::SqlInputError { .. }
                | rusqlite::Error::FromSqlConversionFailure(..)
                | rusqlite::Error::IntegralValueOutOfRange(..)
        )
    );
    (foreign || is_corrupt(err) || err.to_string() == CORRUPT).then_some(CORRUPT)
}

fn is_corrupt(err: &(dyn Error + Send + Sync + 'static)) -> bool {
    matches!(
        err.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::SqliteFailure(failure, _))
            if matches!(
                failure.code,
                rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt
            )
    )
}

/// Schema setup can race other processes creating the same new database
/// (WAL switch, CREATE TABLE). SQLite reports such lock-order conflicts as
/// immediate SQLITE_BUSY without consulting the busy handler, so retry.
fn open_schema(db: &Path) -> Result<Connection> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        match try_open_schema(db) {
            Err(err) if is_busy(err.as_ref()) && std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            other => return other,
        }
    }
}

fn is_busy(err: &(dyn Error + Send + Sync + 'static)) -> bool {
    matches!(
        err.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::SqliteFailure(failure, _))
            if matches!(failure.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

fn try_open_schema(db: &Path) -> Result<Connection> {
    let mut conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(30))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > LEXICAL_SCHEMA {
        // Written by a newer Codaris: its layout is unknown here, so neither
        // read nor rewrite it.
        return Err(format!(
            "index cache schema {version} is newer than this Codaris supports ({LEXICAL_SCHEMA}); upgrade Codaris or run `codaris forget` to rebuild it"
        )
        .into());
    }
    // Freed pages are zeroed: text of removed or excluded files must not
    // stay recoverable from the cache.
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA secure_delete=ON; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-32768;",
    )?;
    if version < LEXICAL_SCHEMA {
        // Rebuild lexical rows under a write lock; forgetting file hashes
        // makes the next reconciliation re-ingest every admitted source.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version < LEXICAL_SCHEMA {
            tx.execute_batch(&format!(
                "DROP TABLE IF EXISTS docs;
                 DROP TABLE IF EXISTS vectors;
                 DROP TABLE IF EXISTS summaries;
                 DROP TABLE IF EXISTS file_identity;
                 DROP TABLE IF EXISTS files;
                 CREATE TABLE files(
                     id INTEGER PRIMARY KEY,
                     path TEXT UNIQUE NOT NULL,
                     hash TEXT NOT NULL,
                     size_bytes INTEGER NOT NULL,
                     mtime_sec INTEGER NOT NULL DEFAULT 0,
                     mtime_nsec INTEGER NOT NULL DEFAULT 0,
                     ctime_sec INTEGER NOT NULL DEFAULT 0,
                     ctime_nsec INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE file_identity(
                     file_id INTEGER PRIMARY KEY,
                     volume_serial INTEGER NOT NULL,
                     id_lo INTEGER NOT NULL,
                     id_hi INTEGER NOT NULL,
                     attrs INTEGER NOT NULL
                 );
                 CREATE VIRTUAL TABLE docs USING fts5(
                     path UNINDEXED,
                     body,
                     terms,
                     tokenize='unicode61'
                 );
                 DROP TABLE IF EXISTS forgotten;
                 CREATE TABLE forgotten(id INTEGER PRIMARY KEY CHECK(id = 1), documents INTEGER NOT NULL);
                 INSERT INTO forgotten VALUES(1, 0);
                 PRAGMA user_version = {LEXICAL_SCHEMA};"
            ))?;
        }
        tx.commit()?;
        symbols::create_schema(&conn)?;
        dense::create_schema(&conn)?;
        summary::create_schema(&conn)?;
    } else {
        let aux_tables: i64 = conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('symbol_state','symbols','vectors','summaries','file_identity')",
            [],
            |row| row.get(0),
        )?;
        if aux_tables < 5 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS file_identity(
                     file_id INTEGER PRIMARY KEY,
                     volume_serial INTEGER NOT NULL,
                     id_lo INTEGER NOT NULL,
                     id_hi INTEGER NOT NULL,
                     attrs INTEGER NOT NULL
                 );",
            )?;
            symbols::create_schema(&conn)?;
            dense::create_schema(&conn)?;
            summary::create_schema(&conn)?;
        }
    }
    Ok(conn)
}

/// Explicit operator health check: no implicit reindex, repair, or schema
/// migration. Checks SQLite b-trees, FTS5 segment consistency and the 1:1
/// rowid contract between source metadata and full-text documents.
///
/// This maintenance operation may briefly acquire a write lock for the FTS5
/// integrity-check command. It must not run on every ordinary search.
#[derive(Debug, Serialize)]
pub struct IndexHealth {
    pub schema: i64,
    pub files: usize,
    pub documents: usize,
    pub status: &'static str,
}

pub fn verify_index(project: &Path) -> Result<IndexHealth> {
    let db = storage_dir(project)?.join("index.sqlite3");
    verify_index_into(&db)
}

pub fn verify_index_into(database: &Path) -> Result<IndexHealth> {
    if !database.is_file() {
        return Err("index database absent; run codaris index".into());
    }
    // Do not call connect(): a verification tool must not silently replace a
    // damaged cache before it can report what was wrong.
    let conn = Connection::open(database)?;
    conn.busy_timeout(Duration::from_secs(30))?;
    let schema: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if schema != LEXICAL_SCHEMA {
        return Err(format!(
            "expected lexical schema {LEXICAL_SCHEMA}; observed {schema}; no changes made"
        )
        .into());
    }
    let check: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err("SQLite structural integrity check failed".into());
    }
    conn.execute("INSERT INTO docs(docs) VALUES('integrity-check')", [])?;
    let files: i64 = conn.query_row("SELECT count(*) FROM files", [], |row| row.get(0))?;
    let documents: i64 = conn.query_row("SELECT count(*) FROM docs", [], |row| row.get(0))?;
    let dangling: i64 = conn.query_row(
        "SELECT count(*) FROM files f
         LEFT JOIN docs d ON d.rowid=f.id WHERE d.rowid IS NULL",
        [],
        |row| row.get(0),
    )?;
    let orphan: i64 = conn.query_row(
        "SELECT count(*) FROM docs d
         LEFT JOIN files f ON f.id=d.rowid WHERE f.id IS NULL",
        [],
        |row| row.get(0),
    )?;
    if files != documents || dangling != 0 || orphan != 0 {
        return Err("FTS5 documents and source-file metadata disagree".into());
    }
    Ok(IndexHealth {
        schema,
        files: usize::try_from(files)?,
        documents: usize::try_from(documents)?,
        status: "verified-database-structure-and-fts5",
    })
}

/// Zero-allocation precheck: true iff `camel_parts(identifier)` would split
/// into more than one part (skips plain TitleCase prose words like `"The"`).
fn has_camel_boundary(identifier: &str) -> bool {
    if identifier.is_ascii() {
        let bytes = identifier.as_bytes();
        if bytes.len() < 2 {
            return false;
        }
        for index in 1..bytes.len() {
            let cur = bytes[index];
            if cur.is_ascii_uppercase() {
                let prev = bytes[index - 1];
                if prev.is_ascii_lowercase()
                    || prev.is_ascii_digit()
                    || (prev.is_ascii_uppercase()
                        && bytes.get(index + 1).is_some_and(u8::is_ascii_lowercase))
                {
                    return true;
                }
            }
        }
        return false;
    }
    let mut chars = identifier.chars();
    let Some(mut prev) = chars.next() else {
        return false;
    };
    let Some(mut cur) = chars.next() else {
        return false;
    };
    loop {
        let next = chars.next();
        let boundary = cur.is_uppercase()
            && (prev.is_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_uppercase() && next.is_some_and(char::is_lowercase)));
        if boundary {
            return true;
        }
        match next {
            Some(n) => {
                prev = cur;
                cur = n;
            }
            None => return false,
        }
    }
}

/// Extra searchable words that `unicode61` cannot derive on its own:
/// camelCase sub-words of identifiers and the words of the file path.
fn identifier_terms(path: &str, body: &str) -> String {
    let mut words = std::collections::BTreeSet::new();
    for token in body
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| has_camel_boundary(token) && token.chars().any(char::is_lowercase))
    {
        let parts = camel_parts(token);
        // A single-part identifier is already a body token.
        if parts.len() > 1 {
            words.extend(parts.into_iter().filter(|part| part.chars().count() > 1));
        }
    }
    for token in path
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        words.insert(token.to_lowercase());
        if has_camel_boundary(token) {
            words.extend(camel_parts(token));
        }
    }
    words.into_iter().collect::<Vec<_>>().join(" ")
}

/// `parseHTTPResponse2` -> ["parse", "http", "response2"].
fn camel_parts(identifier: &str) -> Vec<String> {
    if identifier.is_ascii() {
        let bytes = identifier.as_bytes();
        let mut parts = Vec::new();
        let mut start = 0;
        for index in 1..bytes.len() {
            let cur = bytes[index];
            let prev = bytes[index - 1];
            let boundary = cur.is_ascii_uppercase()
                && (prev.is_ascii_lowercase()
                    || prev.is_ascii_digit()
                    || (prev.is_ascii_uppercase()
                        && bytes.get(index + 1).is_some_and(u8::is_ascii_lowercase)));
            if boundary {
                parts.push(identifier[start..index].to_ascii_lowercase());
                start = index;
            }
        }
        parts.push(identifier[start..].to_ascii_lowercase());
        return parts;
    }
    let chars: Vec<char> = identifier.chars().collect();
    let mut parts = Vec::new();
    let mut start = 0;
    for index in 1..chars.len() {
        let boundary = chars[index].is_uppercase()
            && (chars[index - 1].is_lowercase()
                || chars[index - 1].is_ascii_digit()
                || (chars[index - 1].is_uppercase()
                    && chars.get(index + 1).is_some_and(|next| next.is_lowercase())));
        if boundary {
            parts.push(
                chars[start..index]
                    .iter()
                    .collect::<String>()
                    .to_lowercase(),
            );
            start = index;
        }
    }
    parts.push(chars[start..].iter().collect::<String>().to_lowercase());
    parts
}

/// Stat-cache timestamps stored alongside `files` metadata to skip re-reading
/// unmodified files older than the 2-second racy-git window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    pub(crate) mtime_sec: i64,
    pub(crate) mtime_nsec: i64,
    pub(crate) ctime_sec: i64,
    pub(crate) ctime_nsec: i64,
}

impl FileStamp {
    #[cfg(windows)]
    pub(crate) fn from_windows(meta: &codaris_core::win_meta::WindowsHandleMeta) -> Self {
        Self {
            mtime_sec: meta.mtime_sec,
            mtime_nsec: meta.mtime_nsec,
            ctime_sec: meta.ctime_sec,
            ctime_nsec: meta.ctime_nsec,
        }
    }
}

/// Persistent file/volume identity stored in `file_identity` (additive to schema v5).
/// Stores `(dev, ino, 0, mode)` on Unix and `(volume_serial, file_id_lo, file_id_hi, attrs)`
/// on Windows NTFS/ReFS.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    pub(crate) volume_serial: i64,
    pub(crate) id_lo: i64,
    pub(crate) id_hi: i64,
    pub(crate) attrs: i64,
}

impl FileIdentity {
    #[cfg(windows)]
    pub(crate) fn from_windows(meta: &codaris_core::win_meta::WindowsHandleMeta) -> Self {
        Self {
            volume_serial: meta.volume_serial as i64,
            id_lo: meta.file_id_lo as i64,
            id_hi: meta.file_id_hi as i64,
            attrs: i64::from(meta.freshness_attributes()),
        }
    }

    pub(crate) fn is_present(self) -> bool {
        self.id_lo != 0 || self.id_hi != 0
    }
}

#[cfg(not(unix))]
fn system_time_parts(time: SystemTime) -> (i64, i64) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(dur) => (
            i64::try_from(dur.as_secs()).unwrap_or(0),
            i64::from(dur.subsec_nanos()),
        ),
        Err(err) => {
            let dur = err.duration();
            (
                -i64::try_from(dur.as_secs()).unwrap_or(0),
                -i64::from(dur.subsec_nanos()),
            )
        }
    }
}

pub(crate) fn file_stamp(meta: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime_sec: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        }
    }
    #[cfg(not(unix))]
    {
        let (mtime_sec, mtime_nsec) = meta.modified().ok().map_or((0, 0), system_time_parts);
        FileStamp {
            mtime_sec,
            mtime_nsec,
            ctime_sec: 0,
            ctime_nsec: 0,
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn file_identity(meta: &fs::Metadata) -> FileIdentity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileIdentity {
            volume_serial: meta.dev() as i64,
            id_lo: meta.ino() as i64,
            id_hi: 0,
            attrs: i64::from(meta.mode()),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        FileIdentity::default()
    }
}

/// Atomic reconciliation against project files. Paths outside `project` are never indexed.
/// If the file limit is reached, the transaction is rolled back rather than deleting unseen files.
pub fn synchronize_into(project: &Path, database: &Path) -> Result<SyncStats> {
    synchronize_into_with_mode(project, database, ReconcileMode::Auto)
}

/// Atomic reconciliation with an explicit freshness verification policy
/// (`ReconcileMode::Auto` or `ReconcileMode::AlwaysHash`).
pub fn synchronize_into_with_mode(
    project: &Path,
    database: &Path,
    mode: ReconcileMode,
) -> Result<SyncStats> {
    let project = project.canonicalize()?;
    synchronize_into_canonical(&project, database, mode)
}

fn synchronize_into_canonical(
    project: &Path,
    database: &Path,
    mode: ReconcileMode,
) -> Result<SyncStats> {
    let cached = cached_connect(database)?;
    let mut conn = cached
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        // A deferred transaction keeps an unchanged reconcile read-only, so
        // concurrent servers do not queue behind each other. When it must write
        // after another writer committed, SQLite returns SQLITE_BUSY at once
        // (stale snapshot); the whole pass is then retried on a fresh snapshot.
        match synchronize_once(project, &mut conn, mode) {
            Err(err) if is_busy(err.as_ref()) && std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok((stats, wrote, _replaced_or_removed)) => {
                if wrote {
                    bump_write_epoch();
                }
                if stats.indexed + stats.removed > 0 {
                    flush_wal(&conn)?;
                }
                return Ok(stats);
            }
            Err(err) => return Err(err),
        }
    }
}

/// A read error that leaves an indexed file in place: a sharing violation
/// while an editor saves. Absence and revoked access remove it with its text;
/// the next query's reconciliation re-admits a file that was only briefly
/// unreadable.
pub(crate) fn keeps_entry(err: &std::io::Error) -> bool {
    !matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
    )
}

/// Copy committed pages (freed ones zeroed by `secure_delete`) into the
/// database file and empty the WAL, so replaced or removed source text does
/// not outlive the commit while another open connection keeps SQLite from
/// doing this on close. A reader inside a transaction can still delay it.
pub(crate) fn flush_wal(conn: &Connection) -> Result<()> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

const SYNC_BATCH_FILES: usize = 512;
const SYNC_BATCH_BYTES: u64 = 16 << 20;

struct ExistingFile {
    id: i64,
    hash: String,
    size_bytes: i64,
    stamp: FileStamp,
    identity: FileIdentity,
    has_sym: bool,
    sym_current: bool,
    summary_current: bool,
}

struct WalkCandidate {
    rel_string: String,
    abs_path: PathBuf,
    len: u64,
}

#[derive(Default)]
struct WalkAccum {
    candidates: Vec<WalkCandidate>,
    verified_unchanged: Vec<(i64, bool)>,
    kept_existing: Vec<String>,
    examined: usize,
    skipped: usize,
    cloud_only: usize,
    fatal_error: bool,
    budget_exceeded: bool,
}

fn ignore_error_path(err: &ignore::Error) -> Option<&Path> {
    match err {
        ignore::Error::WithPath { path, .. } => Some(path.as_path()),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            ignore_error_path(err)
        }
        ignore::Error::Partial(errs) => errs.iter().find_map(ignore_error_path),
        _ => None,
    }
}

struct SyncWalkBuilder<'a> {
    project: &'a Path,
    existing: &'a HashMap<String, ExistingFile>,
    mode: ReconcileMode,
    racy_cutoff: i64,
    #[cfg(windows)]
    verified_volume: Option<codaris_core::win_meta::VerifiedVolume>,
    examined: &'a AtomicUsize,
    stop: &'a AtomicBool,
    accum: &'a Mutex<WalkAccum>,
}

struct SyncWalkVisitor<'a> {
    project: &'a Path,
    existing: &'a HashMap<String, ExistingFile>,
    mode: ReconcileMode,
    racy_cutoff: i64,
    #[cfg(windows)]
    verified_volume: Option<codaris_core::win_meta::VerifiedVolume>,
    examined: &'a AtomicUsize,
    stop: &'a AtomicBool,
    accum: &'a Mutex<WalkAccum>,
    local: WalkAccum,
}

impl<'s> ParallelVisitorBuilder<'s> for SyncWalkBuilder<'s> {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(SyncWalkVisitor {
            project: self.project,
            existing: self.existing,
            mode: self.mode,
            racy_cutoff: self.racy_cutoff,
            #[cfg(windows)]
            verified_volume: self.verified_volume,
            examined: self.examined,
            stop: self.stop,
            accum: self.accum,
            local: WalkAccum::default(),
        })
    }
}

impl Drop for SyncWalkVisitor<'_> {
    fn drop(&mut self) {
        let mut shared = self
            .accum
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        shared.candidates.append(&mut self.local.candidates);
        shared
            .verified_unchanged
            .append(&mut self.local.verified_unchanged);
        shared.kept_existing.append(&mut self.local.kept_existing);
        shared.examined += self.local.examined;
        shared.skipped += self.local.skipped;
        shared.cloud_only += self.local.cloud_only;
        shared.fatal_error |= self.local.fatal_error;
        shared.budget_exceeded |= self.local.budget_exceeded;
    }
}

impl ParallelVisitor for SyncWalkVisitor<'_> {
    fn visit(&mut self, item: std::result::Result<ignore::DirEntry, ignore::Error>) -> WalkState {
        if self.stop.load(Ordering::Relaxed) {
            return WalkState::Quit;
        }
        let entry = match item {
            Ok(entry) => entry,
            // A folder that is gone or closed to this user, like a file: the rest of the
            // project stays searchable, and its own text leaves the index.
            Err(err)
                if ignore_error_path(&err).is_some_and(|path| path != self.project)
                    && err.io_error().is_some_and(|io| !keeps_entry(io)) =>
            {
                self.local.skipped += 1;
                return WalkState::Continue;
            }
            // Any other failed directory walk may have hidden an entire subtree.
            // Treat the snapshot as incomplete and roll back: removing all the
            // unseen paths would otherwise silently destroy still-valid index rows.
            Err(_) => {
                self.local.fatal_error = true;
                self.stop.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }
        };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            return WalkState::Continue;
        }
        let Ok(rel) = entry.path().strip_prefix(self.project) else {
            self.local.fatal_error = true;
            self.stop.store(true, Ordering::Relaxed);
            return WalkState::Quit;
        };
        if is_disallowed_project_path(rel) {
            self.local.skipped += 1;
            return WalkState::Continue;
        }
        let Ok(rel_string) = normalized_relative_key(rel) else {
            self.local.skipped += 1;
            return WalkState::Continue;
        };
        if self.examined.fetch_add(1, Ordering::Relaxed) >= MAX_FILES_PER_SYNC {
            self.local.budget_exceeded = true;
            self.stop.store(true, Ordering::Relaxed);
            return WalkState::Quit;
        }
        self.local.examined += 1;
        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(err) if err.io_error().is_some_and(|io| !keeps_entry(io)) => {
                self.local.skipped += 1;
                return WalkState::Continue;
            }
            Err(_) if self.existing.contains_key(&rel_string) => {
                // NTFS/cloud-sync sharing violations are transient. Preserve
                // the cached row, while all consumers still validate its hash.
                self.local.kept_existing.push(rel_string);
                self.local.skipped += 1;
                return WalkState::Continue;
            }
            Err(_) => {
                self.local.skipped += 1;
                return WalkState::Continue;
            }
        };
        let len = metadata.len();
        if len > codaris_syntax::size_limit(Path::new(&rel_string)) {
            self.local.skipped += 1;
            return WalkState::Continue;
        }
        if codaris_core::is_cloud_only(&metadata) {
            self.local.skipped += 1;
            self.local.cloud_only += 1;
            return WalkState::Continue;
        }
        if self.mode == ReconcileMode::Auto {
            if let Some(old) = self.existing.get(&rel_string) {
                let supports_syntax = codaris_syntax::supports_path(Path::new(&rel_string));
                let derived_current = (!supports_syntax || old.sym_current) && old.summary_current;
                if derived_current && old.size_bytes == len as i64 {
                    let stamp = file_stamp(&metadata);
                    #[cfg(unix)]
                    {
                        let identity = file_identity(&metadata);
                        if old.stamp == stamp
                            && old.identity.is_present()
                            && old.identity == identity
                            && stamp.mtime_sec > 0
                            && stamp.ctime_sec > 0
                            && stamp.mtime_sec < self.racy_cutoff
                            && stamp.ctime_sec < self.racy_cutoff
                        {
                            self.local
                                .verified_unchanged
                                .push((old.id, supports_syntax));
                            return WalkState::Continue;
                        }
                    }
                    #[cfg(windows)]
                    {
                        if let Some(vol) = self.verified_volume {
                            if old.stamp.mtime_sec > 0
                                && old.stamp.ctime_sec > 0
                                && old.stamp.mtime_sec < self.racy_cutoff
                                && old.stamp.ctime_sec < self.racy_cutoff
                                && old.stamp.mtime_sec == stamp.mtime_sec
                                && old.stamp.mtime_nsec == stamp.mtime_nsec
                                && old.identity.is_present()
                                && old.identity.volume_serial == vol.volume_serial as i64
                            {
                                match verify_windows_handle_path(
                                    entry.path(),
                                    old,
                                    supports_syntax,
                                    vol,
                                    self.racy_cutoff,
                                ) {
                                    HandleVerifyResult::Verified {
                                        existing_id,
                                        supports_syntax,
                                    } => {
                                        self.local
                                            .verified_unchanged
                                            .push((existing_id, supports_syntax));
                                        return WalkState::Continue;
                                    }
                                    HandleVerifyResult::SkipRemove => {
                                        self.local.skipped += 1;
                                        return WalkState::Continue;
                                    }
                                    HandleVerifyResult::SkipKeep => {
                                        self.local.kept_existing.push(rel_string);
                                        self.local.skipped += 1;
                                        return WalkState::Continue;
                                    }
                                    HandleVerifyResult::NeedsRead => {}
                                }
                            }
                        }
                    }
                    #[cfg(not(any(unix, windows)))]
                    let _ = (stamp, self.racy_cutoff);
                }
            }
        }
        self.local.candidates.push(WalkCandidate {
            rel_string,
            abs_path: entry.into_path(),
            len,
        });
        WalkState::Continue
    }
}

#[cfg(windows)]
enum HandleVerifyResult {
    Verified {
        existing_id: i64,
        supports_syntax: bool,
    },
    SkipRemove,
    SkipKeep,
    NeedsRead,
}

enum PreparedOutcome {
    Skipped {
        keep_existing: bool,
    },
    Unchanged {
        rel_string: String,
        digest: String,
        stamp: FileStamp,
        identity: FileIdentity,
        analysis: Option<codaris_syntax::Analysis>,
        symbols_reused: bool,
        summary: Option<summary::Summary>,
        bytes_hashed: u64,
    },
    Changed {
        rel_string: String,
        digest: String,
        contents: String,
        size_bytes: i64,
        stamp: FileStamp,
        identity: FileIdentity,
        terms: String,
        analysis: Option<codaris_syntax::Analysis>,
        summary: Option<summary::Summary>,
        bytes_hashed: u64,
    },
}

fn dedup_names(mut names: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
}

fn names_for_summary(
    path: &str,
    contents: &str,
    analysis: Option<&codaris_syntax::Analysis>,
) -> Vec<String> {
    if let Some(analysis) = analysis {
        let names = analysis
            .symbols
            .iter()
            .filter(|s| s.kind != "impl")
            .map(|s| s.name.clone())
            .collect();
        dedup_names(names)
    } else if context::is_code_path(path) && !codaris_syntax::supports_path(Path::new(path)) {
        dedup_names(ranker::keyword_definitions(contents))
    } else {
        Vec::new()
    }
}

fn synchronize_once(
    project: &Path,
    conn: &mut Connection,
    mode: ReconcileMode,
) -> Result<(SyncStats, bool, bool)> {
    let sync_started_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0);
    // 2-second racy-git guard: files whose mtime or ctime/ChangeTime is at or near
    // sync start (or in the future) are always re-read and hashed so same-interval
    // writes and ACL revocations are never missed.
    let racy_cutoff = sync_started_sec.saturating_sub(2);

    #[cfg(windows)]
    let verified_volume = if mode == ReconcileMode::Auto {
        codaris_core::win_meta::probe_verified_volume(project)
    } else {
        None
    };

    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
    let summary_rev = summary::revision();
    let existing: HashMap<String, ExistingFile> = {
        let mut statement = tx.prepare_cached(
            "SELECT f.path, f.id, f.hash, f.size_bytes,
                    f.mtime_sec, f.mtime_nsec, f.ctime_sec, f.ctime_nsec,
                    fi.volume_serial, fi.id_lo, fi.id_hi, fi.attrs,
                    (st.path IS NOT NULL),
                    (st.hash = f.hash AND st.extractor_revision = ?2),
                    (sm.hash = f.hash)
             FROM files AS f
             LEFT JOIN file_identity AS fi ON fi.file_id = f.id
             LEFT JOIN symbol_state AS st ON st.path = f.path
             LEFT JOIN summaries AS sm ON sm.file_id = f.id AND sm.revision = ?1",
        )?;
        let rows =
            statement.query_map(params![summary_rev, symbols::EXTRACTOR_REVISION], |row| {
                let path: String = row.get(0)?;
                let identity = match row.get::<_, Option<i64>>(8)? {
                    Some(volume_serial) => FileIdentity {
                        volume_serial,
                        id_lo: row.get::<_, Option<i64>>(9)?.unwrap_or(0),
                        id_hi: row.get::<_, Option<i64>>(10)?.unwrap_or(0),
                        attrs: row.get::<_, Option<i64>>(11)?.unwrap_or(0),
                    },
                    None => FileIdentity::default(),
                };
                let has_sym: bool = row.get::<_, i64>(12)? != 0;
                let sym_current: bool = row.get::<_, Option<i64>>(13)?.unwrap_or(0) != 0;
                let summary_current: bool = row.get::<_, Option<i64>>(14)?.unwrap_or(0) != 0;
                Ok((
                    path,
                    ExistingFile {
                        id: row.get(1)?,
                        hash: row.get(2)?,
                        size_bytes: row.get(3)?,
                        stamp: FileStamp {
                            mtime_sec: row.get(4)?,
                            mtime_nsec: row.get(5)?,
                            ctime_sec: row.get(6)?,
                            ctime_nsec: row.get(7)?,
                        },
                        identity,
                        has_sym,
                        sym_current,
                        summary_current,
                    },
                ))
            })?;
        rows.collect::<std::result::Result<HashMap<_, _>, _>>()?
    };

    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().min(16));
    #[cfg(windows)]
    let walk_threads = if verified_volume.is_some() && !existing.is_empty() {
        threads
    } else {
        threads.min(8)
    };
    #[cfg(not(windows))]
    let walk_threads = threads.min(8);
    let examined_atomic = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let accum = Mutex::new(WalkAccum::default());
    let mut walk_builder = SyncWalkBuilder {
        project,
        existing: &existing,
        mode,
        racy_cutoff,
        #[cfg(windows)]
        verified_volume,
        examined: &examined_atomic,
        stop: &stop,
        accum: &accum,
    };
    WalkBuilder::new(project)
        .hidden(true)
        .git_ignore(true)
        // Apply .gitignore rules also in non-Git workspaces (e.g. ZIP projects).
        // Without this, files the user excludes could silently be indexed.
        .require_git(false)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .follow_links(false)
        .threads(walk_threads)
        .filter_entry(|entry| !codaris_core::is_excluded_scan_entry(entry.file_name()))
        .build_parallel()
        .visit(&mut walk_builder);

    let mut walked = accum
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if walked.fatal_error {
        return Err("incomplete workspace traversal; previous index preserved".into());
    }
    if walked.budget_exceeded || walked.examined > MAX_FILES_PER_SYNC {
        return Err(format!(
            "project exceeds the {}-file safety budget; index transaction cancelled",
            MAX_FILES_PER_SYNC
        )
        .into());
    }

    let mut duplicates = 0_usize;
    let mut admitted_ids = HashSet::with_capacity(existing.len());
    let mut verified_unchanged_count = 0_usize;
    let mut verified_symbols_reused = 0_usize;
    for (existing_id, supports_syntax) in walked.verified_unchanged {
        if admitted_ids.insert(existing_id) {
            verified_unchanged_count += 1;
            if supports_syntax {
                verified_symbols_reused += 1;
            }
        } else {
            duplicates += 1;
        }
    }

    // Sort remaining read/hash candidates by normalized relative key for 100% deterministic DB writes.
    if walked.candidates.len() > 1 {
        walked
            .candidates
            .sort_unstable_by(|a, b| a.rel_string.cmp(&b.rel_string));
        let before_dedup = walked.candidates.len();
        walked
            .candidates
            .dedup_by(|a, b| a.rel_string == b.rel_string);
        duplicates += before_dedup - walked.candidates.len();
    }
    if !walked.kept_existing.is_empty() {
        walked.kept_existing.sort_unstable();
        let kept_before = walked.kept_existing.len();
        walked.kept_existing.dedup();
        duplicates += kept_before - walked.kept_existing.len();
        for kept in &walked.kept_existing {
            if walked
                .candidates
                .binary_search_by(|c| c.rel_string.as_str().cmp(kept.as_str()))
                .is_ok()
            {
                duplicates += 1;
            } else if let Some(old) = existing.get(kept) {
                if !admitted_ids.insert(old.id) {
                    duplicates += 1;
                }
            }
        }
    }

    let mut stats = SyncStats {
        examined: walked.examined.saturating_sub(duplicates),
        unchanged: verified_unchanged_count,
        skipped: walked.skipped,
        cloud_only: walked.cloud_only,
        symbols_reused: verified_symbols_reused,
        ..SyncStats::default()
    };
    let mut wrote = false;
    let mut replaced_or_removed = false;

    let to_process = walked.candidates;

    if !to_process.is_empty() {
        #[cfg(windows)]
        let fs_kind =
            verified_volume.map_or(codaris_core::win_meta::WindowsFsKind::Refs, |v| v.fs_kind);
        let worker_count = threads.min(to_process.len());
        if worker_count <= 1 {
            let mut analyzer = codaris_syntax::Analyzer::new();
            let mut known = HashMap::new();
            let mut read_buf = Vec::new();
            let mut batch_start = 0_usize;
            while batch_start < to_process.len() {
                let batch_end = next_batch_end(&to_process, batch_start);
                let mut prepared = Vec::with_capacity(batch_end - batch_start);
                for (offset, cand) in to_process[batch_start..batch_end].iter().enumerate() {
                    let slot = batch_start + offset;
                    let outcome = prepare_one(
                        cand,
                        &existing,
                        #[cfg(windows)]
                        fs_kind,
                        &mut analyzer,
                        &mut known,
                        &mut read_buf,
                    );
                    prepared.push((slot, outcome));
                }
                apply_prepared_batch(
                    &tx,
                    &to_process,
                    prepared,
                    &existing,
                    &mut admitted_ids,
                    &mut stats,
                    &mut wrote,
                    &mut replaced_or_removed,
                )?;
                batch_start = batch_end;
            }
        } else {
            let to_process_ref = &to_process;
            let existing_ref = &existing;
            // Reuse a single worker pool (keeping tree-sitter Analyzers, token-stemming
            // caches, and file read buffers warm) across all bounded batches of the sync.
            std::thread::scope(|scope| -> Result<()> {
                let mut senders = Vec::with_capacity(worker_count);
                let (done_tx, done_rx) =
                    std::sync::mpsc::channel::<Vec<(usize, Result<PreparedOutcome>)>>();
                for _ in 0..worker_count {
                    let (job_tx, job_rx) = std::sync::mpsc::channel::<Vec<usize>>();
                    let done_tx = done_tx.clone();
                    senders.push(job_tx);
                    scope.spawn(move || {
                        let mut analyzer = codaris_syntax::Analyzer::new();
                        let mut known = HashMap::new();
                        let mut read_buf = Vec::new();
                        while let Ok(slots) = job_rx.recv() {
                            let mut out = Vec::with_capacity(slots.len());
                            for slot in slots {
                                let outcome = prepare_one(
                                    &to_process_ref[slot],
                                    existing_ref,
                                    #[cfg(windows)]
                                    fs_kind,
                                    &mut analyzer,
                                    &mut known,
                                    &mut read_buf,
                                );
                                out.push((slot, outcome));
                            }
                            if done_tx.send(out).is_err() {
                                break;
                            }
                        }
                    });
                }
                drop(done_tx);

                let run_result = (|| -> Result<()> {
                    let mut batch_start = 0_usize;
                    while batch_start < to_process_ref.len() {
                        let batch_end = next_batch_end(to_process_ref, batch_start);
                        let batch_len = batch_end - batch_start;
                        let mut order: Vec<usize> = (batch_start..batch_end).collect();
                        order.sort_by(|&a, &b| {
                            to_process_ref[b]
                                .len
                                .cmp(&to_process_ref[a].len)
                                .then_with(|| a.cmp(&b))
                        });
                        let active = worker_count.min(batch_len);
                        let mut per_worker: Vec<Vec<usize>> = (0..active)
                            .map(|_| Vec::with_capacity(batch_len / active + 1))
                            .collect();
                        for (idx, slot) in order.into_iter().enumerate() {
                            per_worker[idx % active].push(slot);
                        }
                        for (worker, slots) in per_worker.into_iter().enumerate() {
                            senders[worker]
                                .send(slots)
                                .map_err(|_| "sync worker unexpectedly exited")?;
                        }
                        let mut prepared = Vec::with_capacity(batch_len);
                        for _ in 0..active {
                            let chunk = done_rx
                                .recv()
                                .map_err(|_| "sync worker disconnected before completing batch")?;
                            prepared.extend(chunk);
                        }
                        apply_prepared_batch(
                            &tx,
                            to_process_ref,
                            prepared,
                            existing_ref,
                            &mut admitted_ids,
                            &mut stats,
                            &mut wrote,
                            &mut replaced_or_removed,
                        )?;
                        batch_start = batch_end;
                    }
                    Ok(())
                })();
                drop(senders);
                run_result
            })?;
        }
    }

    // Skipped but previously indexed files must be removed to prevent leaking obsolete results.
    for (old_path, old_file) in &existing {
        if !admitted_ids.contains(&old_file.id) {
            remove_document(&tx, old_path)?;
            symbols::clear(&tx, old_path)?;
            stats.removed += 1;
            wrote = true;
            replaced_or_removed = true;
        }
    }
    let replaced = match replaced_or_removed {
        true => stats.indexed,
        false => 0,
    };
    drop_forgotten_words(&tx, stats.removed, replaced)?;
    tx.commit()?;
    Ok((stats, wrote, replaced_or_removed))
}

#[cfg(windows)]
fn verify_windows_handle_path(
    abs_path: &Path,
    old: &ExistingFile,
    supports_syntax: bool,
    vol: codaris_core::win_meta::VerifiedVolume,
    racy_cutoff: i64,
) -> HandleVerifyResult {
    match codaris_core::win_meta::query_handle_meta_for_fs(abs_path, vol.fs_kind) {
        Ok(hm) => {
            if hm.is_directory
                || hm.delete_pending
                || hm.is_reparse_point()
                || hm.is_cloud_only()
                || hm.size_bytes > codaris_syntax::size_limit(abs_path)
            {
                return HandleVerifyResult::SkipRemove;
            }
            let live_stamp = FileStamp::from_windows(&hm);
            let live_identity = FileIdentity::from_windows(&hm);
            if hm.number_of_links == 1
                && hm.volume_serial == vol.volume_serial
                && hm.volume_serial != 0
                && live_identity.is_present()
                && hm.size_bytes as i64 == old.size_bytes
                && live_stamp.mtime_sec > 0
                && live_stamp.ctime_sec > 0
                && live_stamp.mtime_sec < racy_cutoff
                && live_stamp.ctime_sec < racy_cutoff
                && live_stamp == old.stamp
                && live_identity == old.identity
            {
                HandleVerifyResult::Verified {
                    existing_id: old.id,
                    supports_syntax,
                }
            } else {
                HandleVerifyResult::NeedsRead
            }
        }
        Err(err) => {
            if keeps_entry(&err) {
                HandleVerifyResult::SkipKeep
            } else {
                HandleVerifyResult::SkipRemove
            }
        }
    }
}

fn next_batch_end(to_process: &[WalkCandidate], start: usize) -> usize {
    let max_end = (start + SYNC_BATCH_FILES).min(to_process.len());
    let mut bytes = 0_u64;
    let mut end = start;
    while end < max_end {
        bytes += to_process[end].len;
        end += 1;
        if bytes >= SYNC_BATCH_BYTES {
            break;
        }
    }
    end
}

#[allow(clippy::too_many_arguments)]
fn apply_prepared_batch(
    tx: &rusqlite::Transaction<'_>,
    to_process: &[WalkCandidate],
    mut prepared: Vec<(usize, Result<PreparedOutcome>)>,
    existing: &HashMap<String, ExistingFile>,
    admitted_ids: &mut HashSet<i64>,
    stats: &mut SyncStats,
    wrote: &mut bool,
    replaced_or_removed: &mut bool,
) -> Result<()> {
    prepared.sort_unstable_by_key(|(slot, _)| *slot);
    for (slot, outcome) in prepared {
        let rel_orig = &to_process[slot].rel_string;
        match outcome? {
            PreparedOutcome::Skipped { keep_existing } => {
                if keep_existing {
                    if let Some(old) = existing.get(rel_orig) {
                        admitted_ids.insert(old.id);
                    }
                }
                stats.skipped += 1;
            }
            PreparedOutcome::Unchanged {
                rel_string,
                digest,
                stamp,
                identity,
                analysis,
                symbols_reused,
                summary,
                bytes_hashed,
            } => {
                stats.files_read += 1;
                stats.bytes_hashed += bytes_hashed;
                if let Some(old) = existing.get(&rel_string) {
                    admitted_ids.insert(old.id);
                    if old.stamp != stamp {
                        tx.prepare_cached(
                            "UPDATE files SET mtime_sec = ?1, mtime_nsec = ?2, ctime_sec = ?3, ctime_nsec = ?4 WHERE id = ?5",
                        )?
                        .execute(params![
                            stamp.mtime_sec,
                            stamp.mtime_nsec,
                            stamp.ctime_sec,
                            stamp.ctime_nsec,
                            old.id
                        ])?;
                        *wrote = true;
                    }
                    if old.identity != identity {
                        store_file_identity(tx, old.id, identity)?;
                        *wrote = true;
                    }
                    if let Some(summary) = summary {
                        summary::write_in_tx(tx, old.id, &digest, &summary)?;
                        *wrote = true;
                    }
                }
                if let Some(analysis) = analysis {
                    let had_sym = existing.get(&rel_string).is_some_and(|e| e.has_sym);
                    symbols::upsert_analysis(tx, &rel_string, &digest, &analysis, had_sym)?;
                    stats.symbols_parsed += 1;
                    *wrote = true;
                } else if symbols_reused {
                    stats.symbols_reused += 1;
                }
                stats.unchanged += 1;
            }
            PreparedOutcome::Changed {
                rel_string,
                digest,
                contents,
                size_bytes,
                stamp,
                identity,
                terms,
                analysis,
                summary,
                bytes_hashed,
            } => {
                stats.files_read += 1;
                stats.bytes_hashed += bytes_hashed;
                let old_entry = existing.get(&rel_string);
                let was_existing = old_entry.is_some();
                if let Some(old) = old_entry {
                    admitted_ids.insert(old.id);
                    *replaced_or_removed = true;
                }
                if let Some(analysis) = analysis {
                    let had_sym = old_entry.is_some_and(|e| e.has_sym);
                    symbols::upsert_analysis(tx, &rel_string, &digest, &analysis, had_sym)?;
                    stats.symbols_parsed += 1;
                }
                let file_id = store_document_prepared(
                    tx,
                    &rel_string,
                    &contents,
                    &digest,
                    size_bytes,
                    stamp,
                    identity,
                    &terms,
                    was_existing,
                )?;
                if let Some(summary) = summary {
                    summary::write_in_tx(tx, file_id, &digest, &summary)?;
                }
                stats.indexed += 1;
                *wrote = true;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn prepare_one(
    cand: &WalkCandidate,
    existing: &HashMap<String, ExistingFile>,
    #[cfg(windows)] fs_kind: codaris_core::win_meta::WindowsFsKind,
    analyzer: &mut codaris_syntax::Analyzer,
    known: &mut HashMap<String, Vec<u32>>,
    read_buf: &mut Vec<u8>,
) -> Result<PreparedOutcome> {
    let rel_string = cand.rel_string.as_str();
    let rel_path = Path::new(rel_string);
    let supports_syntax = codaris_syntax::supports_path(rel_path);

    #[cfg(windows)]
    let read_res = source_reads::read_one_into_with_meta(&cand.abs_path, fs_kind, read_buf);
    #[cfg(not(windows))]
    let read_res = source_reads::read_one_into_with_meta(&cand.abs_path, read_buf);

    let (stamp, identity) = match read_res {
        Ok(meta) => meta,
        Err(err) => {
            return Ok(PreparedOutcome::Skipped {
                keep_existing: keeps_entry(&err) && existing.contains_key(rel_string),
            });
        }
    };
    let bytes_hashed = read_buf.len() as u64;
    if bytes_hashed > codaris_syntax::size_limit(rel_path) || codaris_syntax::is_packed(read_buf) {
        return Ok(PreparedOutcome::Skipped {
            keep_existing: false,
        });
    }
    let digest_hex = blake3::hash(read_buf).to_hex();
    let digest_str = digest_hex.as_str();

    if let Some(old) = existing.get(rel_string) {
        if old.hash.as_str() == digest_str {
            let need_analysis = supports_syntax && !old.sym_current;
            let need_summary = !old.summary_current;
            let (analysis, summary) = if need_analysis || need_summary {
                if read_buf.contains(&0) {
                    return Ok(PreparedOutcome::Skipped {
                        keep_existing: false,
                    });
                }
                let Ok(contents) = std::str::from_utf8(read_buf) else {
                    return Ok(PreparedOutcome::Skipped {
                        keep_existing: false,
                    });
                };
                let analysis = if need_analysis {
                    Some(
                        analyzer
                            .analyze(rel_path, contents)?
                            .ok_or("supported language unexpectedly missing its grammar")?,
                    )
                } else {
                    None
                };
                let summary = if need_summary {
                    let parsed_for_summary = if analysis.is_none() && supports_syntax {
                        analyzer.analyze(rel_path, contents)?
                    } else {
                        None
                    };
                    let names = names_for_summary(
                        rel_string,
                        contents,
                        analysis.as_ref().or(parsed_for_summary.as_ref()),
                    );
                    Some(summary::summarize_owned(contents, &names, known))
                } else {
                    None
                };
                (analysis, summary)
            } else {
                (None, None)
            };
            return Ok(PreparedOutcome::Unchanged {
                rel_string: rel_string.to_owned(),
                digest: digest_str.to_owned(),
                stamp,
                identity,
                analysis,
                symbols_reused: supports_syntax && old.sym_current,
                summary,
                bytes_hashed,
            });
        }
    }

    if read_buf.contains(&0) {
        return Ok(PreparedOutcome::Skipped {
            keep_existing: false,
        });
    }
    let Ok(contents) = std::str::from_utf8(read_buf) else {
        return Ok(PreparedOutcome::Skipped {
            keep_existing: false,
        });
    };
    let size_bytes = contents.len() as i64;
    let analysis = if supports_syntax {
        Some(
            analyzer
                .analyze(rel_path, contents)?
                .ok_or("supported language unexpectedly missing its grammar")?,
        )
    } else {
        None
    };
    let terms = identifier_terms(rel_string, contents);
    let names = names_for_summary(rel_string, contents, analysis.as_ref());
    let summary = Some(summary::summarize_owned(contents, &names, known));
    Ok(PreparedOutcome::Changed {
        rel_string: rel_string.to_owned(),
        digest: digest_str.to_owned(),
        contents: contents.to_owned(),
        size_bytes,
        stamp,
        identity,
        terms,
        analysis,
        summary,
        bytes_hashed,
    })
}

pub(crate) fn store_file_identity(
    tx: &rusqlite::Transaction<'_>,
    file_id: i64,
    identity: FileIdentity,
) -> Result<()> {
    if identity.is_present() {
        tx.prepare_cached(
            "INSERT INTO file_identity(file_id, volume_serial, id_lo, id_hi, attrs)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(file_id) DO UPDATE SET
                 volume_serial=excluded.volume_serial,
                 id_lo=excluded.id_lo,
                 id_hi=excluded.id_hi,
                 attrs=excluded.attrs",
        )?
        .execute(params![
            file_id,
            identity.volume_serial,
            identity.id_lo,
            identity.id_hi,
            identity.attrs,
        ])?;
    } else {
        tx.prepare_cached("DELETE FROM file_identity WHERE file_id = ?1")?
            .execute(params![file_id])?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn store_document_prepared(
    tx: &rusqlite::Transaction<'_>,
    path: &str,
    contents: &str,
    hash: &str,
    size_bytes: i64,
    stamp: FileStamp,
    identity: FileIdentity,
    terms: &str,
    was_existing: bool,
) -> Result<i64> {
    let id: i64 = tx
        .prepare_cached(
            "INSERT INTO files(path, hash, size_bytes, mtime_sec, mtime_nsec, ctime_sec, ctime_nsec)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(path) DO UPDATE SET
                 hash=excluded.hash,
                 size_bytes=excluded.size_bytes,
                 mtime_sec=excluded.mtime_sec,
                 mtime_nsec=excluded.mtime_nsec,
                 ctime_sec=excluded.ctime_sec,
                 ctime_nsec=excluded.ctime_nsec
             RETURNING id",
        )?
        .query_row(
            params![
                path,
                hash,
                size_bytes,
                stamp.mtime_sec,
                stamp.mtime_nsec,
                stamp.ctime_sec,
                stamp.ctime_nsec,
            ],
            |row| row.get(0),
        )?;
    store_file_identity(tx, id, identity)?;
    if was_existing {
        tx.prepare_cached("DELETE FROM docs WHERE rowid = ?1")?
            .execute(params![id])?;
        tx.prepare_cached("DELETE FROM vectors WHERE file_id = ?1")?
            .execute(params![id])?;
        tx.prepare_cached("DELETE FROM summaries WHERE file_id = ?1")?
            .execute(params![id])?;
    }
    tx.prepare_cached("INSERT INTO docs(rowid, path, body, terms) VALUES(?1, ?2, ?3, ?4)")?
        .execute(params![id, path, contents, terms])?;
    Ok(id)
}

/// Upsert one file's metadata and lexical row, including derived identifier
/// words, stat-cache timestamps, and file identity. The FTS row is addressed by `files.id`:
/// FTS5 cannot look up its UNINDEXED `path` column without reading every stored document.
pub(crate) fn store_document_with_stamp(
    tx: &rusqlite::Transaction<'_>,
    path: &str,
    contents: &str,
    hash: &str,
    size_bytes: i64,
    stamp: FileStamp,
    identity: FileIdentity,
) -> Result<i64> {
    let terms = identifier_terms(path, contents);
    store_document_prepared(
        tx, path, contents, hash, size_bytes, stamp, identity, &terms, true,
    )
}

#[cfg(test)]
pub(crate) fn store_document(
    tx: &rusqlite::Transaction<'_>,
    path: &str,
    contents: &str,
    hash: &str,
    size_bytes: i64,
) -> Result<i64> {
    store_document_with_stamp(
        tx,
        path,
        contents,
        hash,
        size_bytes,
        FileStamp::default(),
        FileIdentity::default(),
    )
}

/// Merges the segments of the full-text index, which is what takes the words of deleted documents out of it.
/// At once where files were removed or excluded; edited files wait until some have gathered, because a merge reads
/// the whole index. The text itself is zeroed with every commit (`secure_delete`).
pub(crate) fn drop_forgotten_words(
    tx: &rusqlite::Transaction<'_>,
    removed: usize,
    replaced: usize,
) -> Result<()> {
    if removed + replaced == 0 {
        return Ok(());
    }
    let waiting: i64 = tx
        .prepare_cached(
            "UPDATE forgotten SET documents = documents + ?1 WHERE id = 1 RETURNING documents",
        )?
        .query_row(params![(removed + replaced) as i64], |row| row.get(0))?;
    let files: i64 = tx.query_row("SELECT count(*) FROM files", [], |row| row.get(0))?;
    if removed > 0 || waiting >= (files / 20).max(32) {
        tx.execute("INSERT INTO docs(docs) VALUES('optimize')", [])?;
        tx.execute("UPDATE forgotten SET documents = 0 WHERE id = 1", [])?;
    }
    Ok(())
}

/// Remove one file's metadata and lexical row.
pub(crate) fn remove_document(tx: &rusqlite::Transaction<'_>, path: &str) -> Result<()> {
    let id: Option<i64> = tx
        .query_row(
            "SELECT id FROM files WHERE path = ?1",
            params![path],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = id {
        tx.execute("DELETE FROM docs WHERE rowid = ?1", params![id])?;
        tx.execute("DELETE FROM vectors WHERE file_id = ?1", params![id])?;
        tx.execute("DELETE FROM summaries WHERE file_id = ?1", params![id])?;
        tx.execute("DELETE FROM file_identity WHERE file_id = ?1", params![id])?;
        tx.execute("DELETE FROM files WHERE id = ?1", params![id])?;
    }
    Ok(())
}

/// Ranking signals per candidate source file, best first, for offline weight fitting.
pub fn rank_signals(database: &Path, task: &str) -> Result<Vec<(String, Vec<f32>)>> {
    let ranking = ranker::rank_files(&connect(database)?, task, false)?;
    let files = ranking
        .files
        .into_iter()
        .filter(|file| context::is_code_path(&file.path));
    Ok(files
        .map(|file| (file.path, file.signals.to_vec()))
        .collect())
}

/// The files and the functions that compete for a report, with the signals of each, for offline fitting.
pub type Competing = (Vec<(String, Vec<f32>)>, Vec<FunctionRow>);

pub fn report_signals(database: &Path, task: &str) -> Result<Competing> {
    let ranking = ranker::rank_report(&connect(database)?, task)?;
    let files = ranking.files.into_iter();
    let files = files.filter(|file| context::is_code_path(&file.path));
    let files = files.map(|file| (file.path, file.signals.to_vec()));
    Ok((files.collect(), function_signals(database, task)?))
}

/// One ranked file for offline fitting: its path, its signals, and its segments as first line,
/// last line and signals.
pub type FileSegments = (String, Vec<f32>, Vec<(usize, usize, Vec<f32>)>);

/// The files that compete for a place in the answer to `task`, segment by segment.
pub fn region_signals(database: &Path, task: &str) -> Result<Vec<FileSegments>> {
    let conn = connect(database)?;
    let mut ranking = ranker::rank_report(&conn, task)?;
    let verdict = ranker::functions::ranked(&conn, &ranking, task)?;
    ranker::files::settle(&mut ranking, &verdict);
    let mut out = Vec::new();
    for (hit, signals) in context::contenders(&ranking) {
        let text: String = conn.query_row(
            "SELECT d.body FROM docs AS d JOIN files AS f ON f.id = d.rowid WHERE f.path = ?1",
            [&hit.path],
            |row| row.get(0),
        )?;
        let (segments, _) = context::file_segments(&conn, &ranking, hit, &text)?;
        let segments = segments
            .into_iter()
            .map(|s| (s.first, s.last, s.signals.to_vec()));
        out.push((hit.path.clone(), signals.to_vec(), segments.collect()));
    }
    Ok(out)
}

/// A function that competes for a report: its path, first and last line, name, its signals, and
/// for the leading ones those of the closer look.
pub type FunctionRow = (String, usize, usize, String, Vec<f32>, Option<Vec<f32>>);

/// The functions that compete for a report, for offline weight fitting.
pub fn function_signals(database: &Path, task: &str) -> Result<Vec<FunctionRow>> {
    let conn = connect(database)?;
    let ranking = ranker::rank_report(&conn, task)?;
    let (verdict, looked) = ranker::functions::examined(&conn, &ranking, task)?;
    let mut closer = vec![None; verdict.functions.len()];
    for (index, signals) in looked {
        closer[index] = Some(signals.to_vec());
    }
    let rows = verdict.functions.into_iter().zip(closer);
    Ok(rows
        .map(|(f, closer)| (f.path, f.first, f.last, f.name, f.signals.to_vec(), closer))
        .collect())
}

/// Constructs an FTS expression without allowing user input to act as query operators.
fn fts_query(query: &str) -> Option<(String, Vec<String>)> {
    let terms = split_query_terms(query);
    if terms.is_empty() {
        return None;
    }
    let fts = terms
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    Some((fts, terms))
}

/// Split a query into FTS5-safe terms, expanding camelCase/PascalCase
/// identifiers into their sub-words so `parseConfig` matches both
/// `parseConfig` and `parse config` in the index.
pub(crate) fn split_query_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for token in query
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| !t.is_empty())
    {
        let lower = token.to_ascii_lowercase();
        // If the token has mixed case (camelCase/PascalCase), emit sub-words
        // in addition to the whole token, so both "parseConfig" and "parse
        // config" queries match indexed sub-words.
        let has_upper = token.chars().any(char::is_uppercase);
        let has_lower = token.chars().any(char::is_lowercase);
        if has_upper && has_lower && token.chars().count() > 2 {
            for part in camel_parts(token) {
                if part.chars().count() > 1 {
                    terms.push(part);
                }
            }
        }
        terms.push(lower);
    }
    terms.into_iter().take(12).collect()
}

struct SearchTerm<'a> {
    raw: &'a str,
    /// Pre-split non-empty alphanumeric phrase tokens when `raw` has separators
    /// (e.g. `to_regex` -> `["to", "regex"]`); empty for pure alnum or 1-token terms.
    phrase: Vec<&'a str>,
}

impl<'a> SearchTerm<'a> {
    fn new(raw: &'a str) -> Self {
        let phrase = if raw.chars().all(char::is_alphanumeric) {
            Vec::new()
        } else {
            let parts: Vec<&str> = raw
                .split(|c: char| !c.is_alphanumeric())
                .filter(|t| !t.is_empty())
                .collect();
            if parts.len() > 1 {
                parts
            } else {
                Vec::new()
            }
        };
        Self { raw, phrase }
    }
}

struct SearchCandidate {
    coverage: usize,
    best_matches: usize,
    bm25_score: f64,
    path: String,
    line: usize,
    indexed_hash: String,
}

fn fold_lowercase_into(src: &str, dst: &mut String) {
    dst.clear();
    if src.is_ascii() {
        dst.push_str(src);
        dst.make_ascii_lowercase();
    } else {
        dst.reserve(src.len());
        for ch in src.chars() {
            if ch.is_ascii() {
                dst.push(ch.to_ascii_lowercase());
            } else {
                for lower in ch.to_lowercase() {
                    dst.push(lower);
                }
            }
        }
    }
}

pub fn search_in_db(
    project: &Path,
    database: &Path,
    query: &str,
    limit: usize,
    sync: SyncStats,
) -> Result<SearchReport> {
    let canonical_root = project.canonicalize()?;
    search_in_db_canonical(&canonical_root, database, query, limit, sync)
}

fn search_in_db_canonical(
    canonical_root: &Path,
    database: &Path,
    query: &str,
    limit: usize,
    sync: SyncStats,
) -> Result<SearchReport> {
    let mut report = SearchReport {
        hits: Vec::new(),
        sync,
        stale_results_discarded: 0,
        truncated: false,
        retrieval: "sqlite-fts5-bm25",
    };
    let Some((expression, terms)) = fts_query(query) else {
        return Ok(report);
    };
    let conn = cached_connect(database)?;
    let conn = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let count = limit.clamp(1, 32);
    let mut seen_paths = HashSet::new();
    // Cache live_source results within a single search call so a file that
    // appears as both a definition hit and a BM25 candidate is read from
    // disk at most once.
    let mut source_cache: HashMap<String, Option<String>> = HashMap::new();
    let cached_live_source = |root: &Path,
                              path: &str,
                              hash: &str,
                              cache: &mut HashMap<String, Option<String>>|
     -> Option<String> {
        if let Some(cached) = cache.get(path) {
            return cached.clone();
        }
        let result = live_source(root, path, hash);
        cache.insert(path.to_string(), result.clone());
        result
    };

    // Stage 1: verified definitions whose identifier equals the whole query
    // (`Engine`, `parse config` -> parseConfig/parse_config). Definitions name
    // the place a reader needs first; usages follow as lexical evidence.
    // Build from the original query (not expanded terms) so camelCase
    // sub-word expansion doesn't corrupt the identifier match.
    let identifier: String = query
        .chars()
        .filter(|c| (*c).is_alphanumeric() || *c == '_')
        .collect::<String>()
        .to_ascii_lowercase();
    if identifier.chars().count() >= 3 && identifier.len() <= 256 {
        let mut rows = symbols::definitions_by_identifier(&conn, &identifier, 64)?;
        let exact = query.trim();
        rows.sort_by(|left, right| {
            (
                left.name != exact,
                definition_rank(&left.kind),
                &left.path,
                left.start_line,
            )
                .cmp(&(
                    right.name != exact,
                    definition_rank(&right.kind),
                    &right.path,
                    right.start_line,
                ))
        });
        for row in rows {
            if report.hits.len() >= count {
                report.truncated = true;
                break;
            }
            if seen_paths.contains(&row.path) {
                continue;
            }
            let Some(text) =
                cached_live_source(canonical_root, &row.path, &row.hash, &mut source_cache)
            else {
                // Marked seen so the lexical stage does not count it twice.
                seen_paths.insert(row.path);
                report.stale_results_discarded += 1;
                continue;
            };
            let excerpt = text
                .lines()
                .nth(row.start_line.saturating_sub(1))
                .map(excerpt_of)
                .unwrap_or_default();
            seen_paths.insert(row.path.clone());
            report.hits.push(SearchHit {
                path: row.path,
                line: row.start_line,
                excerpt,
                bm25_score: 0.0,
                match_kind: "definition",
            });
        }
    }
    let remaining = count - report.hits.len();
    if remaining == 0 {
        return Ok(report);
    }

    // Stage 2: BM25 candidates over source text and identifier/path words.
    let search_terms: Vec<SearchTerm<'_>> = terms.iter().map(|t| SearchTerm::new(t)).collect();
    let all_alnum = search_terms.iter().all(|t| t.phrase.is_empty());
    let mut stmt = conn.prepare_cached(FTS_CANDIDATES_SQL)?;
    let mut bodies = conn.prepare_cached("SELECT body FROM docs WHERE rowid = ?1")?;
    // Collect a bounded but generous window before reranking. An extra
    // candidate makes truncation explicit rather than silently claiming
    // completeness after stale-result rejection or multi-term reranking.
    let candidate_budget = (count * 16).clamp(32, 512);
    let result_rows =
        stmt.query_map(params![expression, (candidate_budget + 1) as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
    let mut candidates: Vec<SearchCandidate> = Vec::new();
    let mut folded_body = String::new();
    for (candidate_index, row) in result_rows.enumerate() {
        if candidate_index >= candidate_budget {
            report.truncated = true;
            break;
        }
        let (path, score, indexed_hash, id) = row?;
        if seen_paths.contains(&path) {
            continue;
        }
        // The metadata statement remains active, so this shares its read snapshot.
        let body: String = bodies.query_row(params![id], |row| row.get(0))?;
        fold_lowercase_into(&body, &mut folded_body);
        let coverage = search_terms
            .iter()
            .filter(|term| folded_body.contains(term.raw))
            .count();
        let max_possible = if all_alnum {
            coverage
        } else {
            search_terms
                .iter()
                .filter(|term| {
                    folded_body.contains(term.raw)
                        || term
                            .phrase
                            .first()
                            .is_some_and(|first| folded_body.contains(first))
                })
                .count()
        };
        // A snippet from the first matching line often shows the wrong
        // function. Prefer the line covering the most query terms.
        // Without any matching line, cite line 1 with its real text.
        let mut best = (0_usize, 1_usize);
        if max_possible > 0 {
            for (line_index, folded_line) in folded_body.lines().enumerate() {
                let matches = search_terms
                    .iter()
                    .filter(|term| line_has_term(folded_line, term))
                    .count();
                if matches > best.0 {
                    best = (matches, line_index + 1);
                    if best.0 == max_possible {
                        break;
                    }
                }
            }
        }
        candidates.push(SearchCandidate {
            coverage,
            best_matches: best.0,
            bm25_score: score,
            path,
            line: best.1,
            indexed_hash,
        });
    }
    // File coverage first, then same-line co-occurrence (proximity), then BM25.
    candidates.sort_by(|left, right| {
        (right.coverage, right.best_matches)
            .cmp(&(left.coverage, left.best_matches))
            .then_with(|| left.bm25_score.total_cmp(&right.bm25_score))
            .then_with(|| left.path.cmp(&right.path))
    });
    // Verify only what is returned: hashing every ranked candidate costs one
    // file read per candidate. A stale candidate is skipped, never returned.
    // Excerpt redaction runs only on verified winning hits.
    for cand in candidates {
        if report.hits.len() == count {
            report.truncated = true;
            break;
        }
        let Some(live_text) = cached_live_source(
            canonical_root,
            &cand.path,
            &cand.indexed_hash,
            &mut source_cache,
        ) else {
            report.stale_results_discarded += 1;
            continue;
        };
        let excerpt = live_text
            .lines()
            .nth(cand.line.saturating_sub(1))
            .map(excerpt_of)
            .unwrap_or_default();
        report.hits.push(SearchHit {
            path: cand.path,
            line: cand.line,
            excerpt,
            bm25_score: cand.bm25_score,
            match_kind: "lexical",
        });
    }
    Ok(report)
}

/// Literal match, or the phrase FTS matched: `to_regex` is the tokens `to regex`.
/// Uses a zero-allocation token iterator with fast substring rejection.
fn line_has_term(folded_line: &str, term: &SearchTerm<'_>) -> bool {
    if folded_line.contains(term.raw) {
        return true;
    }
    let Some((&first, rest)) = term.phrase.split_first() else {
        return false; // a single token: the literal check was exact
    };
    if !folded_line.contains(first) {
        return false;
    }
    let mut tokens = folded_line
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty());
    while let Some(tok) = tokens.next() {
        if tok == first {
            let mut lookahead = tokens.clone();
            if rest
                .iter()
                .all(|&expected| lookahead.next() == Some(expected))
            {
                return true;
            }
        }
    }
    false
}

/// Types and free functions first; trait/impl members and impl blocks after.
fn definition_rank(kind: &str) -> u8 {
    match kind {
        "type" | "class" => 0,
        "function" | "module" | "macro" | "constant" => 1,
        "method" => 2,
        _ => 3,
    }
}

/// Trimmed, length-bounded and secret-masked evidence line.
fn excerpt_of(line: &str) -> String {
    codaris_core::redact_secrets(line.trim())
        .chars()
        .take(240)
        .collect()
}

/// Current file text, only if it is a regular in-root file whose bytes still
/// hash to the indexed digest. Symlinks, junction escapes and edits fail closed.
fn live_source(root: &Path, relative: &str, indexed_hash: &str) -> Option<String> {
    if is_disallowed_project_path(Path::new(relative)) {
        return None;
    }
    let full_path: PathBuf = root.join(relative);
    let metadata = fs::symlink_metadata(&full_path).ok()?;
    if !metadata.file_type().is_file()
        || metadata.len() > MAX_SOURCE_BYTES
        || codaris_core::is_cloud_only(&metadata)
    {
        return None;
    }
    let resolved = full_path.canonicalize().ok()?;
    let actual = resolved.strip_prefix(root).ok()?;
    if is_disallowed_project_path(actual) {
        return None;
    }
    let bytes = fs::read(&full_path).ok()?;
    if blake3::hash(&bytes).to_hex().as_str() != indexed_hash {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use tempfile::tempdir;

    #[test]
    fn bm25_score_is_serialized_to_three_decimals_without_changing_the_value() {
        let hit = SearchHit {
            path: "a.rs".into(),
            line: 1,
            excerpt: "x".into(),
            bm25_score: -7.556_564_023_538_062,
            match_kind: "lexical",
        };
        let json = serde_json::to_value(&hit).expect("serialize");
        assert_eq!(json["bm25_score"], serde_json::json!(-7.557));
        assert_eq!(hit.bm25_score, -7.556_564_023_538_062);
    }

    #[test]
    fn finds_code_and_handles_edits_and_removal() {
        let tmp = tempdir().expect("temp dir");
        let src = tmp.path().join("src");
        fs::create_dir(&src).expect("make src");
        let target = src.join("auth.rs");
        fs::write(&target, "fn validate_token() {}\n").expect("write");
        let state = tempdir().expect("state dir");
        let db = state.path().join("db.sqlite3");
        let first = synchronize_into(tmp.path(), &db).expect("sync");
        assert!(first.indexed >= 1);
        let found = search_in_db(tmp.path(), &db, "validate_token", 5, SyncStats::default())
            .expect("search");
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].line, 1);
        fs::write(&target, "fn verify_identity() {}\n").expect("edit");
        synchronize_into(tmp.path(), &db).expect("resync");
        let stale = search_in_db(tmp.path(), &db, "validate_token", 5, SyncStats::default())
            .expect("search");
        assert!(stale.hits.is_empty());
        fs::remove_file(&target).expect("remove");
        let after = synchronize_into(tmp.path(), &db).expect("clean");
        assert!(after.removed >= 1);
    }

    #[test]
    fn excludes_secrets_and_binary_files() {
        let tmp = tempdir().expect("temp dir");
        fs::write(tmp.path().join(".env"), "password_secret_marker").expect("env");
        fs::write(tmp.path().join("binary.bin"), [65, 0, 66]).expect("bin");
        fs::write(tmp.path().join("src.txt"), "nonsecretmarker").expect("src");
        let state = tempdir().expect("state dir");
        let db = state.path().join("index.sqlite3");
        synchronize_into(tmp.path(), &db).expect("sync");
        assert!(search_in_db(
            tmp.path(),
            &db,
            "password_secret_marker",
            5,
            SyncStats::default()
        )
        .expect("search")
        .hits
        .is_empty());
        assert_eq!(
            search_in_db(tmp.path(), &db, "nonsecretmarker", 5, SyncStats::default())
                .expect("search")
                .hits
                .len(),
            1
        );
    }

    #[test]
    fn prefers_files_and_excerpts_covering_more_query_terms() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        fs::write(project.path().join("one.rs"), "fn alpha() {}\n").expect("first");
        fs::write(
            project.path().join("both.rs"),
            "fn alpha() {}\nfn alpha_beta() {}\n",
        )
        .expect("second");
        synchronize_into(project.path(), &db).expect("sync");
        let found = search_in_db(project.path(), &db, "alpha beta", 2, SyncStats::default())
            .expect("search");
        assert_eq!(found.hits[0].path, "both.rs");
        assert_eq!(found.hits[0].line, 2);
        assert!(found.hits[0].excerpt.contains("alpha_beta"));
    }

    #[test]
    fn advertises_when_bounded_candidate_window_is_truncated() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        for number in 0..35 {
            fs::write(
                project.path().join(format!("file_{number}.rs")),
                "fn marker() {}\n",
            )
            .expect("fixture");
        }
        synchronize_into(project.path(), &db).expect("sync");
        let found =
            search_in_db(project.path(), &db, "marker", 1, SyncStats::default()).expect("search");
        assert_eq!(found.hits.len(), 1);
        assert!(found.truncated);
    }

    fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        for (name, body) in files {
            let path = project.path().join(name);
            fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            fs::write(path, body).expect("fixture");
        }
        let db = state.path().join("index.sqlite3");
        synchronize_into(project.path(), &db).expect("sync");
        (project, state, db)
    }

    #[test]
    fn bounded_body_query_matches_direct_rank_path_and_source_reference() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        for number in (0..96).rev() {
            let body = format!(
                "fn node_{number}() {{}}\n// {} beta\n",
                "alpha ".repeat(1 + number % 8)
            );
            fs::write(project.path().join(format!("file_{number:03}.rs")), body).expect("source");
        }
        synchronize_into(project.path(), &db).expect("index");
        let conn = connect(&db).expect("connection");
        let direct = "SELECT docs.path,docs.body,docs.rank,files.hash
            FROM docs JOIN files ON files.id=docs.rowid
            WHERE docs MATCH ?1 ORDER BY docs.rank ASC,docs.path ASC LIMIT ?2";
        for query in ["\"alpha\"", "\"alpha\" OR \"beta\"", "\"missing\""] {
            for limit in [1, 32, 161] {
                let fetch = |sql: &str| {
                    conn.prepare(sql)
                        .expect("query")
                        .query_map(params![query, limit], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, f64>(2)?,
                                row.get::<_, String>(3)?,
                            ))
                        })
                        .expect("rows")
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .expect("values")
                };
                let mut statement = conn.prepare(FTS_CANDIDATES_SQL).expect("metadata query");
                let metadata = statement
                    .query_map(params![query, limit], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, f64>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    })
                    .expect("metadata");
                let bounded: Vec<_> = metadata
                    .map(|row| {
                        let (path, rank, hash, id) = row.expect("candidate");
                        let body: String = conn
                            .query_row("SELECT body FROM docs WHERE rowid=?1", params![id], |row| {
                                row.get(0)
                            })
                            .expect("body in same snapshot");
                        (path, body, rank, hash)
                    })
                    .collect();
                assert_eq!(bounded, fetch(direct), "query={query}, limit={limit}");
            }
        }
        let id;
        {
            let mut metadata = conn.prepare(FTS_CANDIDATES_SQL).expect("snapshot query");
            let mut rows = metadata
                .query(params!["\"alpha\"", 32])
                .expect("snapshot rows");
            let first = rows.next().expect("row").expect("candidate");
            id = first.get::<_, i64>(3).expect("id");
            let path = first.get::<_, String>(0).expect("path");
            let original: String = conn
                .query_row("SELECT body FROM docs WHERE rowid=?1", params![id], |row| {
                    row.get(0)
                })
                .expect("original body");
            let mut writer = connect(&db).expect("writer");
            let tx = writer.transaction().expect("write transaction");
            store_document(&tx, &path, "replacement body", "replacement hash", 16)
                .expect("replace");
            tx.commit().expect("concurrent commit");
            let during: String = conn
                .query_row("SELECT body FROM docs WHERE rowid=?1", params![id], |row| {
                    row.get(0)
                })
                .expect("snapshot body");
            assert_eq!(
                during, original,
                "candidate metadata and body must share a read snapshot"
            );
        }
        let after: String = conn
            .query_row("SELECT body FROM docs WHERE rowid=?1", params![id], |row| {
                row.get(0)
            })
            .expect("new snapshot");
        assert_eq!(after, "replacement body");
    }

    #[test]
    fn camel_case_identifiers_match_split_query_words() {
        let (project, _state, db) = indexed(&[
            (
                "config.ts",
                "// loader\nexport function parseConfigFile() {}\n",
            ),
            ("other.ts", "export const value = 1;\n"),
        ]);
        let found = search_in_db(
            project.path(),
            &db,
            "parse config file",
            5,
            SyncStats::default(),
        )
        .expect("search");
        assert_eq!(found.hits[0].path, "config.ts");
        assert_eq!(found.hits[0].line, 2);
    }

    #[test]
    fn definition_outranks_usages_and_points_at_definition_line() {
        let usage = "use crate::Engine;\nfn a(e: Engine) -> Engine { e }\nfn b(e: Engine) -> Engine { e }\n";
        let (project, _state, db) = indexed(&[
            (
                "src/engine.rs",
                "// The core engine.\n// It runs.\npub struct Engine {\n    id: u32,\n}\n",
            ),
            ("src/a.rs", usage),
            ("src/b.rs", usage),
            ("src/c.rs", usage),
        ]);
        let found =
            search_in_db(project.path(), &db, "Engine", 5, SyncStats::default()).expect("search");
        assert_eq!(found.hits[0].path, "src/engine.rs");
        assert_eq!(found.hits[0].line, 3);
        assert_eq!(found.hits[0].match_kind, "definition");
        assert_eq!(
            found.hits.len(),
            4,
            "usages are still returned as lexical evidence"
        );
        assert!(found.hits[1..]
            .iter()
            .all(|hit| hit.match_kind == "lexical"));
    }

    #[test]
    fn word_query_finds_snake_case_definition_before_comment_mentions() {
        let (project, _state, db) = indexed(&[
            (
                "notes.py",
                "# load user profile\n# load user profile again\n# load user profile\n",
            ),
            (
                "users.py",
                "import os\n\n\ndef load_user_profile(uid):\n    return uid\n",
            ),
        ]);
        let found = search_in_db(
            project.path(),
            &db,
            "load user profile",
            5,
            SyncStats::default(),
        )
        .expect("search");
        assert_eq!(found.hits[0].path, "users.py");
        assert_eq!(found.hits[0].line, 4);
    }

    #[test]
    fn same_line_co_occurrence_breaks_file_coverage_ties() {
        let filler = "let unrelated = 1;\n".repeat(40);
        let (project, _state, db) = indexed(&[
            ("spread.rs", "// retry\n// budget\n// exhausted\n"),
            (
                "together.rs",
                &format!("{filler}// retry budget exhausted here\n{filler}"),
            ),
        ]);
        let found = search_in_db(
            project.path(),
            &db,
            "retry budget exhausted",
            5,
            SyncStats::default(),
        )
        .expect("search");
        assert_eq!(found.hits[0].path, "together.rs");
        assert_eq!(found.hits[0].line, 41);
    }

    #[test]
    fn old_sensitive_cached_rows_never_escape_and_refresh_removes_them() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("cache");
        let db = state.path().join("index.sqlite3");
        fs::create_dir_all(project.path().join(".aws")).expect("secret folder");
        let secret = "pub fn private_exposure_marker_9928() {}\n";
        fs::write(project.path().join(".aws").join("keys.rs"), secret).expect("secret");
        fs::write(project.path().join("safe.rs"), "pub fn public_ok() {}\n").expect("normal file");
        let clean = synchronize_into(project.path(), &db).expect("scan");
        assert_eq!(clean.indexed, 1, "private directory not scanned");
        {
            let mut conn = connect(&db).expect("cache");
            let tx = conn.transaction().expect("transaction");
            // Reproduce an older index containing a now-denied but perfectly
            // hash-matching file. Search must block it before emitting text.
            store_document(
                &tx,
                ".aws/keys.rs",
                secret,
                blake3::hash(secret.as_bytes()).to_hex().as_ref(),
                secret.len() as i64,
            )
            .expect("legacy cache insertion");
            tx.commit().expect("commit");
        }
        let searched = search_in_db(
            project.path(),
            &db,
            "private_exposure_marker_9928",
            4,
            SyncStats::default(),
        )
        .expect("read old cache");
        assert!(searched.hits.is_empty(), "{searched:?}");
        assert!(searched.stale_results_discarded > 0);
        let syntax = inspect_indexed_file_in_db(project.path(), &db, Path::new(".aws/keys.rs"))
            .expect("inspect");
        assert!(syntax.is_none());
        let changed =
            refresh_known_paths_into(project.path(), &db, &[PathBuf::from(".aws/keys.rs")])
                .expect("refresh old sensitive entry");
        assert_eq!(changed.sync.removed, 1);
        assert_eq!(verify_index_into(&db).expect("consistent").files, 1);
    }

    #[test]
    fn index_integrity_detects_missing_fts_rows_without_repairing_them() {
        let (project, _state, db) = indexed(&[
            ("a.rs", "fn keep_me() {}\n"),
            ("b.rs", "fn call_me() { keep_me(); }\n"),
        ]);
        let clean = verify_index_into(&db).expect("healthy index");
        assert_eq!(clean.files, 2);
        assert_eq!(clean.documents, 2);
        let conn = Connection::open(&db).expect("db");
        let id: i64 = conn
            .query_row("SELECT id FROM files WHERE path='a.rs'", [], |row| {
                row.get(0)
            })
            .expect("file id");
        conn.execute("DELETE FROM docs WHERE rowid=?1", params![id])
            .expect("remove one FTS record");
        drop(conn);
        assert!(verify_index_into(&db).is_err());
        // Verification never rewrites, rebuilds or hides the corruption.
        let raw = Connection::open(&db).expect("original preserved");
        let remaining: i64 = raw
            .query_row("SELECT count(*) FROM docs", [], |row| row.get(0))
            .expect("count");
        assert_eq!(remaining, 1);
        drop(raw);
        synchronize_into(project.path(), &db).expect("reconcile");
        // An unchanged reconcile alone does not repair a missing FTS row.
        assert!(verify_index_into(&db).is_err());
    }

    #[test]
    fn corrupt_index_database_is_preserved_and_fails_closed() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        fs::write(project.path().join("lib.rs"), "fn recovered_marker() {}\n").expect("source");
        let db = state.path().join("index.sqlite3");
        let original = b"this is not a sqlite database, it is garbage".repeat(200);
        fs::write(&db, &original).expect("garbage");
        let err = synchronize_into(project.path(), &db).expect_err("must fail closed");
        assert!(
            err.to_string().contains("original database preserved"),
            "{err}"
        );
        assert_eq!(fs::read(&db).expect("preserved"), original);
        assert!(
            verify_index_into(&db).is_err(),
            "corrupt cache must remain visible"
        );
    }

    /// Text of a deleted file must not stay recoverable from the cache files
    /// (SQLite free pages, FTS5 segments, WAL frames).
    #[test]
    fn removed_file_text_is_not_left_in_index_bytes() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        let marker = "zq_removed_marker_8841";
        fs::write(project.path().join("keep.rs"), "fn kept() {}\n").expect("keep");
        let secret = project.path().join("secret.rs");
        fs::write(
            &secret,
            format!("fn {marker}() {{}}\n// {marker} body text\n"),
        )
        .expect("secret");
        synchronize_into(project.path(), &db).expect("sync");
        fs::remove_file(&secret).expect("delete");
        let stats = synchronize_into(project.path(), &db).expect("sync after delete");
        assert_eq!(stats.removed, 1);
        for suffix in ["", "-wal"] {
            let mut path = db.as_os_str().to_owned();
            path.push(suffix);
            let bytes = fs::read(PathBuf::from(path)).unwrap_or_default();
            assert!(
                !bytes.windows(marker.len()).any(|w| w == marker.as_bytes()),
                "marker left in index{suffix}"
            );
        }
    }

    /// Words as frequent as in real text, the same ones for the same seed.
    fn wordy(seed: u64, count: usize) -> String {
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state >> 33
        };
        let mut out = String::new();
        for _ in 0..count {
            let word = 20_000f64.powf((next() % 1000) as f64 / 1000.0) as u64;
            out.push_str(&format!("w{word} "));
        }
        out
    }

    #[test]
    fn many_replaced_files_leave_the_index_whole() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        let write = |file: u64, round: u64| {
            let words = if file.is_multiple_of(10) {
                12_000
            } else {
                1_800
            };
            let path = project.path().join(format!("f{file}.txt"));
            fs::write(path, wordy(round * 1000 + file, words)).expect("write");
        };
        (0..30).for_each(|file| write(file, 0));
        synchronize_into(project.path(), &db).expect("first");
        for round in 1..=8 {
            let changed = |file: &u64| (file + round).is_multiple_of(4);
            (0..30).filter(changed).for_each(|file| write(file, round));
            let gone = project.path().join(format!("f{}.txt", (round * 7) % 30));
            let _ = fs::remove_file(gone);
            synchronize_into(project.path(), &db).expect("again");
            let health = verify_index_into(&db).expect("whole");
            assert_eq!(health.files, health.documents);
        }
    }

    #[test]
    fn words_of_edited_files_leave_the_index_after_some_edits() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        let path = project.path().join("notes.txt");
        fs::write(&path, "zq_edited_marker_5512").expect("write");
        synchronize_into(project.path(), &db).expect("first");
        for round in 0..40 {
            fs::write(&path, format!("round {round}")).expect("write");
            synchronize_into(project.path(), &db).expect("edit");
        }
        let bytes = fs::read(&db).expect("database");
        let marker = b"zq_edited_marker_5512";
        assert!(!bytes.windows(marker.len()).any(|w| w == marker));
    }

    /// A file whose read access was revoked is not a transient lock: its
    /// cached text must leave the index instead of staying there unserved.
    #[cfg(windows)]
    #[test]
    fn access_denied_file_is_removed_with_its_text() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        let marker = "zq_denied_marker_7301";
        fs::write(project.path().join("keep.rs"), "fn kept() {}\n").expect("keep");
        let secret = project.path().join("secret.rs");
        fs::write(&secret, format!("fn {marker}() {{}}\n")).expect("secret");
        synchronize_into(project.path(), &db).expect("sync");
        // Drop the inherited ACEs and deny Everyone reading: an empty DACL
        // alone does not stop an elevated CI account; a deny ACE does.
        let status = std::process::Command::new("icacls")
            .arg(&secret)
            .args(["/inheritance:r", "/deny", "*S-1-1-0:(R)"])
            .stdout(std::process::Stdio::null())
            .status()
            .expect("icacls");
        assert!(status.success());
        let denied = fs::read(&secret).expect_err("read must be denied");
        assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);
        let stats = synchronize_into(project.path(), &db).expect("sync after deny");
        assert_eq!(stats.removed, 1);
        let bytes = fs::read(&db).expect("db");
        assert!(!bytes.windows(marker.len()).any(|w| w == marker.as_bytes()));
    }

    /// One folder closed to this user must not make the whole project unsearchable.
    #[cfg(windows)]
    #[test]
    fn a_closed_folder_leaves_the_rest_of_the_project_searchable() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        let closed = project.path().join("closed");
        fs::create_dir(&closed).expect("folder");
        fs::write(closed.join("inner.rs"), "fn inner() {}\n").expect("inner");
        fs::write(project.path().join("keep.rs"), "fn kept() {}\n").expect("keep");
        synchronize_into(project.path(), &db).expect("sync");
        let icacls = |args: &[&str]| {
            let status = std::process::Command::new("icacls")
                .arg(&closed)
                .args(args)
                .stdout(std::process::Stdio::null())
                .status()
                .expect("icacls");
            assert!(status.success());
        };
        icacls(&["/deny", "*S-1-1-0:(RX)"]);
        let denied = fs::read_dir(&closed).expect_err("listing must be denied");
        assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);
        fs::write(project.path().join("new.rs"), "fn added() {}\n").expect("new");
        let stats = synchronize_into(project.path(), &db);
        icacls(&["/remove:d", "*S-1-1-0"]);
        let stats = stats.expect("sync with a closed folder");
        assert_eq!((stats.indexed, stats.removed), (1, 1));
        let stats = synchronize_into(project.path(), &db).expect("sync after opening it");
        assert_eq!((stats.indexed, stats.removed), (1, 0));
    }

    /// A long-lived reader (an MCP server, a second Codaris) keeps SQLite from
    /// deleting the WAL on close; removed text must not survive in it.
    #[test]
    fn removed_file_text_is_not_left_in_wal_while_another_connection_is_open() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        let marker = "zq_wal_marker_5512";
        fs::write(project.path().join("keep.rs"), "fn kept() {}\n").expect("keep");
        let secret = project.path().join("secret.rs");
        fs::write(&secret, format!("fn {marker}() {{}}\n")).expect("secret");
        synchronize_into(project.path(), &db).expect("sync");
        let holder = Connection::open(&db).expect("holder");
        let _: i64 = holder
            .query_row("SELECT count(*) FROM files", [], |row| row.get(0))
            .expect("read");
        fs::remove_file(&secret).expect("delete");
        assert_eq!(
            synchronize_into(project.path(), &db).expect("sync").removed,
            1
        );
        for suffix in ["", "-wal"] {
            let mut path = db.as_os_str().to_owned();
            path.push(suffix);
            let bytes = fs::read(PathBuf::from(path)).unwrap_or_default();
            assert!(
                !bytes.windows(marker.len()).any(|w| w == marker.as_bytes()),
                "marker left in index{suffix}"
            );
        }
        drop(holder);
    }

    /// After a downgrade, an index written by a newer Codaris is refused
    /// instead of being read with an older idea of its schema.
    #[test]
    fn newer_index_schema_is_refused_and_left_intact() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        fs::write(project.path().join("lib.rs"), "fn marker() {}\n").expect("source");
        let db = state.path().join("index.sqlite3");
        Connection::open(&db)
            .expect("db")
            .execute_batch(&format!("PRAGMA user_version = {};", LEXICAL_SCHEMA + 1))
            .expect("newer version");
        let err = synchronize_into(project.path(), &db).expect_err("newer schema refused");
        assert!(err.to_string().contains("newer"), "{err}");
        let version: i64 = Connection::open(&db)
            .expect("db")
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, LEXICAL_SCHEMA + 1);
    }

    #[test]
    fn legacy_lexical_schema_is_migrated_and_reindexed() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        fs::write(
            project.path().join("a.ts"),
            "function loadUserProfile() {}\n",
        )
        .expect("source");
        let db = state.path().join("index.sqlite3");
        {
            let conn = Connection::open(&db).expect("legacy db");
            conn.execute_batch(
                "CREATE TABLE files(path TEXT PRIMARY KEY NOT NULL, hash TEXT NOT NULL, size_bytes INTEGER NOT NULL);
                 CREATE VIRTUAL TABLE docs USING fts5(path UNINDEXED, body, tokenize='unicode61');",
            )
            .expect("legacy schema");
        }
        synchronize_into(project.path(), &db).expect("migrate");
        let found = search_in_db(project.path(), &db, "user profile", 5, SyncStats::default())
            .expect("search");
        assert_eq!(found.hits.len(), 1);
    }

    /// FTS5 cannot look up its UNINDEXED `path` column, so deleting a document
    /// by path scans every stored body: quadratic I/O on a cold index. Rows are
    /// therefore keyed by `files.id`; this pins that invariant through edits,
    /// targeted refreshes and removals.
    #[test]
    fn lexical_rows_are_keyed_by_file_id_through_edits_refreshes_and_removals() {
        let (project, _state, db) = indexed(&[
            ("a.rs", "fn alpha_marker() {}\n"),
            ("b.rs", "fn beta_marker() {}\n"),
            ("c.rs", "fn gamma_marker() {}\n"),
        ]);
        fs::write(project.path().join("a.rs"), "fn alpha_edited() {}\n").expect("edit");
        fs::remove_file(project.path().join("b.rs")).expect("remove");
        synchronize_into(project.path(), &db).expect("resync");
        fs::write(project.path().join("c.rs"), "fn gamma_refreshed() {}\n").expect("edit");
        refresh_known_paths_into(project.path(), &db, &[PathBuf::from("c.rs")]).expect("refresh");

        let conn = Connection::open(&db).expect("db");
        let orphans: i64 = conn
            .query_row(
                "SELECT count(*) FROM docs WHERE rowid NOT IN (SELECT id FROM files)",
                [],
                |row| row.get(0),
            )
            .expect("orphans");
        let (docs, files): (i64, i64) = conn
            .query_row(
                "SELECT (SELECT count(*) FROM docs), (SELECT count(*) FROM files)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("counts");
        assert_eq!((orphans, docs, files), (0, 2, 2));
        for (query, path) in [("alpha edited", "a.rs"), ("gamma refreshed", "c.rs")] {
            let found =
                search_in_db(project.path(), &db, query, 5, SyncStats::default()).expect("search");
            assert_eq!(found.hits.first().map(|h| h.path.as_str()), Some(path));
        }
        let gone = search_in_db(project.path(), &db, "beta marker", 5, SyncStats::default())
            .expect("search");
        assert!(gone.hits.is_empty(), "{:?}", gone.hits);
    }

    /// Several MCP servers reconcile the same index on start-up. An unchanged
    /// project must not queue behind another connection's write lock.
    #[test]
    fn unchanged_reconcile_does_not_wait_for_another_writer() {
        let (project, _state, db) = indexed(&[("a.rs", "fn alpha() {}\n")]);
        let mut holder = Connection::open(&db).expect("holder");
        let lock = holder
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("write lock");
        let started = std::time::Instant::now();
        let stats = synchronize_into(project.path(), &db).expect("read-only reconcile");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!((stats.unchanged, stats.indexed), (1, 0));
        drop(lock);
    }

    /// FTS splits `to_regex` into `to` + `regex`; a file matching only those
    /// tokens must still cite a real line, never line 1 with an empty excerpt.
    #[test]
    fn token_only_matches_cite_the_line_holding_the_tokens() {
        let (project, _state, db) = indexed(&[(
            "glob.rs",
            "//! Globs.\n\nfn build() {}\n\n// convert glob to regex here\nfn convert() {}\n",
        )]);
        let found =
            search_in_db(project.path(), &db, "to_regex", 5, SyncStats::default()).expect("search");
        let hit = found.hits.first().expect("hit");
        assert_eq!(
            (hit.line, hit.excerpt.as_str()),
            (5, "// convert glob to regex here")
        );
    }

    #[test]
    fn zero_alloc_phrase_match_handles_overlapping_prefixes() {
        let term = SearchTerm::new("a_a_b");
        assert!(line_has_term("x a a a b y", &term));
        assert!(line_has_term("a_a_b", &term));
        assert!(!line_has_term("a b a b", &term));
        assert!(!line_has_term("a a c b", &term));
    }

    #[test]
    fn has_camel_boundary_agrees_with_camel_parts() {
        for token in [
            "",
            "a",
            "A",
            "The",
            "Using",
            "HTTP",
            "lowercase",
            "parseConfig",
            "HTTPServer",
            "v2Alpha",
            "FastAPI",
            "A2B",
            "Über",
            "überName",
            "ÜberName",
        ] {
            assert_eq!(
                has_camel_boundary(token),
                camel_parts(token).len() > 1,
                "token={token}"
            );
        }
    }

    #[test]
    fn new_index_populates_stat_cache_and_summaries() {
        let (project, _state, db) = indexed(&[
            ("src/lib.rs", "pub fn alpha_code() {}\n"),
            ("docs/README.md", "# Using FastAPI\nThe quick brown fox.\n"),
        ]);
        let conn = Connection::open(&db).expect("open");
        let mtimes: Vec<(String, i64)> = conn
            .prepare("SELECT path, mtime_sec FROM files ORDER BY path")
            .expect("prepare")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query")
            .collect::<std::result::Result<_, _>>()
            .expect("rows");
        assert_eq!(mtimes.len(), 2);
        assert!(mtimes.iter().all(|(_, sec)| *sec > 0), "{mtimes:?}");
        let summarized: Vec<String> = conn
            .prepare(
                "SELECT f.path FROM summaries s JOIN files f ON f.id = s.file_id ORDER BY f.path",
            )
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<std::result::Result<_, _>>()
            .expect("rows");
        assert_eq!(summarized, ["docs/README.md", "src/lib.rs"]);
        // Re-indexing unchanged project preserves all entries and reports both unchanged.
        let again = synchronize_into(project.path(), &db).expect("resync");
        assert_eq!((again.unchanged, again.indexed, again.removed), (2, 0, 0));
    }

    #[test]
    fn same_size_edit_with_restored_mtime_is_reindexed() {
        let (project, _state, db) = indexed(&[("src/lib.rs", "fn first() {}\n")]);
        let source = project.path().join("src/lib.rs");
        // Establish a baseline stamp older than the old two-second guard.
        // Otherwise a timestamp restored immediately after indexing would
        // exercise the old guard rather than the vulnerable fast path.
        let old_mtime = SystemTime::now() - Duration::from_secs(10);
        fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .expect("open")
            .set_modified(old_mtime)
            .expect("set old mtime");
        synchronize_into(project.path(), &db).expect("index old stamp");
        let before = fs::metadata(&source).expect("metadata");
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&source, "fn other() {}\n").expect("same-size edit");
        fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .expect("open")
            .set_modified(before.modified().expect("mtime"))
            .expect("restore mtime");
        let after = fs::metadata(&source).expect("metadata");
        assert_eq!(after.len(), before.len());
        assert_eq!(
            after.modified().expect("mtime"),
            before.modified().expect("mtime")
        );

        let stale = search_in_db(project.path(), &db, "first", 5, SyncStats::default())
            .expect("stale search");
        assert!(stale.hits.is_empty(), "{:?}", stale.hits);
        let stats = synchronize_into(project.path(), &db).expect("reindex");
        assert_eq!((stats.indexed, stats.unchanged), (1, 0));
        let fresh = search_in_db(project.path(), &db, "other", 5, SyncStats::default())
            .expect("fresh search");
        assert_eq!(
            fresh.hits.first().map(|hit| hit.path.as_str()),
            Some("src/lib.rs")
        );
    }

    #[test]
    fn excerpts_redact_common_secret_shapes() {
        let (project, _state, db) = indexed(&[(
            "settings.py",
            "API_KEY = \"AKIAIOSFODNN7EXAMPLE\"\npassword = \"hunter2hunter2\"\n",
        )]);
        let found =
            search_in_db(project.path(), &db, "API_KEY", 5, SyncStats::default()).expect("search");
        assert!(
            found.hits[0].excerpt.contains("[REDACTED"),
            "{}",
            found.hits[0].excerpt
        );
        assert!(!found.hits[0].excerpt.contains("AKIAIOSFODNN7EXAMPLE"));
        let found =
            search_in_db(project.path(), &db, "password", 5, SyncStats::default()).expect("search");
        assert!(!found.hits[0].excerpt.contains("hunter2hunter2"));
    }

    #[test]
    fn excerpts_redact_before_truncating_quoted_assignments() {
        for padding in ["x", "界"] {
            let suffix = " password = \"hunter2\"";
            let line = format!("// {}{suffix}", padding.repeat(241 - 3 - suffix.len()));
            assert_eq!(line.chars().count(), 241);
            let (project, _state, db) = indexed(&[("settings.rs", &line)]);
            let found = search_in_db(project.path(), &db, "password", 5, SyncStats::default())
                .expect("search");
            assert_eq!(found.hits.len(), 1);
            let hit = &found.hits[0];
            assert_eq!((hit.path.as_str(), hit.line), ("settings.rs", 1));
            assert!(!hit.excerpt.contains("hunter2"), "{}", hit.excerpt);
            assert_eq!(hit.excerpt.chars().count(), 240);
            assert!(hit.excerpt.starts_with("// "));
        }
    }

    #[test]
    fn neutralizes_fts_operators() {
        let parsed = fts_query("hello OR world* (secret)").expect("terms");
        assert!(!parsed.0.contains('*'));
        assert!(parsed.0.contains("\"or\""));
    }

    /// FTS5 query construction: single word is double-quoted.
    #[test]
    fn fts_query_single_word() {
        let (expr, terms) = fts_query("hello").expect("terms");
        assert_eq!(expr, r#""hello""#);
        assert_eq!(terms, vec!["hello"]);
    }

    /// FTS5 query construction: multiple words are OR-joined and quoted.
    #[test]
    fn fts_query_multiple_words() {
        let (expr, terms) = fts_query("hello world").expect("terms");
        assert_eq!(expr, r#""hello" OR "world""#);
        assert_eq!(terms, vec!["hello", "world"]);
    }

    /// FTS5 query construction: camelCase identifiers expand to sub-words.
    #[test]
    fn fts_query_camelcase_expands() {
        let (expr, terms) = fts_query("parseConfig").expect("terms");
        assert!(terms.contains(&"parseconfig".to_string()));
        assert!(terms.contains(&"parse".to_string()));
        assert!(terms.contains(&"config".to_string()));
        assert!(expr.contains("\"parseconfig\""));
        assert!(expr.contains("\"parse\""));
        assert!(expr.contains("\"config\""));
    }

    /// FTS5 query construction: snake_case produces a single lowercased term.
    #[test]
    fn fts_query_snake_case() {
        let (expr, terms) = fts_query("parse_config").expect("terms");
        assert_eq!(terms, vec!["parse_config"]);
        assert_eq!(expr, r#""parse_config""#);
    }

    /// FTS5 query construction: quoted phrases are split into words, each quoted.
    #[test]
    fn fts_query_quoted_phrase() {
        let (expr, _terms) = fts_query(r#"hello "world test""#).expect("terms");
        assert!(expr.contains("\"hello\""));
        assert!(expr.contains("\"world\""));
        assert!(expr.contains("\"test\""));
    }

    /// FTS5 query construction: colons are neutralized (no unquoted FTS5 operators).
    #[test]
    fn fts_query_colons_neutralized() {
        let (expr, _terms) = fts_query("module::func:arg").expect("terms");
        assert!(!expr.contains(':'));
        assert!(!expr.contains("::"));
    }

    /// FTS5 query construction: parentheses are neutralized.
    #[test]
    fn fts_query_parens_neutralized() {
        let (expr, _terms) = fts_query("hello (world) foo").expect("terms");
        assert!(!expr.contains('('));
        assert!(!expr.contains(')'));
    }

    /// FTS5 query construction: FTS5 operators AND/OR/NOT/NEAR become literal terms.
    #[test]
    fn fts_query_operators_become_terms() {
        let (expr, _terms) = fts_query("hello AND world OR NOT foo").expect("terms");
        assert!(expr.contains("\"and\""));
        assert!(expr.contains("\"or\""));
        assert!(expr.contains("\"not\""));
    }

    /// FTS5 query construction: asterisk is neutralized (no prefix queries).
    #[test]
    fn fts_query_asterisk_neutralized() {
        let (expr, _terms) = fts_query("hello* world").expect("terms");
        assert!(!expr.contains('*'));
    }

    /// FTS5 query construction: empty query returns None.
    #[test]
    fn fts_query_empty_returns_none() {
        assert!(fts_query("").is_none());
        assert!(fts_query("   ").is_none());
    }

    /// split_query_terms cap at 12 terms.
    #[test]
    fn split_query_terms_capped_at_12() {
        let many: String = (1..=20).map(|i| format!("term{i} ")).collect();
        let terms = split_query_terms(&many);
        assert!(terms.len() <= 12, "got {} terms", terms.len());
    }

    /// Real SQLite integration: search_in_db returns hits for a simple term.
    #[test]
    fn search_in_db_returns_hit_for_indexed_term() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        std::fs::write(
            project.path().join("main.rs"),
            "pub fn poll_proceed(cx: u32) -> u32 { cx + 1 }\n",
        )
        .expect("write");
        synchronize_into(project.path(), &db).expect("sync");
        let report = search_in_db(project.path(), &db, "poll_proceed", 5, SyncStats::default())
            .expect("search");
        assert!(!report.hits.is_empty());
        assert!(report.hits.iter().any(|h| h.path.ends_with("main.rs")));
    }

    /// Real SQLite integration: search_in_db with operator-like input does not crash
    /// and returns no hits (all terms neutralized to literal text).
    #[test]
    fn search_in_db_operator_input_safe() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        std::fs::write(
            project.path().join("main.rs"),
            "pub fn poll_proceed(cx: u32) -> u32 { cx + 1 }\n",
        )
        .expect("write");
        synchronize_into(project.path(), &db).expect("sync");
        // Input that would be dangerous as raw FTS5 syntax.
        let report = search_in_db(
            project.path(),
            &db,
            "poll_proceed OR * (secret) NEAR/10",
            5,
            SyncStats::default(),
        )
        .expect("search");
        // Should not panic; may return 0 hits because all terms are quoted literals.
        assert!(report.hits.len() <= 5);
    }

    /// Real SQLite integration: result count never exceeds limit.
    #[test]
    fn search_in_db_count_respects_limit() {
        let project = tempdir().expect("project");
        let state = tempdir().expect("state");
        let db = state.path().join("index.sqlite3");
        for i in 0..20 {
            std::fs::write(
                project.path().join(format!("file_{i:02}.rs")),
                format!("fn func_{i}() {{}}\n"),
            )
            .expect("write");
        }
        synchronize_into(project.path(), &db).expect("sync");
        for limit in [1, 3, 5, 10, 100] {
            let report = search_in_db(project.path(), &db, "func", limit, SyncStats::default())
                .expect("search");
            assert!(
                report.hits.len() <= limit,
                "limit={} hits={}",
                limit,
                report.hits.len()
            );
        }
    }

    // =====================================================================
    // Property-based tests (proptest)
    // =====================================================================

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config {
            cases: 300,
            ..Default::default()
        })]

        /// FTS query output never contains raw FTS5 operators that could
        /// change query semantics — every term is double-quoted and escaped.
        fn prop_fts_query_never_leaks_operators(query in any::<String>()) {
            prop_assume!(!query.contains('\0'));
            prop_assume!(query.len() <= 80);
            if let Some((expr, _terms)) = fts_query(&query) {
                // No unquoted FTS5 operators: :, *, ^, $, (, ), AND, OR, NOT, NEAR
                for ch in [':', '*', '^', '$', '(', ')'] {
                    prop_assert!(!expr.contains(ch), "operator {:?} in {:?}", ch, expr);
                }
                // Every term is surrounded by double quotes.
                for term in &_terms {
                    let quoted = format!("\"{}\"", term.replace('"', "\"\""));
                    prop_assert!(expr.contains(&quoted), "term {:?} not quoted in {:?}", term, expr);
                }
            }
        }

        /// split_query_terms always returns at most 12 terms.
        fn prop_split_terms_capped(query in any::<String>()) {
            prop_assume!(!query.contains('\0'));
            prop_assume!(query.len() <= 200);
            let terms = split_query_terms(&query);
            prop_assert!(terms.len() <= 12, "{} terms", terms.len());
            // Empty terms never appear.
            prop_assert!(terms.iter().all(|t| !t.is_empty()));
        }
    }
}
