//! What is read from a file: its definitions, or with `--tree` the whole syntax tree, or for a folder the share of files
//! with syntax errors, or with `--errors` every line that a grammar could not read.
//! `cargo run --release --example outline -- <path> [--tree | --errors | --plain]`

use codaris_syntax::{analyze, supports_path, syntax_tree};
use std::path::{Path, PathBuf};

fn files(at: &Path, out: &mut Vec<PathBuf>) {
    if at.is_file() {
        out.push(at.to_owned());
    } else if at.file_name().is_none_or(|n| n != ".git") {
        for entry in std::fs::read_dir(at).into_iter().flatten().flatten() {
            files(&entry.path(), out);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = Path::new(args.first().map_or(".", String::as_str));
    let mut all = Vec::new();
    files(path, &mut all);
    all.retain(|p| supports_path(p));
    let (mut read, mut wrong) = (0, Vec::new());
    for file in &all {
        let Ok(source) = std::fs::read_to_string(file) else {
            continue;
        };
        if args.iter().any(|a| a == "--tree") {
            println!("{}", syntax_tree(file, &source).unwrap_or_default());
        }
        if args.iter().any(|a| a == "--plain") {
            print!("{}", codaris_syntax::plain_c(&source));
            continue;
        }
        if args.iter().any(|a| a == "--errors") {
            let tree = syntax_tree(file, &source).unwrap_or_default();
            let lines: Vec<&str> = source.lines().collect();
            let mut behind = 0;
            for one in tree.lines() {
                let one = one.trim_start();
                let Some(rest) = one.strip_prefix("ERROR ").or(one.strip_prefix("MISSING ")) else {
                    continue;
                };
                let mut span = rest.split(['-', ' ']).map(str::parse::<usize>);
                let (Some(Ok(from)), Some(Ok(to))) = (span.next(), span.next()) else {
                    continue;
                };
                if from > behind {
                    let text = lines.get(from - 1).unwrap_or(&"").trim();
                    println!("{}:{from}-{to}: {text}", file.display());
                    behind = to;
                }
            }
            continue;
        }
        let Ok(Some(analysis)) = analyze(file, &source) else {
            continue;
        };
        read += 1;
        if analysis.has_syntax_errors {
            wrong.push(file.display().to_string());
        }
        if path.is_file() {
            for one in analysis.symbols {
                println!(
                    "{}-{} {} {}",
                    one.start_line, one.end_line, one.kind, one.name
                );
            }
        }
    }
    println!("{read} files, {} with syntax errors", wrong.len());
    for file in wrong.iter().take(12) {
        println!("  {file}");
    }
}
