//! End-to-end semantic freshness tests for manifests, trace, investigate, and impact
//! across same-size restored-mtime edits that exercise the verified fast path.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use codaris_index::{synchronize_into, SyncStats};
use codaris_relations::{
    impact_in_db, investigate_in_db, trace_in_db, Inquiry, Question, Relationship,
};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use tempfile::tempdir;

fn set_mtime(path: &Path, time: SystemTime) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for mtime")
        .set_modified(time)
        .expect("set_modified");
}

#[test]
fn trace_investigate_impact_and_manifest_edits_never_serve_stale_results() {
    let project = tempdir().expect("project");
    let state = tempdir().expect("state");
    let db = state.path().join("index.sqlite3");

    let src = project.path().join("src");
    fs::create_dir_all(&src).expect("src");

    // TypeScript project with tsconfig.json path alias (tests manifest + semantic dependency invalidation).
    let tsconfig = project.path().join("tsconfig.json");
    let lib_a = src.join("lib_a.ts");
    let lib_b = src.join("lib_b.ts");
    let caller = src.join("caller.ts");

    fs::write(
        &tsconfig,
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@core/*":["src/lib_a.ts"]}}}"#,
    )
    .expect("tsconfig");
    fs::write(
        &lib_a,
        "export function helperAlpha(): number { return 1; }\n",
    )
    .expect("lib_a");
    fs::write(
        &lib_b,
        "export function helperAlpha(): number { return 2; }\n",
    )
    .expect("lib_b");
    fs::write(
        &caller,
        "import { helperAlpha } from \"@core/x\";\nexport function runWork(): number { return helperAlpha(); }\n",
    )
    .expect("caller");

    let old_mtime = SystemTime::now() - Duration::from_secs(120);
    for p in [&tsconfig, &lib_a, &lib_b, &caller] {
        set_mtime(p, old_mtime);
    }

    synchronize_into(project.path(), &db).expect("initial sync");
    std::thread::sleep(Duration::from_millis(3100));
    let warm = synchronize_into(project.path(), &db).expect("warm fast path");
    assert_eq!(warm.unchanged, 4);
    #[cfg(unix)]
    assert_eq!(warm.files_read, 0);
    #[cfg(windows)]
    if project
        .path()
        .canonicalize()
        .ok()
        .and_then(|p| codaris_core::win_meta::probe_verified_volume(&p))
        .is_some()
    {
        assert_eq!(warm.files_read, 0);
        assert_eq!(warm.bytes_hashed, 0);
    }

    // Verify baseline trace, investigate, and impact.
    let q_callers = Question {
        symbol: "helperAlpha".into(),
        relationship: Relationship::Callers,
        from: None,
        depth: 1,
        limit: 20,
        compiled: false,
    };
    let t0 = trace_in_db(project.path(), &db, &q_callers).expect("trace baseline");
    assert!(
        t0.rows.iter().any(|r| r.path == "src/caller.ts"),
        "expected caller in baseline trace: {t0:?}"
    );

    let inv_q = Inquiry {
        question: String::new(),
        from: Some("runWork".into()),
        to: Some("helperAlpha".into()),
        follow: Vec::new(),
        depth: 4,
        budget: 1200,
    };
    let i0 = investigate_in_db(project.path(), &db, &inv_q).expect("investigate baseline");
    assert!(
        !i0.paths.is_empty(),
        "expected investigation path in baseline: {i0:?}"
    );

    let imp0 = impact_in_db(project.path(), &db, Path::new("src/lib_a.ts"), 1, 10)
        .expect("impact baseline");
    assert!(
        imp0.hits.iter().any(|h| h.path == "src/caller.ts"),
        "expected caller.ts impacted by lib_a.ts: {imp0:?}"
    );

    // 1. Same-size edit with restored mtime on tsconfig.json (manifest changes @core/* -> lib_b.ts!).
    let cfg_mtime = fs::metadata(&tsconfig)
        .expect("meta")
        .modified()
        .expect("mtime");
    let cfg_len = fs::metadata(&tsconfig).expect("meta").len();
    fs::write(
        &tsconfig,
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@core/*":["src/lib_b.ts"]}}}"#,
    )
    .expect("manifest edit");
    set_mtime(&tsconfig, cfg_mtime);
    assert_eq!(fs::metadata(&tsconfig).expect("meta").len(), cfg_len);

    let s_manifest = synchronize_into(project.path(), &db).expect("resync manifest");
    assert_eq!(s_manifest.indexed, 1, "manifest edit must be reindexed");

    let imp_b = impact_in_db(project.path(), &db, Path::new("src/lib_b.ts"), 1, 10)
        .expect("impact lib_b after manifest edit");
    assert!(
        imp_b.hits.iter().any(|h| h.path == "src/caller.ts"),
        "expected caller.ts impacted by lib_b.ts after manifest edit: {imp_b:?}"
    );

    // 2. Same-size edit with restored mtime on caller.ts removing the call to helperAlpha.
    let caller_mtime = fs::metadata(&caller)
        .expect("meta")
        .modified()
        .expect("mtime");
    let caller_len = fs::metadata(&caller).expect("meta").len();
    let replacement = "import { helperAlpha } from \"@core/x\";\nexport function runWork(): number { return 1234567890123; }\n";
    assert_eq!(replacement.len() as u64, caller_len);
    fs::write(&caller, replacement).expect("caller same-size edit");
    set_mtime(&caller, caller_mtime);

    // Before resync: live hash check must prevent citing stale caller line!
    let t_stale = trace_in_db(project.path(), &db, &q_callers).expect("trace while stale");
    assert!(
        !t_stale
            .rows
            .iter()
            .any(|r| r.path == "src/caller.ts" && r.text.contains("helperAlpha()")),
        "stale trace cited old caller line: {t_stale:?}"
    );
    let i_stale = investigate_in_db(project.path(), &db, &inv_q).expect("investigate while stale");
    assert!(
        i_stale.paths.is_empty(),
        "stale investigation cited removed call path: {i_stale:?}"
    );

    // After resync: index updates cleanly and trace/investigate/impact agree with new source.
    let s_caller = synchronize_into(project.path(), &db).expect("resync caller");
    assert_eq!(s_caller.indexed, 1);
    let t_after = trace_in_db(project.path(), &db, &q_callers).expect("trace after");
    assert!(
        !t_after.rows.iter().any(|r| r.path == "src/caller.ts"),
        "removed call still reported by trace: {t_after:?}"
    );
    let i_after = investigate_in_db(project.path(), &db, &inv_q).expect("investigate after");
    assert!(
        i_after.paths.is_empty(),
        "removed call still reported by investigate: {i_after:?}"
    );
    let found_new = codaris_index::search_in_db(
        project.path(),
        &db,
        "1234567890123",
        5,
        SyncStats::default(),
    )
    .expect("search new");
    assert_eq!(found_new.hits.len(), 1);
}
