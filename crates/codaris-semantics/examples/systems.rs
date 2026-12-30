//! Calls of the files under a folder: how many are bound, and with `name` who uses a definition.
//! `--sites` prints every call with what it is bound to, tab-separated, to compare with a compiler.
//! `cargo run --release --example systems -- <folder> [name | path:line | --unknown | --sites]`

use codaris_semantics::systems::{is_manifest, supported, Bound, Systems, Use};
use codaris_semantics::Source;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

struct Tree(BTreeMap<String, String>);

impl Source for Tree {
    fn paths(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
    fn version(&self, path: &str) -> Option<String> {
        self.0.get(path).map(|t| t.len().to_string())
    }
    fn containing(&self, word: &str) -> Vec<String> {
        let all = self.0.iter().filter(|(_, t)| t.contains(word));
        all.map(|(p, _)| p.clone()).collect()
    }
}

fn load(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if name != ".git" && name != "target" {
                load(root, &path, out);
            }
        } else if let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) {
            if supported(relative) || is_manifest(relative) {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    out.insert(relative.to_owned(), text);
                }
            }
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().unwrap_or_else(|| ".".to_owned());
    let mut tree = Tree(BTreeMap::new());
    load(Path::new(&root), Path::new(&root), &mut tree.0);
    let start = Instant::now();
    let mut systems = Systems::default().renew(&tree);
    let read = start.elapsed();
    let asked = args.next();
    let unknown_lines = asked.as_deref() == Some("--unknown");
    let sites = asked.as_deref() == Some("--sites");
    if let Some(name) = asked.filter(|_| !unknown_lines && !sites) {
        let place = name
            .rsplit_once(':')
            .and_then(|(p, l)| Some((p, l.parse().ok()?)));
        let defs = match place {
            Some((path, line)) => systems.at(path, line).into_iter().collect(),
            None => systems.named(&name, None, None),
        };
        for def in defs {
            println!("{} {:?}", systems.qualified(def), systems.place(def));
            for usage in systems.uses(def, &tree) {
                let from = usage.from.map(|f| systems.qualified(f)).unwrap_or_default();
                println!(
                    "  {:?} {:?} {}:{} [{from}]",
                    usage.bound, usage.kind, usage.path, usage.line
                );
            }
        }
        return;
    }
    let all: Vec<_> = systems.functions();
    if sites {
        let paths: Vec<_> = tree.0.keys().cloned().collect();
        for path in &paths {
            for def in systems.in_file(path) {
                let (_, line, end) = systems.place(def);
                println!("#{path}\t{line}\t{end}\t{}", systems.qualified(def));
            }
            for usage in systems.calls_in(path, &tree) {
                let from = usage
                    .from
                    .map_or((path.clone(), 0, 0), |f| systems.place(f));
                let written = |to| {
                    let (path, line, end) = systems.place(to);
                    format!("{path}:{line}:{end}")
                };
                let to = usage.to.iter().map(|to| written(*to));
                // Methods that can run instead of the one that is named.
                let instead = usage.to.iter().flat_map(|to| systems.replaced_by(*to));
                let instead = instead.map(written).collect::<Vec<_>>().join(",");
                println!(
                    "{path}\t{}\t{}\t{:?}\t{}\t{}:{}\t{instead}",
                    usage.line,
                    usage.name,
                    usage.bound,
                    to.collect::<Vec<_>>().join(","),
                    from.0,
                    from.1
                );
            }
        }
        return;
    }
    let bind = Instant::now();
    let (mut known, mut external, mut unknown) = (0, 0, 0);
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    for def in &all {
        for usage in systems.inside(*def, &tree) {
            if usage.kind != Use::Call || usage.from != Some(*def) {
                continue;
            }
            match usage.bound {
                Bound::Known => known += 1,
                Bound::External => external += 1,
                Bound::Unknown => {
                    unknown += 1;
                    if !systems.named(&usage.name, None, None).is_empty() {
                        if unknown_lines {
                            println!("{}:{} {}", usage.path, usage.line, usage.name);
                        }
                        *names.entry(usage.name.to_string()).or_default() += 1;
                    }
                }
            }
        }
    }
    println!(
        "{} files, {} functions, read {read:?}, bound {:?}; calls: {known} known, {external} external, {unknown} unknown",
        tree.0.len(), all.len(), bind.elapsed()
    );
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!(
        "unknown but written here: {:?}",
        &names[..names.len().min(40)]
    );
}
