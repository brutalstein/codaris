//! Zero-dependency shell completion generators for Bash, Zsh, Fish, and PowerShell.

const SUBCOMMANDS: &[&str] = &[
    "architecture",
    "benchmark",
    "blast-radius",
    "claude",
    "completions",
    "context",
    "doctor",
    "find-symbol",
    "forget",
    "graph-import-lsp",
    "graph-import-scip",
    "graph-symbol",
    "help",
    "hook",
    "impact",
    "index",
    "index-check",
    "investigate",
    "locate",
    "look",
    "mcp",
    "mcp-config",
    "overview",
    "rank",
    "refresh",
    "refresh-semantic",
    "search",
    "stats",
    "status",
    "symbols",
    "trace",
    "version",
];

pub fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if args.len() != 1 {
        return Err("usage: codaris completions <bash|zsh|fish|powershell>".into());
    }
    let script = match args[0].as_str() {
        "bash" => bash(),
        "zsh" => zsh(),
        "fish" => fish(),
        "powershell" | "pwsh" => powershell(),
        other => {
            return Err(format!(
                "unsupported shell `{other}`; expected bash, zsh, fish, or powershell"
            )
            .into());
        }
    };
    print!("{script}");
    Ok(())
}

fn bash() -> String {
    let cmds = SUBCOMMANDS.join(" ");
    format!(
        r#"_codaris_completions() {{
    local cur prev
    cur="${{COMP_WORDS[COMP_CWORD]}}"
    prev="${{COMP_WORDS[COMP_CWORD-1]}}"
    if [[ ${{COMP_CWORD}} -eq 1 ]]; then
        COMPREPLY=( $(compgen -W "{cmds}" -- "${{cur}}") )
        return 0
    fi
    case "${{COMP_WORDS[1]}}" in
        completions)
            COMPREPLY=( $(compgen -W "bash zsh fish powershell" -- "${{cur}}") )
            ;;
        hook)
            COMPREPLY=( $(compgen -W "session-start prompt settings" -- "${{cur}}") )
            ;;
        trace)
            if [[ ${{COMP_CWORD}} -eq 2 ]]; then
                COMPREPLY=( $(compgen -W "callers callees references implementations impact path" -- "${{cur}}") )
            else
                COMPREPLY=( $(compgen -W "--from --depth --limit --compiled --json" -- "${{cur}}") )
            fi
            ;;
        doctor|status|stats)
            COMPREPLY=( $(compgen -W "--json" -- "${{cur}}") )
            ;;
        mcp)
            COMPREPLY=( $(compgen -W "--project" -- "${{cur}}") )
            ;;
        mcp-config)
            COMPREPLY=( $(compgen -W "antigravity claude codex cursor other --project" -- "${{cur}}") )
            ;;
        context)
            COMPREPLY=( $(compgen -W "--budget --json" -- "${{cur}}") )
            ;;
        locate)
            COMPREPLY=( $(compgen -W "--limit --json" -- "${{cur}}") )
            ;;
        investigate)
            COMPREPLY=( $(compgen -W "--from --to --follow --depth --budget --json" -- "${{cur}}") )
            ;;
        architecture)
            COMPREPLY=( $(compgen -W "--direction --budget --json" -- "${{cur}}") )
            ;;
        look)
            COMPREPLY=( $(compgen -W "--list --update --remove --budget --json" -- "${{cur}}") )
            ;;
        *)
            COMPREPLY=( $(compgen -f -- "${{cur}}") )
            ;;
    esac
}}
complete -F _codaris_completions codaris
"#
    )
}

fn zsh() -> String {
    let mut entries = String::new();
    for cmd in SUBCOMMANDS {
        entries.push_str(&format!("        '{cmd}:{cmd} subcommand'\n"));
    }
    format!(
        r#"#compdef codaris

_codaris() {{
    local -a commands
    commands=(
{entries}    )
    if (( CURRENT == 2 )); then
        _describe 'command' commands
        return
    fi
    case "${{words[2]}}" in
        completions)
            _values 'shell' bash zsh fish powershell
            ;;
        hook)
            _values 'event' session-start prompt settings
            ;;
        trace)
            if (( CURRENT == 3 )); then
                _values 'relationship' callers callees references implementations impact path
            else
                _arguments '--from[Start symbol]:symbol:' '--depth[Search depth]:depth:' '--limit[Row limit]:limit:' '--compiled[Prefer SCIP/LSP]' '--json[JSON output]'
            fi
            ;;
        doctor|status|stats)
            _arguments '--json[Structured JSON output]'
            ;;
        context)
            _arguments '--budget[Token budget]:tokens:' '--json[JSON output]'
            ;;
        locate)
            _arguments '--limit[Result limit]:limit:' '--json[JSON output]'
            ;;
        investigate)
            _arguments '--from[Start symbol]:symbol:' '--to[Target symbol]:symbol:' '--follow[Edge kinds]:kinds:' '--depth[Max depth]:depth:' '--budget[Token budget]:tokens:' '--json[JSON output]'
            ;;
        architecture)
            _arguments '--direction[Dependency direction]:dir:(both uses used_by)' '--budget[Token budget]:tokens:' '--json[JSON output]'
            ;;
        *)
            _files
            ;;
    esac
}}
compdef _codaris codaris
"#
    )
}

fn fish() -> String {
    let mut out = String::from("# Fish completions for codaris\n");
    for cmd in SUBCOMMANDS {
        out.push_str(&format!(
            "complete -c codaris -n '__fish_use_subcommand' -a '{cmd}'\n"
        ));
    }
    out.push_str(
        "complete -c codaris -n '__fish_seen_subcommand_from completions' -a 'bash zsh fish powershell'\n\
         complete -c codaris -n '__fish_seen_subcommand_from hook' -a 'session-start prompt settings'\n\
         complete -c codaris -n '__fish_seen_subcommand_from trace' -a 'callers callees references implementations impact path'\n\
         complete -c codaris -n '__fish_seen_subcommand_from doctor status stats context locate investigate architecture trace' -l json\n\
         complete -c codaris -n '__fish_seen_subcommand_from context investigate architecture' -l budget\n\
         complete -c codaris -n '__fish_seen_subcommand_from locate trace' -l limit\n",
    );
    out
}

fn powershell() -> String {
    let quoted = SUBCOMMANDS
        .iter()
        .map(|c| format!("'{c}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"Register-ArgumentCompleter -Native -CommandName codaris -ScriptBlock {{
    param($wordToComplete, $commandAst, $cursorPosition)
    $tokens = $commandAst.CommandElements | ForEach-Object {{ $_.Extent.Text }}
    $commands = @({quoted})
    if ($tokens.Count -le 2) {{
        $commands | Where-Object {{ $_ -like "$wordToComplete*" }} | ForEach-Object {{
            [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
        }}
        return
    }}
    $sub = $tokens[1]
    $opts = switch ($sub) {{
        'completions' {{ @('bash', 'zsh', 'fish', 'powershell') }}
        'hook'        {{ @('session-start', 'prompt', 'settings') }}
        'trace'       {{ @('callers', 'callees', 'references', 'implementations', 'impact', 'path', '--from', '--depth', '--limit', '--compiled', '--json') }}
        'doctor'      {{ @('--json') }}
        'status'      {{ @('--json') }}
        'stats'       {{ @('--json') }}
        'context'     {{ @('--budget', '--json') }}
        'locate'      {{ @('--limit', '--json') }}
        'investigate' {{ @('--from', '--to', '--follow', '--depth', '--budget', '--json') }}
        'architecture'{{ @('--direction', '--budget', '--json') }}
        default       {{ @() }}
    }}
    $opts | Where-Object {{ $_ -like "$wordToComplete*" }} | ForEach-Object {{
        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
    }}
}}
"#
    )
}
