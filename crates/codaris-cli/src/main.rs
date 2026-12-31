#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![warn(clippy::all)]

mod completions;
mod hook;
mod look;
mod mcp;

use std::env;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

fn main() {
    if let Err(err) = run() {
        match codaris_index::remedy(err.as_ref()) {
            Some(remedy) => eprintln!("codaris: {remedy}"),
            None => eprintln!("codaris: {err}"),
        }
        process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = env::args_os().skip(1);
    let command = args.next().unwrap_or_else(|| OsString::from("help"));
    let cmd_str = command.to_string_lossy();
    // Commands that do not require an active project directory run first.
    match cmd_str.as_ref() {
        "help" | "--help" | "-h" => {
            print_help();
            return Ok(());
        }
        "--version" | "-V" | "version" => {
            println!("codaris {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "completions" => {
            let args: Vec<_> = args.map(|a| a.to_string_lossy().into_owned()).collect();
            completions::run(&args)?;
            return Ok(());
        }
        "look" => {
            let args: Vec<_> = args.map(|a| a.to_string_lossy().into_owned()).collect();
            look::run(&args)?;
            return Ok(());
        }
        "hook" => {
            let args: Vec<_> = args.map(|a| a.to_string_lossy().into_owned()).collect();
            hook::run(&args)?;
            return Ok(());
        }
        // Clients start this one in folders that are no project, so it finds its own.
        "mcp" => {
            mcp::run(args)?;
            return Ok(());
        }
        "mcp-config" => {
            mcp::print_config(args)?;
            return Ok(());
        }
        _ => {}
    }

    let cwd = env::current_dir()?;
    let project = codaris_core::project_root(&cwd)?;
    match cmd_str.as_ref() {
        "claude" => launch_claude(args.collect())?,
        "index" => {
            let stats = codaris_index::synchronize(&project)?;
            codaris_index::embed(&project)?;
            println!(
                "Indexed {} changed, {} unchanged, {} removed, {} skipped (examined {})",
                stats.indexed, stats.unchanged, stats.removed, stats.skipped, stats.examined
            );
            if env::var_os("CODARIS_SYNC_METRICS").is_some() {
                let metrics = serde_json::json!({
                    "examined": stats.examined,
                    "indexed": stats.indexed,
                    "unchanged": stats.unchanged,
                    "removed": stats.removed,
                    "skipped": stats.skipped,
                    "files_read": stats.files_read,
                    "bytes_hashed": stats.bytes_hashed,
                });
                eprintln!("CODARIS_SYNC_METRICS:{metrics}");
            }
            if stats.cloud_only > 0 {
                println!(
                    "{} cloud-only files were not downloaded or indexed; make them available offline to include them",
                    stats.cloud_only
                );
            }
        }
        "overview" => {
            if args.next().is_some() {
                return Err("usage: codaris overview".into());
            }
            let report = codaris_index::overview(&project)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "index-check" => {
            if args.next().is_some() {
                return Err("usage: codaris index-check".into());
            }
            let health = codaris_index::verify_index(&project)?;
            println!(
                "Index integrity: {} (schema {}, {} files, {} documents)",
                health.status, health.schema, health.files, health.documents
            );
        }
        "refresh" => {
            let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();
            if paths.is_empty() {
                return Err("usage: codaris refresh <known-relative-path> ...".into());
            }
            let report = codaris_index::refresh_known_paths(&project, &paths)?;
            println!(
                "Refreshed {} changed, {} unchanged, {} removed; {} unknown (full index required)",
                report.sync.indexed,
                report.sync.unchanged,
                report.sync.removed,
                report.unknown_paths
            );
        }
        "symbols" => {
            let relative = args
                .next()
                .ok_or("usage: codaris symbols <project-relative-file>")?;
            if args.next().is_some() {
                return Err("usage: codaris symbols <project-relative-file>".into());
            }
            let relative = PathBuf::from(relative);
            match codaris_index::inspect_indexed_file(&project, &relative)? {
                Some(result) => {
                    println!(
                        "Language: {}; syntax errors: {}; truncated: {}",
                        result.language, result.has_syntax_errors, result.truncated
                    );
                    for symbol in result.symbols {
                        println!(
                            "{}:{}-{} [{}] {}",
                            relative.display(),
                            symbol.start_line,
                            symbol.end_line,
                            symbol.kind,
                            symbol.name
                        );
                    }
                }
                None => println!("Syntax extraction unavailable for this file type"),
            }
        }
        "find-symbol" => {
            let name = args
                .next()
                .ok_or("usage: codaris find-symbol <exact-name>")?
                .to_string_lossy()
                .into_owned();
            if name.is_empty() || args.next().is_some() {
                return Err("usage: codaris find-symbol <exact-name>".into());
            }
            let result = codaris_index::search_symbols(&project, &name, 20)?;
            for symbol in &result.hits {
                println!(
                    "{}:{}-{} [{}] {} ({})",
                    symbol.path,
                    symbol.start_line,
                    symbol.end_line,
                    symbol.kind,
                    symbol.name,
                    symbol.language
                );
            }
            println!(
                "{} definitions; {} stale discarded",
                result.hits.len(),
                result.stale_results_discarded
            );
            if result.truncated {
                eprintln!(
                    "Symbol search truncated; additional matching candidates were not verified"
                );
            }
        }
        "search" => {
            let query = args
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                return Err("usage: codaris search <search terms>".into());
            }
            let result = codaris_index::search(&project, &query, 10)?;
            for hit in &result.hits {
                println!("{}:{}  {}", hit.path, hit.line, hit.excerpt);
            }
            println!(
                "{} hits; {} changed; {} stale discarded",
                result.hits.len(),
                result.sync.indexed,
                result.stale_results_discarded
            );
        }
        "rank" => {
            let query = args
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                return Err("usage: codaris rank <search terms>".into());
            }
            let report = codaris_index::rank(&project, &query, 10)?;
            for hit in &report.hits {
                println!(
                    "{}:{}  score={:.3}  {}",
                    hit.path, hit.line, hit.score, hit.reason
                );
            }
            println!(
                "{} returned / {} candidates; query: {}",
                report.returned, report.total_candidates, report.query
            );
        }
        "benchmark" => {
            let query = args
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            if query.trim().is_empty() {
                return Err("usage: codaris benchmark <search terms>".into());
            }
            let report = codaris_index::rank(&project, &query, 10)?;
            println!(
                "Benchmark: query='{}', candidates={}, returned={}, top_score={:.3}",
                report.query,
                report.total_candidates,
                report.returned,
                report.hits.first().map(|h| h.score).unwrap_or(0.0)
            );
            for (i, hit) in report.hits.iter().enumerate() {
                println!(
                    "  #{}: {}  score={:.3}  {}",
                    i + 1,
                    hit.path,
                    hit.score,
                    hit.reason
                );
            }
        }
        "blast-radius" => {
            let relative = args
                .next()
                .ok_or("usage: codaris blast-radius <relative-file> [depth:1-3]")?;
            let depth = match args.next() {
                Some(s) => s.to_string_lossy().parse::<usize>()?,
                None => 1,
            };
            if depth == 0 || depth > 3 || args.next().is_some() {
                return Err("usage: codaris blast-radius <relative-file> [depth:1-3]".into());
            }
            let found = codaris_relations::blast_radius(&project, Path::new(&relative), depth, 32)?;
            println!(
                "Blast radius for {} (depth {}): {} impacted files",
                found.changed_file,
                depth,
                found.hits.len()
            );
            for hit in &found.hits {
                println!(
                    "  {}:{} <= {}:{} [depth {}] {} ({})",
                    hit.path,
                    hit.referenced_at_line,
                    hit.definition_path,
                    hit.definition_line,
                    hit.depth,
                    hit.interpretation,
                    hit.provenance
                );
            }
            if found.truncated {
                eprintln!("Blast radius results were truncated");
            }
            if found.stale_evidence_discarded > 0 {
                eprintln!(
                    "Discarded {} stale reference files",
                    found.stale_evidence_discarded
                );
            }
        }
        "context" => {
            let mut budget = 2000;
            let mut as_json = false;
            let mut words = Vec::new();
            while let Some(arg) = args.next() {
                match arg.to_string_lossy().as_ref() {
                    "--budget" => {
                        budget = args
                            .next()
                            .ok_or("--budget needs a number")?
                            .to_string_lossy()
                            .parse()?;
                    }
                    "--json" => as_json = true,
                    word => words.push(word.to_string()),
                }
            }
            let task = words.join(" ");
            if task.trim().is_empty() {
                return Err("usage: codaris context [--budget N] [--json] <task>".into());
            }
            let report = codaris_index::context(&project, &task, budget)?;
            if as_json {
                println!("{}", serde_json::to_string(&report)?);
            } else {
                print!("{}", report.render());
            }
        }
        "locate" => locate(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "architecture" => architecture(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "investigate" => investigate(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "trace" => trace(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "graph-import-scip" => {
            let file = args
                .next()
                .ok_or("usage: codaris graph-import-scip <index.scip>")?;
            if args.next().is_some() {
                return Err("usage: codaris graph-import-scip <index.scip>".into());
            }
            let imported = codaris_relations::import_scip(&project, Path::new(&file))?;
            println!(
                "Imported {} files, {} definitions, {} references ({})",
                imported.documents, imported.definitions, imported.references, imported.source
            );
        }
        "graph-import-lsp" => {
            let file = args
                .next()
                .ok_or("usage: codaris graph-import-lsp <captured.json>")?;
            if args.next().is_some() {
                return Err("usage: codaris graph-import-lsp <captured.json>".into());
            }
            let metadata = std::fs::metadata(&file)?;
            if metadata.len() > 16 * 1024 * 1024 {
                return Err("LSP capture exceeds 16 MiB".into());
            }
            let json = std::fs::read_to_string(file)?;
            let imported = codaris_relations::import_lsp_snapshot(&project, &json)?;
            println!(
                "Imported {} files, {} definitions, {} references ({})",
                imported.documents, imported.definitions, imported.references, imported.source
            );
        }
        "graph-symbol" => {
            const USAGE: &str = "usage: codaris graph-symbol <symbol-id> | --at <relative-file> <line:1-based> <UTF-8-column:0-based>";
            let symbol = args.next().ok_or(USAGE)?.to_string_lossy().into_owned();
            if symbol == "--at" {
                let path = args.next().ok_or(USAGE)?;
                let line = args
                    .next()
                    .ok_or(USAGE)?
                    .to_string_lossy()
                    .parse::<usize>()?;
                let column = args
                    .next()
                    .ok_or(USAGE)?
                    .to_string_lossy()
                    .parse::<usize>()?;
                if args.next().is_some() {
                    return Err(USAGE.into());
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&codaris_relations::symbol_at(
                        &project,
                        Path::new(&path),
                        line,
                        column,
                        64
                    )?)?
                );
            } else {
                if args.next().is_some() {
                    return Err(USAGE.into());
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&codaris_relations::symbol_evidence(
                        &project, &symbol, 64
                    )?)?
                );
            }
        }
        "impact" => {
            let file = args
                .next()
                .ok_or("usage: codaris impact <relative-file> [depth:1-3]")?;
            let depth = match args.next() {
                Some(s) => s.to_string_lossy().parse::<usize>()?,
                None => 1,
            };
            if depth == 0 || depth > 3 || args.next().is_some() {
                return Err("usage: codaris impact <relative-file> [depth:1-3]".into());
            }
            let found = codaris_relations::impact(&project, Path::new(&file), depth, 32)?;
            println!(
                "{} reference-based impacted files from {}",
                found.hits.len(),
                found.source
            );
            for hit in &found.hits {
                println!(
                    "{}:{} <= {}:{} [depth {}] {}",
                    hit.path,
                    hit.referenced_at_line,
                    hit.definition_path,
                    hit.definition_line,
                    hit.depth,
                    hit.interpretation
                );
            }
            if found.truncated {
                eprintln!("Impact results were truncated");
            }
            if found.stale_evidence_discarded > 0 {
                eprintln!(
                    "Discarded {} stale reference files",
                    found.stale_evidence_discarded
                );
            }
        }
        "doctor" => doctor(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "refresh-semantic" => {
            let report = codaris_relations::stale_semantic_report(&project)?;
            println!(
                "Semantic staleness check: {} stale / {} total semantic files",
                report.stale_files.len(),
                report.total_semantic_files
            );
            for stale in &report.stale_files {
                println!("  {}: {}", stale.path, stale.reason);
            }
            if report.stale_files.is_empty() {
                println!("All semantic evidence is current.");
            } else {
                eprintln!(
                    "Reimport SCIP/LSP evidence for {} stale files (codaris graph-import-lsp or graph-import-scip).",
                    report.stale_files.len()
                );
            }
        }
        "status" | "stats" => status(&project, args.map(|a| a.to_string_lossy().into_owned()))?,
        "forget" => {
            if args.next().is_some() {
                return Err("usage: codaris forget".into());
            }
            // The per-project cache only; source files and other projects' indexes are untouched.
            let dir = codaris_core::storage_dir(&project)?;
            codaris_index::invalidate_cached_connection(&dir.join("index.sqlite3"));
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
                println!("Removed the index of this project: {}", dir.display());
            } else {
                println!("No index for this project: {}", dir.display());
            }
        }
        _ => {
            return Err(format!(
                "unknown command: {} (use codaris help)",
                command.to_string_lossy()
            )
            .into())
        }
    }
    Ok(())
}

#[cfg(windows)]
const CLAUDE_BIN_NAME: &str = "claude.exe";
#[cfg(not(windows))]
const CLAUDE_BIN_NAME: &str = "claude";

fn launch_claude(user_args: Vec<OsString>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if env::var_os("CODARIS_CLAUDE_CHILD").is_some() {
        return Err("nested Codaris/Claude launch detected; refusing recursion".into());
    }
    // Invoke Claude itself, not an unofficial client, proxy or API-auth emulator.
    let directory = env::current_dir()?;
    let project = codaris_core::project_root(&directory)?;
    let native_claude = find_native_claude(&project).ok_or_else(|| {
        format!(
            "official native {CLAUDE_BIN_NAME} not found on PATH outside the project; run codaris doctor"
        )
    })?;
    let mut command = Command::new(native_claude);
    if let Some(plugin_dir) = bundled_plugin_dir() {
        command.arg("--plugin-dir").arg(plugin_dir);
    }
    // Ensure the bundled plugin's MCP command finds this same Codaris binary,
    // even when Codaris was invoked using an absolute path rather than via PATH.
    if let Ok(executable) = env::current_exe() {
        if let Some(parent) = executable.parent() {
            let mut paths = vec![parent.to_path_buf()];
            if let Some(path_value) = env::var_os("PATH") {
                paths.extend(env::split_paths(&path_value));
            }
            if let Ok(path_value) = env::join_paths(paths) {
                command.env("PATH", path_value);
            }
        }
    }
    command.args(user_args).env("CODARIS_CLAUDE_CHILD", "1");
    let status = command.status().map_err(|err| {
        format!(
            "cannot launch native {CLAUDE_BIN_NAME}: {err}; install official Claude Code and ensure {CLAUDE_BIN_NAME} is on PATH"
        )
    })?;
    process::exit(status.code().unwrap_or(1));
}

fn bundled_plugin_dir() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("plugin"));
            if let Some(prefix) = parent.parent() {
                candidates.push(prefix.join("share").join("codaris").join("plugin"));
            }
        }
    }
    if let Ok(state) = codaris_core::state_dir() {
        candidates.push(state.join("plugin"));
    }
    candidates.into_iter().find(|directory| {
        directory
            .join(".claude-plugin")
            .join("plugin.json")
            .is_file()
    })
}

fn status(
    project: &Path,
    args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut as_json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => as_json = true,
            _ => return Err("usage: codaris status [--json]".into()),
        }
    }
    let storage = codaris_core::storage_dir(project)?;
    let db = storage.join("index.sqlite3");
    let index_exists = db.is_file();
    let index_bytes = std::fs::metadata(&db).map(|m| m.len()).unwrap_or(0);
    if as_json {
        let payload = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "project": codaris_core::display_path(project),
            "storage_dir": codaris_core::display_path(&storage),
            "index_exists": index_exists,
            "index_bytes": index_bytes,
            "token_savings": "not measured per session; study results are in docs/EVIDENCE.md",
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!("Project: {}", project.display());
        println!("Index: {}", storage.display());
        println!("Token savings: not measured per session; study results are in docs/EVIDENCE.md");
    }
    Ok(())
}

fn doctor(
    project: &Path,
    args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut as_json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => as_json = true,
            _ => return Err("usage: codaris doctor [--json]".into()),
        }
    }
    let storage = codaris_core::storage_dir(project).ok();
    let db = storage.as_ref().map(|d| d.join("index.sqlite3"));
    let index_present = db.as_ref().is_some_and(|p| p.is_file());
    let index_bytes = db
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0);
    let plugin_dir = bundled_plugin_dir();
    let available = find_native_claude(project).is_some();
    let api_key_set = env::var_os("ANTHROPIC_API_KEY").is_some();
    let mut warnings = Vec::new();
    if api_key_set {
        warnings.push("ANTHROPIC_API_KEY is set and may override subscription authentication. Value intentionally hidden.");
    }
    let shared = codaris_core::is_shared_location(project);
    if shared {
        warnings.push("This folder is not a project (home, a filesystem root or a program folder). Run codaris inside the project; for an MCP client see codaris mcp-config.");
    }
    let engine = "SQLite/FTS5, Tree-sitter (12 languages), TS/JS/Python/Rust/Go/Java/Kotlin/C#/C/C++/PHP/Ruby static binder, optional imported SCIP/LSP references";
    let limitations = "no live LSP service; typed call graphs cover TS/JS/Python/Rust/Go/Java/Kotlin/C#/C/C++/PHP/Ruby only; see docs/EVIDENCE.md for measured results";

    if as_json {
        let payload = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "os": env::consts::OS,
            "arch": env::consts::ARCH,
            "project_root": codaris_core::display_path(project),
            "storage_dir": storage.as_ref().map(|v| codaris_core::display_path(v)),
            "index_present": index_present,
            "index_bytes": index_bytes,
            "bundled_plugin_dir": plugin_dir.as_ref().map(|v| codaris_core::display_path(v)),
            "native_claude_found": available,
            "anthropic_api_key_set": api_key_set,
            "warnings": warnings,
            "engine": engine,
            "limitations": limitations,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    println!(
        "Codaris native diagnostics ({}/{})",
        env::consts::OS,
        env::consts::ARCH
    );
    println!("Project root: {}", codaris_core::display_path(project));
    println!(
        "Local index storage: {}",
        storage
            .as_ref()
            .map(|v| codaris_core::display_path(v))
            .unwrap_or_else(|| "unavailable".into())
    );
    println!(
        "Bundled plugin: {}",
        if let Some(dir) = plugin_dir {
            format!("present ({})", codaris_core::display_path(&dir))
        } else {
            "missing (install via marketplace or release archive)".into()
        }
    );
    println!(
        "Native Claude CLI ({CLAUDE_BIN_NAME}): {}",
        if available { "found" } else { "not found" }
    );
    if api_key_set {
        eprintln!("WARNING: ANTHROPIC_API_KEY is set and may override subscription authentication. Value intentionally hidden.");
    }
    if shared {
        eprintln!("WARNING: this folder is not a project (home, a filesystem root or a program folder). Run codaris inside the project; for an MCP client see codaris mcp-config.");
    }
    println!("Index engine: {engine}");
    println!("Limitations: {limitations}");
    Ok(())
}

const LOCATE_USAGE: &str = "usage: codaris locate [--limit N] [--json] <report...>, or - to read the report from standard input";

/// The functions a problem report most likely wants changed.
fn locate(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (mut limit, mut as_json, mut words) = (10, false, Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--limit" => limit = args.next().ok_or(LOCATE_USAGE)?.parse()?,
            "--json" => as_json = true,
            _ => words.push(arg),
        }
    }
    let mut report = words.join(" ");
    if report == "-" {
        // As much as anyone writes into an issue.
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(1 << 20)
            .read_to_end(&mut bytes)?;
        report = String::from_utf8_lossy(&bytes).into_owned();
    }
    if report.trim().is_empty() || !(1..=100).contains(&limit) {
        return Err(LOCATE_USAGE.into());
    }
    let found = codaris_index::locate(project, &report, limit)?;
    if as_json {
        println!("{}", serde_json::to_string(&found)?);
    } else {
        print!("{}", found.render());
    }
    Ok(())
}

const TRACE_USAGE: &str = "usage: codaris trace <callers|callees|references|implementations|impact> <name|Owner.name|path:line> [--depth N] [--limit N] [--compiled] [--json]\n       codaris trace path <from> <to>";

fn trace(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use codaris_relations::{Question, Relationship, MAX_STEPS};
    let relationship = args.next().and_then(|word| Relationship::parse(&word));
    let relationship = relationship.ok_or(TRACE_USAGE)?;
    let far = relationship == Relationship::Path;
    let (mut names, mut as_json) = (Vec::new(), false);
    let mut question = Question {
        symbol: String::new(),
        relationship,
        from: None,
        depth: if far { MAX_STEPS } else { 1 },
        limit: 40,
        compiled: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--depth" => question.depth = args.next().ok_or(TRACE_USAGE)?.parse()?,
            "--limit" => question.limit = args.next().ok_or(TRACE_USAGE)?.parse()?,
            "--compiled" => question.compiled = true,
            "--json" => as_json = true,
            _ => names.push(arg),
        }
    }
    question.symbol = names.pop().ok_or(TRACE_USAGE)?;
    question.from = names.pop();
    if far != question.from.is_some() || !names.is_empty() {
        return Err(TRACE_USAGE.into());
    }
    let answer = codaris_relations::trace(project, &question)?;
    if as_json {
        println!("{}", serde_json::to_string(&answer)?);
    } else {
        print!("{}", answer.render());
    }
    Ok(())
}

const INVESTIGATE_USAGE: &str = "usage: codaris investigate [--from <name|Owner.name|path:line>] [--to <…>] [--follow call,extends,dispatch,passes] [--depth N] [--budget N] [--json] [question...]\n       a question is needed unless both --from and --to are given";

/// How definitions are connected over several steps.
fn investigate(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use codaris_relations::{Inquiry, Via, MAX_BUDGET, MAX_STEPS};
    let (mut words, mut as_json) = (Vec::new(), false);
    let mut inquiry = Inquiry {
        question: String::new(),
        from: None,
        to: None,
        follow: Vec::new(),
        depth: 5,
        budget: 1200,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(INVESTIGATE_USAGE);
        match arg.as_str() {
            "--from" => inquiry.from = Some(value()?),
            "--to" => inquiry.to = Some(value()?),
            "--depth" => inquiry.depth = value()?.parse()?,
            "--budget" => inquiry.budget = value()?.parse()?,
            "--follow" => {
                let kinds: Option<Vec<Via>> = value()?.split(',').map(Via::parse).collect();
                inquiry.follow = kinds.ok_or(INVESTIGATE_USAGE)?;
            }
            "--json" => as_json = true,
            _ => words.push(arg),
        }
    }
    inquiry.question = words.join(" ");
    let known = inquiry.from.is_some() && inquiry.to.is_some();
    let in_range =
        (1..=MAX_STEPS).contains(&inquiry.depth) && (100..=MAX_BUDGET).contains(&inquiry.budget);
    if !in_range || !known && inquiry.question.trim().is_empty() {
        return Err(INVESTIGATE_USAGE.into());
    }
    let found = codaris_relations::investigate(project, &inquiry)?;
    if as_json {
        println!("{}", serde_json::to_string(&found)?);
    } else {
        print!("{}", found.render());
    }
    Ok(())
}

fn print_help() {
    println!(
        "Codaris v{} - native, local-first code retrieval for coding agents",
        env!("CARGO_PKG_VERSION")
    );
    println!("  codaris claude [CLAUDE_ARGS...]  Start official Claude Code in this terminal");
    println!("  codaris index                    Reconcile project lexical index");
    println!("  codaris hook <session-start|prompt|settings>  Opt-in Claude Code hooks: map at start, named code per prompt");
    println!("  codaris look <github-address>    Keep a GitHub repository here for reading: copy, index, map");
    println!(
        "  codaris look <owner/name> <question...>  Ask a saved repository; also --update, --remove"
    );
    println!("  codaris overview                 Bounded, source-verified project inventory");
    println!("  codaris architecture [part|question] [--budget N] [--json]  Parts of the project, their interfaces and dependencies");
    println!("  codaris search <terms...>        Search matching code and line evidence");
    println!(
        "  codaris rank <terms...>          Rank files by BM25 + definition + call-site (no LLM)"
    );
    println!("  codaris benchmark <terms...>     Rank with benchmark summary line");
    println!(
        "  codaris blast-radius <file> [depth]  Blast radius from a changed file (semantic graph)"
    );
    println!("  codaris context <task> [--budget N] [--json]  Definitions, call sites or tests for a task");
    println!("  codaris locate <report>|- [--limit N] [--json]  Functions a problem report most likely wants changed");
    println!("  codaris investigate --from <symbol> --to <symbol> | <question>  How definitions are connected over several steps (TS/JS/Python; the others with both ends)");
    println!("  codaris trace <relationship> <symbol>  Callers, callees, references, implementations, impact or path (TS/JS/Python/Rust/Go/Java/Kotlin/C#/C/C++/PHP/Ruby)");
    println!("  codaris symbols <relative-file>  Parse definitions with Tree-sitter");
    println!("  codaris find-symbol <exact-name>  Search persistent project definitions");
    println!("  codaris graph-import-scip <file> Import bounded SCIP protobuf references");
    println!("  codaris graph-import-lsp <file>  Import normalized captured LSP references");
    println!("  codaris impact <relative-file> [depth:1-3]  Find reference-backed file impact");
    println!("  codaris refresh-semantic          Detect stale semantic evidence needing reimport");
    println!("  codaris graph-symbol <symbol-id> Show imported definition/reference sites");
    println!("  codaris graph-symbol --at <file> <line> <column> Resolve imported identity (1-based line, UTF-8 byte column)");
    println!("  codaris refresh <paths...>       Refresh known relative files without a full scan");
    println!("  codaris doctor [--json]          Check local integration and system");
    println!(
        "  codaris status [--json]          Show current project and index location (alias: stats)"
    );
    println!("  codaris completions <shell>      Generate shell completions (bash, zsh, fish, powershell)");
    println!("  codaris index-check              Verify index integrity");
    println!("  codaris forget                   Delete this project's cached indexes");
    println!("  codaris mcp [--project <folder>] Start MCP stdio server; without a folder: the client's open folder");
    println!("  codaris mcp-config [client]      Print the MCP settings for antigravity, cursor, claude, codex or any other client");
    println!("  codaris version | -V             Print build version");
}

/// Search explicit, absolute PATH directories only. Windows' default executable search
/// includes the current working directory, which may be an untrusted source repository.
/// Never launch a project-local `claude` binary just because it shadows an official binary.
fn find_native_claude(project: &Path) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let this_exe = env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let canonical_project = project.canonicalize().ok()?;
    for directory in env::split_paths(&path) {
        if !directory.is_absolute() {
            continue;
        }
        let candidate = directory.join(CLAUDE_BIN_NAME);
        let Ok(resolved) = candidate.canonicalize() else {
            continue;
        };
        if !codaris_core::is_executable_file(&resolved) || resolved.starts_with(&canonical_project)
        {
            continue;
        }
        if this_exe.as_ref() == Some(&resolved) {
            continue;
        }
        return Some(resolved);
    }
    None
}

fn architecture(
    project: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use codaris_index::architecture::{architecture, Direction, Request, MAX_BUDGET, MIN_BUDGET};
    const USAGE: &str = "usage: codaris architecture [--direction both|uses|used-by] [--budget 200..16000] [--json] [part, folder, file, package or question]";
    let (mut request, mut budget, mut json) = (Request::default(), 2000, false);
    let mut words = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--direction" => {
                request.direction = args
                    .next()
                    .and_then(|w| Direction::parse(&w))
                    .ok_or(USAGE)?;
            }
            "--budget" => budget = args.next().ok_or(USAGE)?.parse()?,
            "--json" => json = true,
            flag if flag.starts_with("--") => return Err(USAGE.into()),
            _ => words.push(arg),
        }
    }
    if !(MIN_BUDGET..=MAX_BUDGET).contains(&budget) {
        return Err(USAGE.into());
    }
    request.about = (!words.is_empty()).then(|| words.join(" "));
    let found = architecture(project, &request)?;
    if json {
        println!("{}", found.json(budget));
    } else {
        print!("{}", found.render(budget));
    }
    Ok(())
}
