//! Which files does a file need? Read from the names it writes, without binding its calls.

use super::{Def, Index, Systems, Tongue};
use std::collections::{BTreeMap, HashSet};

/// Another file, the first line that needs it, and the names that led there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    pub path: String,
    pub line: u32,
    pub names: Vec<String>,
}

/// Source without its comments and the insides of its strings; lines stay where they are.
fn plain(source: &str, hash: bool) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(first) = rest.chars().next() {
        let until = |end: &str| rest.find(end).map_or(rest.len(), |at| at + end.len());
        let skipped = if rest.starts_with("//") || hash && first == '#' {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            until("*/")
        } else if let Some(text) = rest.strip_prefix("\"\"\"") {
            text.find("\"\"\"").map_or(rest.len(), |at| at + 6)
        } else if first == '"' || first == '\'' {
            let mut escaped = false;
            let end = rest.char_indices().skip(1).find(|(_, c)| {
                let ends = !escaped && (*c == first || *c == '\n');
                escaped = !escaped && *c == '\\';
                ends
            });
            end.map_or(rest.len(), |(at, c)| at + usize::from(c != '\n'))
        } else {
            0
        };
        if skipped == 0 {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        out.push(' ');
        out.extend(rest[..skipped].chars().filter(|c| *c == '\n'));
        rest = &rest[skipped..];
    }
    out
}

/// Names of several parts as they are written: `a.b.Order`, `App\Order`, `Shop::Order`; and whether they are called.
fn paths(line: &str, tongue: Tongue) -> Vec<(Vec<&str>, bool)> {
    let joint = match tongue {
        Tongue::Php => "\\",
        Tongue::Ruby => "::",
        _ => ".",
    };
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find(|c: char| c.is_alphabetic() || c == '_') {
        // `$order` is a variable, `1f` a number, `x.Order` was read with its `x`.
        let before = rest[..at].chars().next_back();
        rest = &rest[at..];
        let mut all = Vec::new();
        loop {
            let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
            all.push(&rest[..end]);
            rest = &rest[end..];
            match rest.strip_prefix(joint) {
                Some(next) if next.starts_with(|c: char| c.is_alphabetic() || c == '_') => {
                    rest = next
                }
                _ => break,
            }
        }
        if !before.is_some_and(|c| c == '$' || c == '@' || c.is_alphanumeric()) {
            out.push((all, rest.starts_with('(')));
        }
    }
    out
}

fn is_type(word: &str) -> bool {
    word.starts_with(char::is_uppercase)
}

/// The part of a written name that can stand for something in another file.
fn wanted<'a>(path: &[&'a str], tongue: Tongue, free: bool) -> Option<Vec<&'a str>> {
    match tongue {
        Tongue::Go => (path.len() > 1).then(|| path[..2].to_vec()),
        Tongue::Php => path.last().filter(|w| is_type(w)).map(|_| path.to_vec()),
        Tongue::Ruby => {
            let types = path.iter().take_while(|w| is_type(w));
            Some(types.copied().collect::<Vec<_>>()).filter(|t| !t.is_empty())
        }
        _ => {
            let Some(at) = path.iter().position(|w| is_type(w)) else {
                // `check(…)` or `import rules.check`, written outside all classes.
                let last = path.last().filter(|_| free && tongue == Tongue::Java);
                return last.map(|w| vec![*w]);
            };
            Some(path[..=at].to_vec())
        }
    }
}

/// Where a file named in `require "a/b"`, `require_relative "../b"` or `require __DIR__ . '/b.php'` can be.
fn loaded(line: &str, tongue: Tongue, from: &str) -> Vec<String> {
    let line = line.trim_start();
    let near = line.starts_with("require_relative") || tongue == Tongue::Php;
    if !line.starts_with("require") && !(tongue == Tongue::Php && line.starts_with("include")) {
        return Vec::new();
    }
    let mut parts = line.split(['"', '\'']);
    let Some(name) = parts.nth(1).filter(|n| !n.is_empty() && !n.contains("#{")) else {
        return Vec::new();
    };
    let ending = if tongue == Tongue::Php { ".php" } else { ".rb" };
    let ending = if name.ends_with(ending) { "" } else { ending };
    let joined = |folder: &[&str]| {
        let mut place = folder.to_vec();
        for part in name.split('/') {
            match part {
                "" | "." => {}
                ".." => drop(place.pop()),
                part => place.push(part),
            }
        }
        format!("{}{ending}", place.join("/"))
    };
    let mut folder: Vec<&str> = from.split('/').collect();
    folder.pop();
    if near {
        return vec![joined(&folder)];
    }
    let mut out = Vec::new();
    loop {
        let mut lib = folder.clone();
        lib.push("lib");
        out.extend([joined(&lib), joined(&folder)]);
        if folder.pop().is_none() {
            return out;
        }
    }
}

impl Systems {
    fn holds(&self, tongue: Tongue, path: &str) -> bool {
        held!(self, tongue, held => held.numbers.contains_key(path))
    }

    /// The files of the project that a file needs, by the first line that says so. Files in Rust are left to `use` and `mod`.
    #[must_use]
    pub fn needs(&self, path: &str, source: &str) -> Vec<Need> {
        let Some(tongue) = Tongue::of(path).filter(|t| *t != Tongue::Rust) else {
            return Vec::new();
        };
        let mut found: BTreeMap<String, Need> = BTreeMap::new();
        let mut add = |line: u32, name: String, path: String| {
            let need = found.entry(path.clone()).or_insert_with(|| Need {
                path,
                line,
                names: Vec::new(),
            });
            if !name.is_empty() && need.names.len() < 12 && !need.names.contains(&name) {
                need.names.push(name.clone());
            }
        };
        if tongue == Tongue::Native {
            for (at, line) in (1u32..).zip(source.lines()) {
                let Some(rest) = line.trim_start().strip_prefix('#') else {
                    continue;
                };
                let Some(rest) = rest.trim_start().strip_prefix("include") else {
                    continue;
                };
                let name = rest.trim_start().trim_start_matches(['"', '<']);
                let name = name.split(['"', '>']).next().unwrap_or(name);
                for def in self.leads(tongue, path, &[name]) {
                    add(at, name.to_owned(), self.place(def).0);
                }
            }
        } else {
            if matches!(tongue, Tongue::Ruby | Tongue::Php) {
                for (at, line) in (1u32..).zip(source.lines()) {
                    let to = loaded(line, tongue, path)
                        .into_iter()
                        .find(|p| self.holds(tongue, p));
                    if let Some(to) = to {
                        add(at, String::new(), to);
                    }
                }
            }
            let text = plain(source, matches!(tongue, Tongue::Ruby | Tongue::Php));
            let mut asked: HashSet<Vec<&str>> = HashSet::new();
            for (at, line) in (1u32..).zip(text.lines()) {
                for (name, called) in paths(line, tongue) {
                    let free = match name.len() {
                        1 => called,
                        _ => line.trim_start().starts_with("import "),
                    };
                    let name = wanted(&name, tongue, free);
                    let Some(name) = name.filter(|n| !asked.contains(n)) else {
                        continue;
                    };
                    let last = name.last().copied().unwrap_or_default();
                    for def in self.leads(tongue, path, &name) {
                        add(at, last.to_owned(), self.place(def).0);
                    }
                    asked.insert(name);
                }
            }
        }
        found.remove(path);
        let mut out: Vec<Need> = found.into_values().collect();
        out.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.path.cmp(&b.path)));
        out
    }

    fn leads(&self, tongue: Tongue, path: &str, name: &[&str]) -> Vec<Def> {
        held!(self, tongue, held => {
            let Some(file) = held.numbers.get(path) else {
                return Vec::new();
            };
            let to = held.index.leads(*file, name).into_iter();
            to.map(|(file, index)| Def { tongue, file, index }).collect()
        })
    }
}
