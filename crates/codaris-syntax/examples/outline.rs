//! What is read from a file: its definitions, or with `--tree` the whole syntax tree, or for a folder the share of files
//! with syntax errors. `cargo run --release --example outline -- <path> [--tree]`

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
