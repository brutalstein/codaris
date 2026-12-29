//! `codaris mcp` and the settings a client needs to start it.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

type Outcome = Result<(), Box<dyn std::error::Error + Send + Sync>>;

const USAGE: &str = "usage: codaris mcp [--project <folder>]";
const CONFIG_USAGE: &str =
    "usage: codaris mcp-config [antigravity|claude|codex|cursor|other] [--project <folder>]";

pub fn run(mut args: impl Iterator<Item = OsString>) -> Outcome {
    let mut named = env::var_os("CODARIS_PROJECT");
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if text == "--project" {
            named = Some(args.next().ok_or(USAGE)?);
        } else if let Some(folder) = text.strip_prefix("--project=") {
            named = Some(folder.into());
        } else {
            return Err(USAGE.into());
        }
    }
    codaris_mcp::serve(&start(named.as_deref().map(Path::new))?)?;
    Ok(())
}

fn start(
    named: Option<&Path>,
) -> Result<codaris_mcp::Start, Box<dyn std::error::Error + Send + Sync>> {
    if let Some(named) = named.filter(|named| !named.as_os_str().is_empty()) {
        // Not every client expands `${workspaceFolder}`; what is left of it names nothing.
        if named.to_string_lossy().contains("${") {
            eprintln!(
                "codaris: the client passed {} on unexpanded; looking for the open folder instead",
                named.display()
            );
        } else {
            let project = codaris_core::project_root(named)
                .map_err(|err| format!("--project {}: {err}", named.display()))?;
            return Ok(codaris_mcp::Start::Fixed(project));
        }
    }
    let folder = env::current_dir()?;
    let usable = |folder: &Path| {
        folder
            .canonicalize()
            .is_ok_and(|folder| !codaris_core::is_shared_location(&folder))
    };
    // Claude Code names its project to the servers it starts.
    let told = env::var_os("CLAUDE_PROJECT_DIR").map(PathBuf::from);
    let told = told.filter(|told| !usable(&folder) && told.is_absolute() && usable(told));
    Ok(codaris_mcp::Start::Folder(told.unwrap_or(folder)))
}

pub fn print_config(mut args: impl Iterator<Item = OsString>) -> Outcome {
    let (mut client, mut project) = (None, None);
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        match text.as_str() {
            "--project" => {
                let folder = PathBuf::from(args.next().ok_or(CONFIG_USAGE)?);
                let folder = codaris_core::project_root(&folder)
                    .map_err(|err| format!("--project {}: {err}", folder.display()))?;
                project = Some(codaris_core::display_path(&folder));
            }
            "antigravity" | "claude" | "codex" | "cursor" | "other" if client.is_none() => {
                client = Some(text);
            }
            _ => return Err(CONFIG_USAGE.into()),
        }
    }
    // Editors opened from a dock or a start menu often lack the PATH of a terminal.
    let command = codaris_core::display_path(&env::current_exe()?);
    let client = client.as_deref().unwrap_or("other");
    println!("{}", settings(client, &command, project.as_deref())?);
    eprintln!("{}", whereabouts(client));
    Ok(())
}

fn settings(
    client: &str,
    command: &str,
    project: Option<&str>,
) -> Result<String, serde_json::Error> {
    let mut args = vec!["mcp"];
    if let Some(project) = project {
        args.extend(["--project", project]);
    }
    if client == "codex" {
        // A JSON string is a valid TOML basic string.
        return Ok(format!(
            "[mcp_servers.codaris]\ncommand = {}\nargs = {}",
            serde_json::to_string(command)?,
            serde_json::to_string(&args)?
        ));
    }
    let mut server = serde_json::json!({"command": command, "args": args});
    if let Some(project) = project.filter(|_| client == "antigravity") {
        server["cwd"] = project.into();
    }
    serde_json::to_string_pretty(&serde_json::json!({"mcpServers": {"codaris": server}}))
}

fn whereabouts(client: &str) -> &'static str {
    match client {
        "antigravity" => "Merge this into ~/.gemini/config/mcp_config.json (all projects) or <project>/.agents/mcp_config.json (this project), then refresh the MCP servers. Antigravity may start servers in your home folder: Codaris then asks for the open folder, or the model names it. To fix one project for good, add --project <folder>.",
        "claude" => "Merge this into <project>/.mcp.json, or install the plugin: claude plugin install codaris@codaris-marketplace",
        "codex" => "Add this to ~/.codex/config.toml, or run plugin/scripts/install-codex from the release archive.",
        "cursor" => "Merge this into <project>/.cursor/mcp.json or ~/.cursor/mcp.json.",
        _ => "Merge this into the MCP settings of your client. If it starts servers outside the project, add --project <folder>.",
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_valid_for_paths_with_spaces_and_backslashes() {
        let command = r"C:\Program Files\Codaris\codaris.exe";
        let project = Some(r"D:\my shop");
        let printed = settings("antigravity", command, project).expect("settings");
        let read: serde_json::Value = serde_json::from_str(&printed).expect("JSON");
        let server = &read["mcpServers"]["codaris"];
        assert_eq!(server["command"], command);
        assert_eq!(server["cwd"], r"D:\my shop");
        assert_eq!(server["args"][2], r"D:\my shop");
        let toml = settings("codex", command, None).expect("settings");
        assert!(
            toml.contains(r#"command = "C:\\Program Files\\Codaris\\codaris.exe""#),
            "{toml}"
        );
        assert!(toml.ends_with(r#"args = ["mcp"]"#), "{toml}");
    }

    #[test]
    fn an_unexpanded_placeholder_is_no_project() {
        let start = start(Some(Path::new("${workspaceFolder}"))).expect("a start");
        assert!(matches!(start, codaris_mcp::Start::Folder(_)));
        assert!(super::start(Some(Path::new("/no/such/folder/anywhere"))).is_err());
    }
}
