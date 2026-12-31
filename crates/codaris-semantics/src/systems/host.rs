//! Which lines are written for another system than this one: `util_windows.go`, `#[cfg(windows)]`, `#ifdef _WIN32`.
//! Where a function is written once for each system, the one for this machine is what a call here means, as with the
//! language's own tools. The others stay known: whoever asks about one of them is told of the same calls.

use std::env::consts::{ARCH, OS};

/// Lines from the first to the last, counted from 1.
pub(super) type Lines = Vec<(u32, u32)>;

const SYSTEMS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
];
const MACHINES: &[&str] = &[
    "386", "amd64", "arm", "arm64", "loong64", "mips", "mips64", "mips64le", "mipsle", "ppc64",
    "ppc64le", "riscv64", "s390x", "sparc64", "wasm",
];

#[derive(Clone, Copy)]
struct Host<'a> {
    os: &'a str,
    arch: &'a str,
}

/// `None` where the source cannot say: a feature, a version, a flag of the build.
type Said = Option<bool>;

fn both(a: Said, b: Said) -> Said {
    match (a, b) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

fn either(a: Said, b: Said) -> Said {
    both(a.map(|v| !v), b.map(|v| !v)).map(|v| !v)
}

/// A condition with `!`, `&&`, `||` and brackets, or with `not(…)`, `all(…)` and `any(…)`.
struct Reader<'a> {
    words: Vec<&'a str>,
    at: usize,
    depth: u32,
    says: &'a dyn Fn(&str, Option<&str>) -> Said,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str, says: &'a dyn Fn(&str, Option<&str>) -> Said) -> Self {
        let mut words = Vec::new();
        let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
        let mut rest = text.trim_start();
        while let Some(first) = rest.chars().next() {
            let end = match first {
                '"' => rest[1..].find('"').map_or(rest.len(), |n| n + 2),
                '&' if rest.starts_with("&&") => 2,
                '|' if rest.starts_with("||") => 2,
                c if is_name(c) => rest.find(|c| !is_name(c)).unwrap_or(rest.len()),
                c => c.len_utf8(),
            };
            words.push(&rest[..end]);
            rest = rest[end..].trim_start();
        }
        Reader {
            words,
            at: 0,
            depth: 0,
            says,
        }
    }

    fn next(&self) -> &'a str {
        self.words.get(self.at).copied().unwrap_or("")
    }

    fn any(&mut self) -> Said {
        let mut out = self.all();
        while self.next() == "||" {
            self.at += 1;
            out = either(out, self.all());
        }
        out
    }

    fn all(&mut self) -> Said {
        let mut out = self.one();
        while self.next() == "&&" {
            self.at += 1;
            out = both(out, self.one());
        }
        out
    }

    fn one(&mut self) -> Said {
        self.depth += 1;
        let out = if self.depth > 60 { None } else { self.inner() };
        self.depth -= 1;
        // `VERSION >= 3`: a comparison says nothing here.
        let ends = |word: &str| matches!(word, "" | "&&" | "||" | ")" | ",");
        if ends(self.next()) {
            return out;
        }
        while !ends(self.next()) {
            self.at += 1;
        }
        None
    }

    fn inner(&mut self) -> Said {
        let word = self.next();
        self.at += 1;
        match word {
            "!" => self.one().map(|v| !v),
            "(" => {
                let out = self.any();
                self.at += usize::from(self.next() == ")");
                out
            }
            "not" | "all" | "any" if self.next() == "(" => {
                self.at += 1;
                let mut out = Some(word != "any");
                while !matches!(self.next(), ")" | "") {
                    let one = self.any();
                    out = match word {
                        "any" => either(out, one),
                        "all" => both(out, one),
                        _ => one.map(|v| !v),
                    };
                    self.at += usize::from(self.next() == ",");
                }
                self.at += 1;
                out
            }
            "defined" => {
                let bracket = self.next() == "(";
                self.at += usize::from(bracket);
                let name = self.next();
                self.at += 1 + usize::from(bracket);
                (self.says)(name, None)
            }
            name if self.next() == "=" => {
                self.at += 1;
                let value = self.next().trim_matches('"');
                self.at += 1;
                (self.says)(name, Some(value))
            }
            name => (self.says)(name, None),
        }
    }
}

fn said(text: &str, says: &dyn Fn(&str, Option<&str>) -> Said) -> Said {
    Reader::new(text, says).any()
}

impl Host<'_> {
    fn is_unix(self) -> bool {
        !matches!(self.os, "windows" | "wasi" | "unknown")
    }

    fn go(self, tag: &str) -> Said {
        let arch = match self.arch {
            "x86" => "386",
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let os = if self.os == "macos" {
            "darwin"
        } else {
            self.os
        };
        match tag {
            "unix" => Some(self.is_unix()),
            "gc" | "cgo" => Some(true),
            _ if SYSTEMS.contains(&tag) => Some(tag == os || tag == "linux" && os == "android"),
            _ if MACHINES.contains(&tag) => Some(tag == arch),
            // `go1.21`
            _ if tag.starts_with("go1") => Some(true),
            // A tag of the project's own is left out unless the build names it.
            _ => Some(false),
        }
    }

    fn rust(self, name: &str, value: Option<&str>) -> Said {
        match (name, value) {
            ("unix", None) => Some(self.is_unix()),
            ("windows", None) => Some(self.os == "windows"),
            ("target_os", Some(os)) => Some(os == self.os),
            ("target_arch", Some(arch)) => Some(arch == self.arch),
            ("target_family", Some("unix")) => Some(self.is_unix()),
            ("target_family", Some("windows")) => Some(self.os == "windows"),
            ("target_family", Some("wasm")) => Some(self.arch.starts_with("wasm")),
            _ => None,
        }
    }

    fn c(self, name: &str) -> Said {
        let is = |os: &str| Some(self.os == os);
        match name {
            "_WIN32" | "WIN32" | "__WIN32__" | "_WIN64" | "_MSC_VER" | "__MINGW32__" => {
                is("windows")
            }
            "__CYGWIN__" | "__MSYS__" | "__EMSCRIPTEN__" | "__sun" | "_AIX" | "__hpux"
            | "__HAIKU__" => Some(false),
            "__APPLE__" | "__MACH__" => is("macos"),
            "__linux__" | "__linux" | "linux" => is("linux"),
            "__FreeBSD__" => is("freebsd"),
            "__NetBSD__" => is("netbsd"),
            "__OpenBSD__" => is("openbsd"),
            "__DragonFly__" => is("dragonfly"),
            "__ANDROID__" => is("android"),
            "__unix__" | "__unix" => Some(self.is_unix() && self.os != "macos"),
            "0" => Some(false),
            _ => None,
        }
    }

    fn go_file(self, path: &str, source: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        let name = name.trim_end_matches(".go").trim_end_matches("_test");
        let mut parts = name
            .split('_')
            .skip(1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev();
        let last = parts.next().unwrap_or("");
        let before = parts.next().unwrap_or("");
        let mut fits = true;
        if MACHINES.contains(&last) {
            fits &= self.go(last) == Some(true);
            if SYSTEMS.contains(&before) {
                fits &= self.go(before) == Some(true);
            }
        } else if SYSTEMS.contains(&last) {
            fits &= self.go(last) == Some(true);
        }
        let head = source.lines().map(str::trim);
        let mut head = head.take_while(|l| {
            l.is_empty() || l.starts_with("//") || l.starts_with("/*") || l.starts_with('*')
        });
        let asked = head.find_map(|l| l.strip_prefix("//go:build "));
        fits && asked.is_none_or(|text| said(text, &|tag, _| self.go(tag)) != Some(false))
    }

    fn rust_lines(self, source: &str) -> Lines {
        let mut out = Lines::new();
        let mut from = 0;
        while let Some(at) = source[from..].find("#[cfg(") {
            let start = from + at;
            let open = start + "#[cfg".len();
            let Some(end) = closes(source, open) else {
                break;
            };
            from = end;
            if said(&source[open..end], &|n, v| self.rust(n, v)) != Some(false) {
                continue;
            }
            let last = item(source, end + 1);
            out.push((line(source, start), line(source, last)));
            from = last.max(end);
        }
        out
    }

    fn c_lines(self, source: &str) -> Lines {
        let mut out = Lines::new();
        // Of each open `#if`: does the branch hold, has one before it held, and where it starts.
        let mut open: Vec<(Said, Said, u32)> = Vec::new();
        for (row, text) in source.lines().enumerate() {
            let row = row as u32 + 1;
            let Some(word) = text.trim_start().strip_prefix('#').map(str::trim_start) else {
                continue;
            };
            let ask = |rest: &str| {
                let rest = rest.split("//").next().unwrap_or(rest);
                let rest = rest.split("/*").next().unwrap_or(rest);
                match rest.trim_end().ends_with('\\') {
                    true => None,
                    false => said(rest, &|name, _| self.c(name)),
                }
            };
            let starts = if let Some(rest) = word.strip_prefix("ifdef") {
                Some(self.c(rest.split_whitespace().next().unwrap_or("")))
            } else if let Some(rest) = word.strip_prefix("ifndef") {
                Some(
                    self.c(rest.split_whitespace().next().unwrap_or(""))
                        .map(|v| !v),
                )
            } else {
                word.strip_prefix("if").map(ask)
            };
            if let Some(holds) = starts {
                open.push((holds, holds, row));
                continue;
            }
            let next = if let Some(rest) = word.strip_prefix("elif") {
                Some(ask(rest))
            } else if word.starts_with("else") {
                Some(Some(true))
            } else if word.starts_with("endif") {
                None
            } else {
                continue;
            };
            let Some(last) = open.last_mut() else {
                continue;
            };
            if last.0 == Some(false) {
                out.push((last.2, row));
            }
            match next {
                Some(holds) => {
                    let holds = both(holds, last.1.map(|v| !v));
                    *last = (holds, either(last.1, holds), row);
                }
                None => {
                    open.pop();
                }
            }
        }
        out
    }
}

fn line(source: &str, at: usize) -> u32 {
    let at = at.min(source.len());
    1 + source.as_bytes()[..at]
        .iter()
        .filter(|b| **b == b'\n')
        .count() as u32
}

/// Behind the bracket that closes the one at `open`.
fn closes(source: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (at, byte) in source.bytes().enumerate().skip(open).take(2_000) {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Where the item that starts at `from` ends: at its `;`, or with its braces.
fn item(source: &str, from: usize) -> usize {
    let text = source.as_bytes();
    let (mut at, mut depth) = (from, 0i32);
    while at < text.len() {
        match text[at] {
            b'/' if text[at..].starts_with(b"//") => {
                while at < text.len() && text[at] != b'\n' {
                    at += 1;
                }
            }
            b'"' => {
                at += 1;
                while at < text.len() && text[at] != b'"' {
                    at += if text[at] == b'\\' { 2 } else { 1 };
                }
            }
            // `'{'`
            b'\'' if text.get(at + 2) == Some(&b'\'') => at += 2,
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => {
                depth -= 1;
                if depth < 0 || depth == 0 && text[at] == b'}' {
                    return at;
                }
            }
            b';' | b',' if depth == 0 => return at,
            _ => {}
        }
        at += 1;
    }
    text.len()
}

fn lines_for(host: Host, path: &str, source: &str) -> Lines {
    match path.rsplit_once('.').map(|(_, end)| end) {
        Some("go") if !host.go_file(path, source) => vec![(1, u32::MAX)],
        Some("rs") if source.contains("#[cfg(") => host.rust_lines(source),
        Some("c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "ipp" | "inl" | "inc")
            if source.contains('#') =>
        {
            host.c_lines(source)
        }
        _ => Lines::new(),
    }
}

/// Lines of a file that this machine does not build.
pub(super) fn elsewhere(path: &str, source: &str) -> Lines {
    lines_for(Host { os: OS, arch: ARCH }, path, source)
}

#[cfg(test)]
mod tests {
    use super::{lines_for, Host};

    const LINUX: Host = Host {
        os: "linux",
        arch: "x86_64",
    };
    const WINDOWS: Host = Host {
        os: "windows",
        arch: "x86_64",
    };

    #[test]
    fn go_files_name_their_system() {
        let away = |host, path: &str, source: &str| !lines_for(host, path, source).is_empty();
        assert!(away(LINUX, "util/run_windows.go", "package util\n"));
        assert!(!away(WINDOWS, "util/run_windows.go", "package util\n"));
        assert!(!away(LINUX, "util/windows.go", "package util\n"));
        assert!(!away(
            LINUX,
            "util/run_linux_amd64_test.go",
            "package util\n"
        ));
        assert!(away(LINUX, "util/run_linux_arm64.go", "package util\n"));
        let built = "// Copyright\n\n//go:build !windows && (linux || darwin)\n\npackage util\n";
        assert!(!away(LINUX, "util/run.go", built));
        assert!(away(WINDOWS, "util/run.go", built));
    }

    #[test]
    fn rust_items_and_c_branches_name_theirs() {
        let source = "#[cfg(unix)]\nfn a() {\n  '{';\n}\n#[cfg(not(unix))]\nfn a() {\n  \"}\";\n}\n#[cfg(feature = \"x\")]\nfn b() {}\n";
        assert_eq!(lines_for(LINUX, "a.rs", source), [(5, 8)]);
        assert_eq!(lines_for(WINDOWS, "a.rs", source), [(1, 4)]);
        let any = "#[cfg(any(target_os = \"macos\", all(windows, feature = \"y\")))]\nuse a::b;\nfn c() {}\n";
        assert_eq!(lines_for(LINUX, "a.rs", any), [(1, 2)]);
        let source = "#if defined(_WIN32) && !defined(__CYGWIN__)\nint a;\n#elif VERSION > 3\nint b;\n#else\nint c;\n#endif\n";
        assert_eq!(lines_for(LINUX, "a.c", source), [(1, 3)]);
        assert_eq!(lines_for(WINDOWS, "a.c", source), [(3, 5), (5, 7)]);
    }
}
