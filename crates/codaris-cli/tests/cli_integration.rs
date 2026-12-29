#![allow(clippy::expect_used)]

use std::io::Write;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn codaris_bin() -> std::path::PathBuf {
    std::env::var("CODARIS_CLI_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_BIN_EXE_codaris")).to_path_buf())
}

fn run_codaris(args: &[&str], cwd: &std::path::Path) -> std::process::Output {
    // Isolate the index store on all operating systems so tests never touch the real user profile.
    let state = std::env::temp_dir().join(format!("codaris-cli-tests-{}", std::process::id()));
    Command::new(codaris_bin())
        .args(args)
        .current_dir(cwd)
        .env("CODARIS_STATE_DIR", &state)
        .env("LOCALAPPDATA", &state)
        .output()
        .expect("failed to run codaris")
}

#[test]
fn help_prints_usage() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_codaris(&["help"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("Codaris v"));
    assert!(stdout.contains("codaris index"));
    assert!(stdout.contains("codaris search"));
}

#[test]
fn version_prints_version() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_codaris(&["version"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_command_errors() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_codaris(&["notacommand"], tmp.path());
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("unknown command"));
}

#[test]
fn index_creates_database() {
    let tmp = TempDir::new().expect("temp dir");
    // Write a small Rust file to index
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/lib.rs"),
        "pub fn hello() -> u32 {\n    42\n}\n",
    )
    .expect("write file");
    // Initialize git repo so project_root works
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    let out = run_codaris(&["index"], tmp.path());
    assert!(out.status.success(), "index failed: {:?}", out);
}

#[test]
fn search_returns_hits() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub fn poll_proceed(cx: u32) -> u32 {\n    cx + 1\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_codaris(&["index"], tmp.path());
    let out = run_codaris(&["search", "poll_proceed"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("poll_proceed"));
}

#[test]
fn find_symbol_returns_definition() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub struct Analysis {\n    pub field: u32,\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_codaris(&["index"], tmp.path());
    let out = run_codaris(&["find-symbol", "Analysis"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("Analysis"));
}

#[test]
fn context_returns_evidence() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub fn poll_proceed(cx: u32) -> u32 {\n    cx + 1\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_codaris(&["index"], tmp.path());
    let out = run_codaris(&["context", "who calls poll_proceed"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    assert!(stdout.contains("intent:"));
}

#[test]
fn context_json_output() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    std::fs::write(
        tmp.path().join("src/main.rs"),
        "pub fn poll_proceed(cx: u32) -> u32 {\n    cx + 1\n}\n",
    )
    .expect("write file");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    run_codaris(&["index"], tmp.path());
    let out = run_codaris(&["context", "--json", "poll_proceed"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert!(parsed.get("intent").is_some());
    assert!(parsed.get("evidence").is_some());
}

#[test]
fn status_prints_project_info() {
    let tmp = TempDir::new().expect("temp dir");
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    let out = run_codaris(&["status"], tmp.path());
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Project:"));
}

/// Runs a command with text on its standard input and returns what it printed.
fn ask(args: &[&str], cwd: &std::path::Path, input: &str) -> std::process::Output {
    let state = std::env::temp_dir().join(format!("codaris-cli-tests-{}", std::process::id()));
    let mut child = Command::new(codaris_bin())
        .args(args)
        .current_dir(cwd)
        .env("CODARIS_STATE_DIR", &state)
        .env("LOCALAPPDATA", &state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(input.as_bytes()).expect("write");
    drop(stdin);
    child.wait_with_output().expect("output")
}

/// The command and the MCP server name the same functions for a pasted report.
#[test]
fn a_pasted_report_gets_the_same_suspects_from_the_command_and_the_server() {
    let tmp = TempDir::new().expect("temp dir");
    let files = [
        ("src/cart.ts", "import { round } from './money';\n\nexport class Cart {\n  constructor(private items: number[]) {}\n\n  totalPrice(discount: number): number {\n    const sum = this.items.reduce((a, b) => a + b, 0);\n    return round(sum - discount);\n  }\n\n  clear(): void {\n    this.items = [];\n  }\n}\n"),
        ("src/money.ts", "export function round(value: number): number {\n  return Math.floor(value);\n}\n\nexport const format = (value: number): string => {\n  return `$${value}`;\n};\n"),
        ("src/log.ts", "export function info(text: string): void {\n  console.log(text);\n}\n"),
    ];
    std::fs::create_dir_all(tmp.path().join("src")).expect("create src");
    for (path, text) in files {
        std::fs::write(tmp.path().join(path), text).expect("write file");
    }
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .expect("git init");
    let report = "Cart total is one cent too low when a discount is used\n\nSteps to reproduce: put two items of 9.99 into the cart and call `totalPrice` with a discount of 0.01. The total price that comes back is rounded down instead of to the nearest value. I expected the cart to show the exact sum less the discount, as it did in the last release.";
    let out = ask(&["locate", "--json", "-"], tmp.path(), report);
    assert!(out.status.success(), "{out:?}");
    let found: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let first = &found["functions"][0];
    assert_eq!(first["path"], "src/cart.ts");
    assert_eq!(first["name"], "Cart.totalPrice");
    assert_eq!(
        (&first["start_line"], &first["end_line"]),
        (&6.into(), &9.into())
    );
    assert!(first["reasons"].as_array().is_some_and(|r| !r.is_empty()));
    let relations = first["relations"].as_array().expect("relations");
    assert!(
        relations
            .iter()
            .any(|r| r["relation"] == "calls" && r["name"] == "round"),
        "{first}"
    );
    let text = ask(&["locate", report], tmp.path(), "");
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(
        text.contains("\n1. src/cart.ts:6-9 Cart.totalPrice - "),
        "{text}"
    );
    assert!(text.contains("not a confirmed cause"), "{text}");

    let call = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"codaris_context","arguments":{"task":report,"budget_tokens":1200,"format":"json"}}});
    let out = ask(&["mcp"], tmp.path(), &format!("{call}\n"));
    let lines = String::from_utf8_lossy(&out.stdout).into_owned();
    let answer: serde_json::Value =
        serde_json::from_str(lines.lines().next().expect("answer")).expect("only JSON-RPC");
    let body = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let body: serde_json::Value = serde_json::from_str(body).expect("json");
    let suspects = body["suspects"].as_array().expect("suspects");
    assert!(!suspects.is_empty(), "{body}");
    for (ours, theirs) in suspects
        .iter()
        .zip(found["functions"].as_array().expect("list"))
    {
        assert_eq!(
            (&ours["path"], &ours["name"]),
            (&theirs["path"], &theirs["name"])
        );
    }

    let none = ask(&["locate"], tmp.path(), "");
    assert!(!none.status.success());
    assert!(String::from_utf8_lossy(&none.stderr).contains("usage: codaris locate"));
}

fn run_hook(event: &str, input: &serde_json::Value) -> String {
    let state = std::env::temp_dir().join(format!("codaris-hook-tests-{}", std::process::id()));
    let mut child = Command::new(codaris_bin())
        .args(["hook", event])
        .env("CODARIS_STATE_DIR", &state)
        .env("LOCALAPPDATA", &state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run codaris");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin
        .write_all(input.to_string().as_bytes())
        .expect("write");
    drop(stdin);
    let out = child.wait_with_output().expect("wait");
    assert!(out.status.success(), "a hook must never fail");
    String::from_utf8(out.stdout).expect("utf-8")
}

fn context_of(stdout: &str, event: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(stdout).expect("JSON");
    let output = &value["hookSpecificOutput"];
    assert_eq!(output["hookEventName"], event);
    output["additionalContext"]
        .as_str()
        .expect("context")
        .to_owned()
}

#[test]
fn hooks_add_a_map_and_named_code_only_in_a_repository() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::write(
        tmp.path().join("lib.rs"),
        "pub fn load_state() -> u32 { 1 }\n",
    )
    .expect("write");
    let cwd = tmp.path().to_string_lossy().into_owned();
    let start = serde_json::json!({"cwd": cwd, "source": "startup"});
    assert_eq!(run_hook("session-start", &start), "", "not a repository");

    std::fs::create_dir(tmp.path().join(".git")).expect("git");
    let map = context_of(&run_hook("session-start", &start), "SessionStart");
    assert!(map.contains("# Code map"), "{map}");

    let ask = |prompt: &str| run_hook("prompt", &serde_json::json!({"cwd": cwd, "prompt": prompt}));
    let found = context_of(&ask("where is `load_state` defined"), "UserPromptSubmit");
    assert!(found.contains("lib.rs:1"), "{found}");
    std::fs::write(
        tmp.path().join("state.py"),
        "def synchronize():\n    pass\n",
    )
    .expect("write");
    let plain = context_of(
        &ask("resynchronized? who calls synchronize"),
        "UserPromptSubmit",
    );
    assert!(plain.contains("state.py:1"), "{plain}");
    for silent in [
        "devam et",
        "teşekkürler",
        "/clear",
        "fix `no_such_name`",
        "",
    ] {
        assert_eq!(ask(silent), "", "{silent}");
    }
    assert_eq!(run_hook("prompt", &serde_json::json!(null)), "");
}

#[test]
fn hook_settings_name_this_executable() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_codaris(&["hook", "settings"], tmp.path());
    assert!(out.status.success());
    let settings: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let handler = &settings["hooks"]["UserPromptSubmit"][0]["hooks"][0];
    assert_eq!(handler["args"], serde_json::json!(["hook", "prompt"]));
    assert!(handler["command"]
        .as_str()
        .is_some_and(|c| c.contains("codaris")));
}

#[test]
fn doctor_status_json_and_shell_completions_work() {
    let tmp = TempDir::new().expect("temp dir");
    std::fs::write(tmp.path().join("main.rs"), "fn main() {}\n").expect("write");

    let ver = run_codaris(&["-V"], tmp.path());
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout).starts_with("codaris "));

    let doc = run_codaris(&["doctor", "--json"], tmp.path());
    assert!(
        doc.status.success(),
        "{}",
        String::from_utf8_lossy(&doc.stderr)
    );
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).expect("doctor JSON");
    assert_eq!(doc_json["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc_json["os"], std::env::consts::OS);
    assert!(doc_json["project_root"].is_string());

    let st = run_codaris(&["status", "--json"], tmp.path());
    assert!(
        st.status.success(),
        "{}",
        String::from_utf8_lossy(&st.stderr)
    );
    let st_json: serde_json::Value = serde_json::from_slice(&st.stdout).expect("status JSON");
    assert_eq!(st_json["version"], env!("CARGO_PKG_VERSION"));
    assert!(st_json["index_exists"].is_boolean());

    for shell in ["bash", "zsh", "fish", "powershell"] {
        let comp = run_codaris(&["completions", shell], tmp.path());
        assert!(comp.status.success(), "completions {shell} failed");
        let text = String::from_utf8_lossy(&comp.stdout);
        assert!(text.contains("codaris"), "completions {shell} empty");
        assert!(
            text.contains("investigate"),
            "completions {shell} missing subcommands"
        );
    }

    let bad = run_codaris(&["completions", "cmd"], tmp.path());
    assert!(!bad.status.success());
}

/// Starts `codaris mcp` the way an editor does that knows nothing of the open project, and
/// returns what it answers to one question.
fn ask_from_home(args: &[&str], question: serde_json::Value) -> (serde_json::Value, String) {
    let home = TempDir::new().expect("home");
    std::fs::write(home.path().join("private.txt"), "weigh_parcel secret\n").expect("private");
    let state = home.path().join("state");
    let mut child = Command::new(codaris_bin())
        .arg("mcp")
        .args(args)
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("CODARIS_STATE_DIR", &state)
        .env_remove("CODARIS_PROJECT")
        .env_remove("CLAUDE_PROJECT_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("server");
    let call = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":question});
    writeln!(child.stdin.take().expect("stdin"), "{call}").expect("asked");
    let out = child.wait_with_output().expect("answered");
    let indexed = state.join("indexes").exists();
    let answer = serde_json::from_slice(&out.stdout).expect("one answer");
    (answer, format!("indexed={indexed}"))
}

#[test]
fn mcp_in_a_home_folder_reads_nothing_there_and_finds_a_named_project() {
    let project = TempDir::new().expect("project");
    std::fs::create_dir(project.path().join(".git")).expect("git");
    std::fs::write(project.path().join("main.rs"), "fn weigh_parcel() {}\n").expect("source");
    let folder = project.path().to_string_lossy().into_owned();
    let find = |arguments| serde_json::json!({"name":"codaris_search","arguments":arguments});

    let (lost, indexed) = ask_from_home(&[], find(serde_json::json!({"query":"weigh_parcel"})));
    assert_eq!(lost["result"]["isError"], true, "{lost}");
    assert!(lost.to_string().contains("NOT an empty project"), "{lost}");
    assert_eq!(
        indexed, "indexed=false",
        "the home folder must not be indexed"
    );

    let named = serde_json::json!({"query":"weigh_parcel","project":folder});
    let (found, _) = ask_from_home(&[], find(named));
    assert!(found.to_string().contains("main.rs"), "{found}");

    let query = serde_json::json!({"query":"weigh_parcel"});
    let (fixed, _) = ask_from_home(&["--project", &folder], find(query));
    assert!(fixed.to_string().contains("main.rs"), "{fixed}");
}

#[test]
fn mcp_config_prints_settings_that_name_this_binary() {
    let tmp = TempDir::new().expect("temp dir");
    let out = run_codaris(&["mcp-config", "antigravity"], tmp.path());
    assert!(out.status.success());
    let printed: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let command = printed["mcpServers"]["codaris"]["command"].as_str();
    assert!(std::path::Path::new(command.expect("command")).is_absolute());
    assert!(String::from_utf8_lossy(&out.stderr).contains("mcp_config.json"));
    assert!(!run_codaris(&["mcp-config", "nonsense"], tmp.path())
        .status
        .success());
}
