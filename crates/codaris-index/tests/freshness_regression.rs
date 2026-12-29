//! Deterministic filesystem freshness, identity, ACL, concurrency, fallback, and
//! randomized differential-oracle regression tests.
//!
//! Every fast-path regression explicitly confirms `files_read == 0 && bytes_hashed == 0`
//! on a prior unchanged reconciliation (whenever the volume supports verified metadata)
//! so the test proves the optimized fast path was exercised rather than accidentally
//! passing through the 2-second racy guard.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use codaris_index::{
    context_in_db, inspect_indexed_file_in_db, search_in_db, search_symbols_in_db,
    synchronize_into, synchronize_into_with_mode, verify_index_into, ReconcileMode, SyncStats,
};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, SystemTime};
use tempfile::tempdir;

fn supports_verified_fast_path(project: &Path) -> bool {
    #[cfg(unix)]
    {
        let _ = project;
        true
    }
    #[cfg(windows)]
    {
        project
            .canonicalize()
            .ok()
            .and_then(|p| codaris_core::win_meta::probe_verified_volume(&p))
            .is_some()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = project;
        false
    }
}

fn set_mtime(path: &Path, time: SystemTime) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for mtime")
        .set_modified(time)
        .expect("set_modified");
}

/// Wait past the 2-second racy-git guard so both `mtime` and `ctime`/`ChangeTime`
/// qualify for the verified metadata fast path, then confirm the fast path actually runs.
fn establish_fast_path_baseline(project: &Path, db: &Path, expected_files: usize) {
    let initial = synchronize_into(project, db).expect("initial sync");
    assert_eq!(initial.indexed + initial.unchanged, expected_files);
    // Wait >3 seconds so integer `sync_started_sec - 2` is strictly greater than
    // `ctime_sec` regardless of fractional-second alignment.
    std::thread::sleep(Duration::from_millis(3100));
    let warm = synchronize_into(project, db).expect("warm fast-path sync");
    assert_eq!(warm.unchanged, expected_files);
    assert_eq!(warm.indexed, 0);
    if supports_verified_fast_path(project) {
        assert_eq!(
            warm.files_read, 0,
            "expected verified fast path to skip reading unchanged files"
        );
        assert_eq!(
            warm.bytes_hashed, 0,
            "expected verified fast path to hash 0 bytes"
        );
    }
}

#[derive(Debug, PartialEq, Eq)]
struct DbSnapshot {
    files: BTreeMap<String, (String, i64, String)>,
    symbols: BTreeMap<String, Vec<(String, String, i64, i64)>>,
}

fn snapshot_db(db: &Path) -> DbSnapshot {
    let conn = Connection::open(db).expect("open db");
    let mut files = BTreeMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, f.hash, f.size_bytes, d.body
                 FROM files AS f JOIN docs AS d ON d.rowid = f.id
                 ORDER BY f.path",
            )
            .expect("prepare files");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ),
                ))
            })
            .expect("query files");
        for row in rows {
            let (k, v) = row.expect("row");
            files.insert(k, v);
        }
    }
    let mut symbols: BTreeMap<String, Vec<(String, String, i64, i64)>> = BTreeMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT path, name, kind, start_line, end_line
                 FROM symbols ORDER BY path, ordinal",
            )
            .expect("prepare symbols");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                    ),
                ))
            })
            .expect("query symbols");
        for row in rows {
            let (path, sym) = row.expect("sym row");
            symbols.entry(path).or_default().push(sym);
        }
    }
    DbSnapshot { files, symbols }
}

fn assert_matches_reference(project: &Path, auto_db: &Path, ref_db: &Path, step: &str) {
    synchronize_into_with_mode(project, ref_db, ReconcileMode::AlwaysHash).expect("reference sync");
    let got = snapshot_db(auto_db);
    let expected = snapshot_db(ref_db);
    assert_eq!(
        got, expected,
        "mismatch against AlwaysHash oracle at {step}"
    );
}

/// Covers:
/// - Same-size edits with restored modification timestamps older than 2-second guard
/// - Multiple edits within one timestamp interval
/// - Atomic file replacement with identical size and timestamps
/// - File deletion and recreation with identical size and timestamps
/// - File and directory renames
#[test]
fn fast_path_catches_restored_mtime_atomic_replace_delete_recreate_and_renames() {
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let db = state.path().join("auto.sqlite3");
    let ref_db = state.path().join("ref.sqlite3");

    let src = project.path().join("src");
    let nested = src.join("nested");
    fs::create_dir_all(&nested).expect("dirs");

    let f_restored = src.join("restored.rs");
    let f_rapid = src.join("rapid.rs");
    let f_atomic = src.join("atomic.rs");
    let f_recreate = src.join("recreate.rs");
    let f_rename = src.join("rename_me.rs");
    let f_nested = nested.join("inside.rs");

    fs::write(&f_restored, "pub fn alpha_one() {}\n").expect("restored");
    fs::write(&f_rapid, "pub fn rapid_v01() {}\n").expect("rapid");
    fs::write(&f_atomic, "pub fn atom_orig() {}\n").expect("atomic");
    fs::write(&f_recreate, "pub fn recr_orig() {}\n").expect("recreate");
    fs::write(&f_rename, "pub fn moved_sym() {}\n").expect("rename");
    fs::write(&f_nested, "pub fn nested_fn() {}\n").expect("nested");

    // Set mtimes well older than the 2-second guard.
    let old_mtime = SystemTime::now() - Duration::from_secs(120);
    for p in [
        &f_restored,
        &f_rapid,
        &f_atomic,
        &f_recreate,
        &f_rename,
        &f_nested,
    ] {
        set_mtime(p, old_mtime);
    }

    // Wait past 2s guard and assert files_read == 0 on warm sync!
    establish_fast_path_baseline(project.path(), &db, 6);
    assert_matches_reference(project.path(), &db, &ref_db, "baseline");

    // 1. Same-size edit with restored mtime (file was verified on fast path!).
    let orig_mtime = fs::metadata(&f_restored)
        .expect("meta")
        .modified()
        .expect("mtime");
    let orig_len = fs::metadata(&f_restored).expect("meta").len();
    fs::write(&f_restored, "pub fn alpha_two() {}\n").expect("same-size edit");
    set_mtime(&f_restored, orig_mtime);
    assert_eq!(fs::metadata(&f_restored).expect("meta").len(), orig_len);
    assert_eq!(
        fs::metadata(&f_restored)
            .expect("meta")
            .modified()
            .expect("mtime"),
        orig_mtime
    );

    // Before resync: stale search, symbol, and context must discard stale evidence.
    assert!(
        search_in_db(project.path(), &db, "alpha_one", 5, SyncStats::default())
            .expect("stale search")
            .hits
            .is_empty()
    );
    assert!(search_symbols_in_db(project.path(), &db, "alpha_one", 5)
        .expect("stale sym")
        .hits
        .is_empty());
    let stale_ctx = context_in_db(
        project.path(),
        &db,
        "where is alpha_one defined",
        1000,
        SyncStats::default(),
    )
    .expect("stale ctx");
    assert!(
        !stale_ctx.render().contains("fn alpha_one"),
        "stale context leaked old line: {}",
        stale_ctx.render()
    );

    let s1 = synchronize_into(project.path(), &db).expect("sync restored");
    assert_eq!(s1.indexed, 1);
    assert_eq!(s1.unchanged, 5);
    if supports_verified_fast_path(project.path()) {
        assert_eq!(s1.files_read, 1, "only the edited file should be read");
    }
    assert_eq!(
        search_symbols_in_db(project.path(), &db, "alpha_two", 5)
            .expect("new sym")
            .hits
            .len(),
        1
    );
    assert_matches_reference(project.path(), &db, &ref_db, "restored-mtime");

    // 2. Multiple rapid same-size edits within one timestamp interval (with restored mtime).
    let rapid_mtime = fs::metadata(&f_rapid)
        .expect("meta")
        .modified()
        .expect("mtime");
    for idx in 2..=6 {
        let content = format!("pub fn rapid_v0{idx}() {{}}\n");
        fs::write(&f_rapid, &content).expect("rapid edit");
        set_mtime(&f_rapid, rapid_mtime);
        let stats = synchronize_into(project.path(), &db).expect("rapid sync");
        assert_eq!(stats.indexed, 1, "rapid edit #{idx} missed");
        assert_eq!(
            search_symbols_in_db(project.path(), &db, &format!("rapid_v0{idx}"), 5)
                .expect("rapid sym")
                .hits
                .len(),
            1
        );
    }
    assert_matches_reference(project.path(), &db, &ref_db, "rapid-edits");

    // 3. Atomic file replacement with identical size and identical restored mtime.
    let atom_mtime = fs::metadata(&f_atomic)
        .expect("meta")
        .modified()
        .expect("mtime");
    let atom_len = fs::metadata(&f_atomic).expect("meta").len();
    let atom_tmp = src.join("atomic.tmp");
    fs::write(&atom_tmp, "pub fn atom_swap() {}\n").expect("tmp write");
    set_mtime(&atom_tmp, atom_mtime);
    assert_eq!(fs::metadata(&atom_tmp).expect("meta").len(), atom_len);
    fs::rename(&atom_tmp, &f_atomic).expect("atomic replace");
    let s3 = synchronize_into(project.path(), &db).expect("sync atomic");
    assert_eq!(s3.indexed, 1);
    assert_eq!(
        search_symbols_in_db(project.path(), &db, "atom_swap", 5)
            .expect("atom sym")
            .hits
            .len(),
        1
    );
    assert!(search_symbols_in_db(project.path(), &db, "atom_orig", 5)
        .expect("old atom sym")
        .hits
        .is_empty());
    assert_matches_reference(project.path(), &db, &ref_db, "atomic-replace");

    // 4. Delete and recreate with identical size and restored mtime.
    let recr_mtime = fs::metadata(&f_recreate)
        .expect("meta")
        .modified()
        .expect("mtime");
    fs::remove_file(&f_recreate).expect("delete");
    fs::write(&f_recreate, "pub fn recr_newf() {}\n").expect("recreate");
    set_mtime(&f_recreate, recr_mtime);
    let s4 = synchronize_into(project.path(), &db).expect("sync recreate");
    assert_eq!(s4.indexed, 1);
    assert_eq!(
        search_symbols_in_db(project.path(), &db, "recr_newf", 5)
            .expect("recreate sym")
            .hits
            .len(),
        1
    );
    assert_matches_reference(project.path(), &db, &ref_db, "delete-recreate");

    // 5. File rename and directory rename.
    let renamed_file = src.join("renamed_ok.rs");
    fs::rename(&f_rename, &renamed_file).expect("rename file");
    let renamed_dir = src.join("nested_moved");
    fs::rename(&nested, &renamed_dir).expect("rename dir");
    let s5 = synchronize_into(project.path(), &db).expect("sync renames");
    assert_eq!(s5.indexed, 2);
    assert_eq!(s5.removed, 2);
    assert!(
        inspect_indexed_file_in_db(project.path(), &db, Path::new("src/rename_me.rs"))
            .expect("old path")
            .is_none()
    );
    assert!(
        inspect_indexed_file_in_db(project.path(), &db, Path::new("src/renamed_ok.rs"))
            .expect("new path")
            .is_some()
    );
    assert!(inspect_indexed_file_in_db(
        project.path(),
        &db,
        Path::new("src/nested_moved/inside.rs")
    )
    .expect("new dir path")
    .is_some());
    assert_matches_reference(project.path(), &db, &ref_db, "renames");
    verify_index_into(&db).expect("healthy index");
}

/// Covers real Git branch switching with identical-size and changed files.
#[test]
fn git_branch_switching_stays_fresh_against_always_hash_reference() {
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let db = state.path().join("auto.sqlite3");
    let ref_db = state.path().join("ref.sqlite3");

    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(project.path())
            .env("GIT_AUTHOR_NAME", "Codaris Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Codaris Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    git(&["init", "-q", "-b", "main"]);
    fs::write(project.path().join("lib.rs"), "pub fn branch_aaa() {}\n").expect("a");
    fs::write(
        project.path().join("only_main.rs"),
        "pub fn main_only() {}\n",
    )
    .expect("m");
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "main commit"]);

    git(&["checkout", "-q", "-b", "feature"]);
    // Same-size edit on feature branch + removed only_main.rs + added only_feature.rs.
    fs::write(project.path().join("lib.rs"), "pub fn branch_bbb() {}\n").expect("b");
    fs::remove_file(project.path().join("only_main.rs")).expect("rm");
    fs::write(
        project.path().join("only_feature.rs"),
        "pub fn feat_only() {}\n",
    )
    .expect("f");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "feature commit"]);

    git(&["checkout", "-q", "main"]);
    let old = SystemTime::now() - Duration::from_secs(120);
    set_mtime(&project.path().join("lib.rs"), old);
    set_mtime(&project.path().join("only_main.rs"), old);
    establish_fast_path_baseline(project.path(), &db, 2);
    assert_matches_reference(project.path(), &db, &ref_db, "branch-main-init");

    // Switch to feature and verify immediate freshness.
    git(&["checkout", "-q", "feature"]);
    synchronize_into(project.path(), &db).expect("sync feature");
    assert_matches_reference(project.path(), &db, &ref_db, "branch-feature");
    assert_eq!(
        search_symbols_in_db(project.path(), &db, "branch_bbb", 5)
            .expect("sym bbb")
            .hits
            .len(),
        1
    );
    assert!(search_symbols_in_db(project.path(), &db, "main_only", 5)
        .expect("sym main gone")
        .hits
        .is_empty());

    // Switch back to main and restore the old mtime to simulate aggressive checkout tools.
    git(&["checkout", "-q", "main"]);
    set_mtime(&project.path().join("lib.rs"), old);
    synchronize_into(project.path(), &db).expect("sync main back");
    assert_matches_reference(project.path(), &db, &ref_db, "branch-main-back");
    assert_eq!(
        search_symbols_in_db(project.path(), &db, "branch_aaa", 5)
            .expect("sym aaa")
            .hits
            .len(),
        1
    );
}

/// Covers open-handle write (writer flushes new bytes while handle stays open, before close)
/// AND concurrent readers/writers.
#[test]
fn open_handle_write_and_concurrent_reads_writes_stay_consistent() {
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let db = state.path().join("auto.sqlite3");

    let live = project.path().join("live.rs");
    let stable = project.path().join("stable.rs");
    fs::write(&live, "pub fn live_before() {}\n").expect("live");
    fs::write(&stable, "pub fn stable_keep() {}\n").expect("stable");
    let old = SystemTime::now() - Duration::from_secs(120);
    set_mtime(&live, old);
    set_mtime(&stable, old);

    establish_fast_path_baseline(project.path(), &db, 2);

    // Hold file handle open, overwrite with identical size, flush, DO NOT close yet!
    let mut writer = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&live)
        .expect("open rw");
    writer.seek(SeekFrom::Start(0)).expect("seek");
    writer
        .write_all(b"pub fn live_during() {}\n")
        .expect("write while open");
    writer.flush().expect("flush");

    let during = synchronize_into(project.path(), &db).expect("sync during open write");
    assert_eq!(
        during.indexed, 1,
        "handle-based verification must see live write even before writer closes handle"
    );
    assert_eq!(
        search_symbols_in_db(project.path(), &db, "live_during", 5)
            .expect("sym during")
            .hits
            .len(),
        1
    );
    drop(writer);

    // Concurrent writers + readers + reconcilers must never panic, corrupt DB, or leak stale hits.
    let stop = Arc::new(AtomicBool::new(false));
    let w_stop = Arc::clone(&stop);
    let w_path = live.clone();
    let writer_thread = std::thread::spawn(move || {
        for i in 0..40_u32 {
            if w_stop.load(Ordering::Relaxed) {
                break;
            }
            let _ = fs::write(&w_path, format!("pub fn conc_v{i:02}() {{}}\n"));
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let r_project = project.path().to_path_buf();
    let r_db = db.clone();
    let reader_thread = std::thread::spawn(move || {
        for _ in 0..25 {
            let _ = synchronize_into(&r_project, &r_db);
            let _ = search_in_db(&r_project, &r_db, "stable_keep", 5, SyncStats::default());
        }
    });
    writer_thread.join().expect("writer join");
    stop.store(true, Ordering::Relaxed);
    reader_thread.join().expect("reader join");

    synchronize_into(project.path(), &db).expect("final sync");
    verify_index_into(&db).expect("index intact after concurrency");
    assert_eq!(
        search_in_db(project.path(), &db, "stable_keep", 5, SyncStats::default())
            .expect("stable hit")
            .hits
            .len(),
        1
    );
}

/// Covers unavailable/unreliable metadata fallback (legacy v5 rows missing file_identity,
/// zero ctime, and future timestamps).
#[test]
fn unreliable_missing_or_future_metadata_falls_back_to_hashing() {
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let db = state.path().join("auto.sqlite3");

    let file = project.path().join("mod.rs");
    fs::write(&file, "pub fn meta_test() {}\n").expect("write");
    let old = SystemTime::now() - Duration::from_secs(120);
    set_mtime(&file, old);
    establish_fast_path_baseline(project.path(), &db, 1);

    // 1. Delete file_identity row (simulates upgrading from a pre-file_identity v5 index).
    {
        let conn = Connection::open(&db).expect("open");
        conn.execute("DELETE FROM file_identity", [])
            .expect("clear id");
    }
    let after_clear = synchronize_into(project.path(), &db).expect("sync backfill");
    assert_eq!(after_clear.unchanged, 1);
    assert_eq!(
        after_clear.files_read, 1,
        "missing file_identity must fall back to full read+hash"
    );

    // 2. Zero out ctime_sec in DB (simulates unavailable ctime/ChangeTime).
    {
        let conn = Connection::open(&db).expect("open");
        conn.execute("UPDATE files SET ctime_sec = 0, ctime_nsec = 0", [])
            .expect("zero ctime");
    }
    let after_zero = synchronize_into(project.path(), &db).expect("sync zero ctime");
    assert_eq!(after_zero.unchanged, 1);
    assert_eq!(
        after_zero.files_read, 1,
        "zero ctime must fall back to full read+hash"
    );

    // 3. Future mtime (+1 hour) must never take the fast path.
    let future = SystemTime::now() + Duration::from_secs(3600);
    set_mtime(&file, future);
    synchronize_into(project.path(), &db).expect("sync future once");
    let future_again = synchronize_into(project.path(), &db).expect("sync future again");
    assert_eq!(future_again.unchanged, 1);
    assert_eq!(
        future_again.files_read, 1,
        "future timestamp must never bypass full read+hash"
    );

    // 4. AlwaysHash mode always reads & hashes even when metadata is completely fresh.
    set_mtime(&file, old);
    establish_fast_path_baseline(project.path(), &db, 1);
    let forced =
        synchronize_into_with_mode(project.path(), &db, ReconcileMode::AlwaysHash).expect("forced");
    assert_eq!(forced.files_read, 1);
    assert!(forced.bytes_hashed > 0);
}

/// Covers permission/ACL changes on files ALREADY verified on the fast path.
#[cfg(windows)]
#[test]
fn windows_acl_deny_on_fast_path_file_removes_index_and_wal_text() {
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let db = state.path().join("auto.sqlite3");

    let marker_r = "zq_fastpath_deny_r_9101";
    let marker_rd = "zq_fastpath_deny_rd_9102";
    let f_r = project.path().join("deny_r.rs");
    let f_rd = project.path().join("deny_rd.rs");
    let f_keep = project.path().join("keep.rs");
    fs::write(&f_r, format!("pub fn {marker_r}() {{}}\n")).expect("f_r");
    fs::write(&f_rd, format!("pub fn {marker_rd}() {{}}\n")).expect("f_rd");
    fs::write(&f_keep, "pub fn keep_ok() {}\n").expect("keep");

    let old = SystemTime::now() - Duration::from_secs(120);
    for p in [&f_r, &f_rd, &f_keep] {
        set_mtime(p, old);
    }
    establish_fast_path_baseline(project.path(), &db, 3);

    // Deny full read (R) on f_r AND ReadData-only (RD) on f_rd.
    let s1 = Command::new("icacls")
        .arg(&f_r)
        .args(["/inheritance:r", "/deny", "*S-1-1-0:(R)"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("icacls R");
    assert!(s1.success());
    let s2 = Command::new("icacls")
        .arg(&f_rd)
        .args(["/deny", "*S-1-1-0:(RD)"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("icacls RD");
    assert!(s2.success());
    assert_eq!(
        fs::read(&f_r).expect_err("R denied").kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        fs::read(&f_rd).expect_err("RD denied").kind(),
        std::io::ErrorKind::PermissionDenied
    );

    let synced = synchronize_into(project.path(), &db).expect("sync after ACL deny");
    // Restore ACLs so tempdir cleanup succeeds cleanly.
    let _ = Command::new("icacls")
        .arg(&f_r)
        .args(["/remove:d", "*S-1-1-0"])
        .stdout(std::process::Stdio::null())
        .status();
    let _ = Command::new("icacls")
        .arg(&f_r)
        .args(["/inheritance:e"])
        .stdout(std::process::Stdio::null())
        .status();
    let _ = Command::new("icacls")
        .arg(&f_rd)
        .args(["/remove:d", "*S-1-1-0"])
        .stdout(std::process::Stdio::null())
        .status();

    assert_eq!(
        synced.removed, 2,
        "both R-denied and RD-denied files must be removed"
    );
    for marker in [marker_r, marker_rd] {
        for suffix in ["", "-wal"] {
            let mut path = db.as_os_str().to_owned();
            path.push(suffix);
            let bytes = fs::read(PathBuf::from(path)).unwrap_or_default();
            assert!(
                !bytes.windows(marker.len()).any(|w| w == marker.as_bytes()),
                "marker {marker} survived in index{suffix}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn unix_chmod_000_on_fast_path_file_removes_index_entry() {
    use std::os::unix::fs::PermissionsExt;
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let db = state.path().join("auto.sqlite3");

    let file = project.path().join("revoked.rs");
    let keep = project.path().join("keep.rs");
    fs::write(&file, "pub fn unix_fastpath_revoked() {}\n").expect("file");
    fs::write(&keep, "pub fn keep_ok() {}\n").expect("keep");
    let old = SystemTime::now() - Duration::from_secs(120);
    set_mtime(&file, old);
    set_mtime(&keep, old);

    establish_fast_path_baseline(project.path(), &db, 2);

    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let unreadable = fs::read(&file).is_err();
    if unreadable {
        let synced = synchronize_into(project.path(), &db).expect("resync after chmod 000");
        assert_eq!(synced.removed, 1);
        assert!(search_in_db(
            project.path(),
            &db,
            "unix_fastpath_revoked",
            5,
            SyncStats::default()
        )
        .expect("search")
        .hits
        .is_empty());
    }
    let _ = fs::set_permissions(&file, fs::Permissions::from_mode(0o600));
}

/// Covers replacing an indexed fast-path directory/file with a Windows junction or Unix symlink.
#[test]
fn replacing_fast_path_entry_with_outside_link_revokes_it() {
    let project = tempdir().expect("project");
    let outside = tempdir().expect("outside");
    let state = tempdir().expect("state");
    let db = state.path().join("auto.sqlite3");

    let sub = project.path().join("sub");
    fs::create_dir(&sub).expect("sub");
    let inside = sub.join("leak.rs");
    fs::write(&inside, "pub fn inner_orig() {}\n").expect("inside");
    fs::write(outside.path().join("leak.rs"), "pub fn outer_evil() {}\n").expect("outside");
    let old = SystemTime::now() - Duration::from_secs(120);
    set_mtime(&inside, old);
    set_mtime(&outside.path().join("leak.rs"), old);

    establish_fast_path_baseline(project.path(), &db, 1);

    // Replace `sub` directory with a junction (Windows) or symlink (Unix) to `outside`.
    fs::remove_dir_all(&sub).expect("remove sub");
    #[cfg(windows)]
    {
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&sub)
            .arg(outside.path())
            .output()
            .expect("mklink");
        assert!(status.status.success(), "{status:?}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), &sub).expect("symlink");
    }

    let synced = synchronize_into(project.path(), &db).expect("sync after junction replace");
    assert_eq!(synced.removed, 1);
    assert!(
        search_in_db(project.path(), &db, "outer_evil", 5, SyncStats::default())
            .expect("search evil")
            .hits
            .is_empty()
    );
    assert!(
        search_in_db(project.path(), &db, "inner_orig", 5, SyncStats::default())
            .expect("search orig")
            .hits
            .is_empty()
    );
}

/// Deterministic randomized edit sequence comparing `ReconcileMode::Auto` against
/// the `ReconcileMode::AlwaysHash` reference oracle at every single step.
#[test]
fn randomized_edit_sequence_matches_always_hash_reference_zero_mismatches() {
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let auto_db = state.path().join("auto.sqlite3");
    let ref_db = state.path().join("ref.sqlite3");

    fs::create_dir_all(project.path().join("src")).expect("src");
    fs::create_dir_all(project.path().join("pkg")).expect("pkg");

    let mut rng_state: u64 = 0x5EED_C0DA_2026_1229;
    let mut next_u64 = || -> u64 {
        // SplitMix64 deterministic PRNG.
        rng_state = rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };

    let slots = [
        "src/a.rs",
        "src/b.rs",
        "src/c.py",
        "src/d.ts",
        "pkg/e.go",
        "pkg/f.rs",
        "pkg/g.txt",
        "pkg/h.rs",
    ];
    let old_mtime = SystemTime::now() - Duration::from_secs(300);

    // Initialize all slots with old mtime and age past the 2-second guard so the fast path engages.
    for (idx, rel) in slots.iter().enumerate() {
        let p = project.path().join(rel);
        let body = format!("// slot {idx:02} rev 0000\npub fn fn_{idx:02}_0000() {{}}\n");
        fs::write(&p, body).expect("seed write");
        set_mtime(&p, old_mtime);
    }
    establish_fast_path_baseline(project.path(), &auto_db, slots.len());
    assert_matches_reference(project.path(), &auto_db, &ref_db, "seed");

    for step in 1..=48_usize {
        let op = next_u64() % 8;
        let idx = (next_u64() as usize) % slots.len();
        let path = project.path().join(slots[idx]);
        match op {
            0 => {
                // Same-size edit with restored mtime (only if regular file exists).
                if let Ok(meta) = fs::metadata(&path) {
                    let prev_mtime = meta.modified().unwrap_or(old_mtime);
                    let body = format!(
                        "// slot {idx:02} rev {step:04}\npub fn fn_{idx:02}_{step:04}() {{}}\n"
                    );
                    fs::write(&path, body).expect("same-size edit");
                    set_mtime(&path, prev_mtime);
                }
            }
            1 => {
                // Atomic replace with identical size & restored mtime.
                let prev_mtime = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .unwrap_or(old_mtime);
                let tmp = project.path().join(format!("tmp_swap_{step}.tmp"));
                let body = format!(
                    "// slot {idx:02} rev {step:04}\npub fn fn_{idx:02}_{step:04}() {{}}\n"
                );
                fs::write(&tmp, body).expect("tmp write");
                set_mtime(&tmp, prev_mtime);
                let _ = fs::remove_file(&path);
                fs::rename(&tmp, &path).expect("swap");
            }
            2 => {
                // Variable-size edit.
                let extra = "x".repeat((next_u64() as usize) % 64);
                let body = format!("// {extra}\npub fn var_{idx:02}_{step:04}() {{}}\n");
                fs::write(&path, body).expect("var edit");
            }
            3 => {
                // Delete file.
                let _ = fs::remove_file(&path);
            }
            4 => {
                // Recreate file with old mtime.
                let body = format!(
                    "// slot {idx:02} rev {step:04}\npub fn fn_{idx:02}_{step:04}() {{}}\n"
                );
                fs::write(&path, body).expect("recreate");
                set_mtime(&path, old_mtime);
            }
            5 => {
                // Binary flip (NUL byte) — must be excluded from index.
                fs::write(&path, b"fn bin_flip() {}\0").expect("bin flip");
            }
            6 => {
                // Touch mtime without changing bytes.
                if path.is_file() {
                    let touched = old_mtime + Duration::from_secs(step as u64);
                    set_mtime(&path, touched);
                }
            }
            _ => {
                // Toggle .gitignore for slot 0.
                if step % 2 == 0 {
                    fs::write(project.path().join(".gitignore"), "src/a.rs\n").expect("gi on");
                } else {
                    let _ = fs::remove_file(project.path().join(".gitignore"));
                }
            }
        }

        // Occasionally age past the 2-second guard mid-sequence so fast-path transitions are tested repeatedly.
        if step == 24 {
            std::thread::sleep(Duration::from_millis(3100));
        }

        synchronize_into_with_mode(project.path(), &auto_db, ReconcileMode::Auto)
            .expect("auto sync");
        assert_matches_reference(
            project.path(),
            &auto_db,
            &ref_db,
            &format!("step={step} op={op} slot={}", slots[idx]),
        );
    }
    verify_index_into(&auto_db).expect("auto db healthy");
    verify_index_into(&ref_db).expect("ref db healthy");
}
