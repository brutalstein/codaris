//! Tool argument validation, formatting helpers, and specialized tool handlers.

use crate::schema::{MAX_TASK_BYTES, REPOSITORY_TOOLS};
use crate::transport::{error, success};
use serde_json::{json, Value};
use std::path::PathBuf;

/// Execution errors are intentionally stable, bounded and devoid of local
/// absolute paths, usernames, credential strings, or raw SQLite diagnostics.
/// A model can use built-in file tools if Codaris is unavailable. Detailed OS
/// errors must never be interpolated into MCP responses.
/// The cause goes to stderr, where the user can read it in the client's server log.
pub(crate) fn failed(id: Value, kind: &'static str, cause: &dyn std::fmt::Display) -> Value {
    let cause = cause.to_string();
    eprintln!("codaris: {kind} failed: {cause}");
    let mut answer = unavailable(id, kind);
    // Nothing else tells the user why no question is answered any more.
    if DAMAGED.iter().any(|sign| cause.contains(sign)) {
        if let Some(Value::String(text)) = answer.pointer_mut("/result/content/0/text") {
            text.push_str(" The index of this project is damaged: tell the user that `codaris forget` and then `codaris index`, run in the project, make a new one.");
        }
    }
    answer
}

/// How a damaged index is told, by SQLite and by Codaris itself.
const DAMAGED: [&str; 6] = [
    "no such table",
    "no such column",
    "invalid utf-8 sequence",
    "database disk image is malformed",
    "file is not a database",
    "index cache is corrupt",
];

pub(crate) fn unavailable(id: Value, kind: &'static str) -> Value {
    success(
        id,
        json!({
            "content": [{"type":"text",
              "text":format!("Codaris {kind} unavailable. Use the built-in Read/Grep/Glob; verify source directly. No project file was changed by this lookup.")}],
            "isError":true
        }),
    )
}

pub(crate) fn compact_format(request: &Value) -> Option<bool> {
    match request.pointer("/params/arguments/format") {
        None => Some(false),
        Some(Value::String(format)) if format == "json" => Some(false),
        Some(Value::String(format)) if format == "compact" => Some(true),
        _ => None,
    }
}

/// Validate an optional bounded integer argument (rejecting wrong types and out-of-range values).
pub(crate) fn bounded_usize_arg(
    args: Option<&Value>,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Option<usize> {
    match args.and_then(|v| v.get(key)) {
        None => Some(default),
        Some(value) => usize::try_from(value.as_u64()?)
            .ok()
            .filter(|n| (min..=max).contains(n)),
    }
}

pub(crate) fn report_payload(mut report: Value, compact: bool) -> String {
    if compact {
        if report.get("sync") == Some(&json!(codaris_index::SyncStats::default())) {
            report["sync"] = json!(0);
        }
        if let Some(hits) = report.get_mut("hits").and_then(Value::as_array_mut) {
            let columns: Vec<String> = hits
                .first()
                .and_then(Value::as_object)
                .map(|hit| hit.keys().cloned().collect())
                .unwrap_or_default();
            *hits = hits
                .iter()
                .map(|hit| Value::Array(columns.iter().map(|column| hit[column].clone()).collect()))
                .collect();
            report["columns"] = json!(columns);
        }
    }
    serde_json::to_string(&report).unwrap_or_default()
}

/// The copy a call asks about with `repo`. Only saved repositories: a call never fetches one.
/// Only applies to `tools/call` requests with a request `id` (never notifications).
pub(crate) fn saved_repository(request: &Value) -> Result<Option<PathBuf>, Value> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return Ok(None);
    }
    let Some(id) = request.get("id").cloned() else {
        return Ok(None);
    };
    let Some(asked) = request.pointer("/params/arguments/repo") else {
        return Ok(None);
    };
    let tool = request.pointer("/params/name").and_then(Value::as_str);
    if !tool.is_some_and(|tool| REPOSITORY_TOOLS.contains(&tool)) {
        return Err(error(id, -32602, "this tool does not take repo"));
    }
    let named = asked.as_str().and_then(codaris_core::Repository::parse);
    let Some((repository, _)) = named else {
        return Err(error(id, -32602, "repo must be owner/name on GitHub"));
    };
    match repository.directory() {
        Ok(directory) if repository.is_saved() => match directory.canonicalize() {
            Ok(canonical) => Ok(Some(canonical)),
            Err(_) => Err(unavailable(id, "saved repository")),
        },
        _ => Err(success(
            id,
            json!({"content":[{"type":"text","text":format!(
                "{repository} is not saved here. The user can fetch and index it with: codaris look {repository}"
            )}],"isError":true}),
        )),
    }
}

/// Answers `codaris_trace` after protocol validation.
pub(crate) fn execute_trace(
    id: Value,
    given: &Value,
    run: impl FnOnce(
        &codaris_relations::Question,
    ) -> codaris_relations::Result<codaris_relations::Answer>,
) -> Value {
    use codaris_relations::{Question, Relationship, MAX_ROWS, MAX_STEPS};
    let text = |key: &str| match given.get(key) {
        None => Some(None),
        Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 500 => Some(Some(s.clone())),
        Some(_) => None,
    };
    let number = |key: &str, default: usize, most: usize| match given.get(key) {
        None => Some(default),
        Some(n) => usize::try_from(n.as_u64()?)
            .ok()
            .filter(|n| (1..=most).contains(n)),
    };
    let switch = |key: &str| given.get(key).map_or(Some(false), Value::as_bool);
    let read = || {
        let relationship = Relationship::parse(&text("relationship")??)?;
        let far = relationship == Relationship::Path;
        let from = text("from")?;
        if far != from.is_some() {
            return None;
        }
        let as_json = match text("format")?.as_deref() {
            None | Some("text") => false,
            Some("json") => true,
            Some(_) => return None,
        };
        let question = Question {
            symbol: text("symbol")??,
            relationship,
            from,
            depth: number("depth", if far { MAX_STEPS } else { 1 }, MAX_STEPS)?,
            limit: number("limit", 40, MAX_ROWS)?,
            compiled: switch("compiled")?,
        };
        Some((question, as_json))
    };
    let Some((question, as_json)) = read() else {
        return error(
            id,
            -32602,
            "symbol and relationship are required; from is required for path and only taken there; depth 1-8, limit 1-5000",
        );
    };
    match run(&question) {
        Ok(answer) => {
            let payload = match as_json {
                true => serde_json::to_string(&answer).unwrap_or_default(),
                false => answer.render(),
            };
            success(
                id,
                json!({"content":[{"type":"text","text":payload}],"isError":false}),
            )
        }
        Err(_) if question.compiled => success(
            id,
            json!({"content":[{"type":"text","text":
                "No imported SCIP/LSP snapshot to read. Ask again without compiled."}],"isError":true}),
        ),
        Err(cause) => failed(id, "trace", &cause),
    }
}

/// Answers `codaris_architecture` after protocol validation.
pub(crate) fn execute_architecture(
    id: Value,
    given: &Value,
    run: impl FnOnce(
        &codaris_index::architecture::Request,
    ) -> codaris_relations::Result<codaris_index::architecture::Architecture>,
) -> Value {
    use codaris_index::architecture::{Direction, Request, MAX_BUDGET, MIN_BUDGET};
    let read = || {
        let about = match given.get("about") {
            None => None,
            Some(Value::String(s)) if s.len() <= MAX_TASK_BYTES => Some(s.clone()),
            Some(_) => return None,
        };
        let direction = match given.get("direction") {
            None => Direction::Both,
            Some(word) => Direction::parse(word.as_str()?)?,
        };
        let budget = match given.get("budget_tokens") {
            None => 2000,
            Some(n) => usize::try_from(n.as_u64()?)
                .ok()
                .filter(|n| (MIN_BUDGET..=MAX_BUDGET).contains(n))?,
        };
        let as_json = match given.get("format").map(Value::as_str) {
            None | Some(Some("text")) => false,
            Some(Some("json")) => true,
            Some(_) => return None,
        };
        Some((Request { about, direction }, budget, as_json))
    };
    let Some((asked, budget, as_json)) = read() else {
        return error(
            id,
            -32602,
            "about is a text of at most 8000 bytes; direction both, uses or used_by; budget_tokens 200-16000; format text or json",
        );
    };
    match run(&asked) {
        Ok(found) => {
            let payload = match as_json {
                true => found.json(budget),
                false => found.render(budget),
            };
            success(
                id,
                json!({"content":[{"type":"text","text":payload}],"isError":false}),
            )
        }
        Err(cause) => failed(id, "architecture", &cause),
    }
}

/// Answers `codaris_investigate` after protocol validation.
pub(crate) fn execute_investigate(
    id: Value,
    given: &Value,
    run: impl FnOnce(
        &codaris_relations::Inquiry,
    ) -> codaris_relations::Result<codaris_relations::Investigation>,
) -> Value {
    use codaris_relations::{Inquiry, Via, MAX_BUDGET, MAX_STEPS};
    let text = |key: &str, most: usize| match given.get(key) {
        None => Some(None),
        Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= most => Some(Some(s.clone())),
        Some(_) => None,
    };
    let number = |key: &str, default: usize, least: usize, most: usize| match given.get(key) {
        None => Some(default),
        Some(n) => usize::try_from(n.as_u64()?)
            .ok()
            .filter(|n| (least..=most).contains(n)),
    };
    let read = || {
        let as_json = match text("format", 8)?.as_deref() {
            None | Some("text") => false,
            Some("json") => true,
            Some(_) => return None,
        };
        let follow = match given.get("follow") {
            None => Vec::new(),
            Some(kinds) => {
                let kinds = kinds.as_array()?.iter();
                kinds
                    .map(|kind| Via::parse(kind.as_str()?))
                    .collect::<Option<Vec<Via>>>()?
            }
        };
        let inquiry = Inquiry {
            question: text("question", MAX_TASK_BYTES)?.unwrap_or_default(),
            from: text("from", 500)?,
            to: text("to", 500)?,
            follow,
            depth: number("depth", 5, 1, MAX_STEPS)?,
            budget: number("budget_tokens", 1200, 100, MAX_BUDGET)?,
        };
        let known = inquiry.from.is_some() && inquiry.to.is_some();
        (known || !inquiry.question.is_empty()).then_some((inquiry, as_json))
    };
    let Some((inquiry, as_json)) = read() else {
        return error(
            id,
            -32602,
            "question is required unless from and to are both given; follow takes call, extends, dispatch, passes; depth 1-8, budget_tokens 100-8000",
        );
    };
    match run(&inquiry) {
        Ok(found) => {
            let payload = match as_json {
                true => serde_json::to_string(&found).unwrap_or_default(),
                false => found.render(),
            };
            success(
                id,
                json!({"content":[{"type":"text","text":payload}],"isError":false}),
            )
        }
        Err(cause) => failed(id, "investigation", &cause),
    }
}
