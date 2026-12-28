//! Per-language comment/string lexer, path role classifiers, and line call/reference classifier.

/// True when `identifier` occurs in `line` as a whole word.
pub(super) fn contains_word(line: &str, identifier: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    line.match_indices(identifier).any(|(start, _)| {
        let end = start + identifier.len();
        !line[..start].ends_with(word) && !line[end..].starts_with(word)
    })
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum CommentStyle {
    /// `//` and `/* */` (Rust, C/C++, JS/TS, Go, Java, ...); `nested` when
    /// block comments nest (Rust, Swift, Kotlin, Scala); `single_quoted`
    /// when `'...'` is a string, not a char literal (JS/TS, PHP).
    CLike { nested: bool, single_quoted: bool },
    /// `#` to end of line (Python, shell, PowerShell, TOML, YAML, ...).
    Hash,
    /// Prose and unknown formats: nothing is treated as a comment.
    None,
}

pub(crate) fn comment_style(path: &str) -> CommentStyle {
    let ext = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "py" | "pyi" | "rb" | "sh" | "bash" | "ps1" | "psm1" | "toml" | "yaml" | "yml"
        | "cmake" | "pl" | "r" => CommentStyle::Hash,
        // Lua comments are `--`; its `//` is integer division.
        "lua" => CommentStyle::None,
        "rs" | "swift" | "kt" | "scala" => CommentStyle::CLike {
            nested: true,
            single_quoted: false,
        },
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "php" => CommentStyle::CLike {
            nested: false,
            single_quoted: true,
        },
        ext if CODE_EXTENSIONS.contains(&ext) => CommentStyle::CLike {
            nested: false,
            single_quoted: false,
        },
        _ => CommentStyle::None,
    }
}

/// An open string literal.
enum Str {
    /// Closed by the same quote; backslash escapes apply.
    Quoted(char),
    /// `"""` or `'''` (Python, TOML); spans lines, escapes apply.
    Triple(char),
    /// Rust raw string closed by `"` and this many `#`; no escapes.
    RustRaw(usize),
    /// C++ raw string closed by `)`, this delimiter and `"`; no escapes.
    CppRaw(Vec<char>),
}

/// Lexer state carried from one line of a file to the next.
#[derive(Default)]
pub(crate) struct Carry {
    /// Depth of open `/* */` comments.
    block: u32,
    string: Option<Str>,
    /// Blank what strings hold as well.
    pub bare: bool,
}

/// `line` with comment text blanked and string literals kept, so a name
/// inside a comment is not code. `carry` holds open block comments and
/// C-like strings (Rust strings span lines) across lines. When unsure, text
/// is kept: showing a comment is harmless, omitting code would break the
/// coverage claim.
pub(crate) fn code_text(line: &str, style: CommentStyle, carry: &mut Carry) -> String {
    if style == CommentStyle::None {
        return line.to_string();
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let (c, next) = (chars[i], chars.get(i + 1).copied());
        if carry.block > 0 {
            if c == '*' && next == Some('/') {
                carry.block -= 1;
                i += 1;
            } else if c == '/'
                && next == Some('*')
                && matches!(style, CommentStyle::CLike { nested: true, .. })
            {
                carry.block += 1;
                i += 1;
            }
            out.push(' ');
            i += 1;
            continue;
        }
        if let Some(open) = &carry.string {
            let rest = &chars[i + 1..];
            let (end, closed) = match open {
                Str::Quoted(_) | Str::Triple(_) if c == '\\' => ((i + 2).min(chars.len()), false),
                Str::Quoted(quote) => (i + 1, c == *quote),
                Str::Triple(quote) if c == *quote && rest.starts_with(&[*quote; 2]) => {
                    (i + 3, true)
                }
                Str::RustRaw(hashes)
                    if c == '"' && rest.iter().take_while(|&&h| h == '#').count() >= *hashes =>
                {
                    (i + 1 + hashes, true)
                }
                Str::CppRaw(delim)
                    if c == ')'
                        && rest.starts_with(delim)
                        && rest.get(delim.len()) == Some(&'"') =>
                {
                    (i + 2 + delim.len(), true)
                }
                _ => (i + 1, false),
            };
            if closed {
                carry.string = None;
            }
            match carry.bare {
                true => out.push(' '),
                false => out.extend(&chars[i..end]),
            }
            i = end;
            continue;
        }
        let clike = matches!(style, CommentStyle::CLike { .. });
        let opened = match c {
            '"' | '\'' if style == CommentStyle::Hash && chars[i + 1..].starts_with(&[c; 2]) => {
                Some((Str::Triple(c), 3))
            }
            '"' if clike => match cpp_raw_delimiter(&chars[..i], &chars[i + 1..]) {
                Some(delim) => Some((Str::CppRaw(delim.to_vec()), 2 + delim.len())),
                None => Some((
                    raw_hashes(&chars[..i]).map_or(Str::Quoted('"'), Str::RustRaw),
                    1,
                )),
            },
            '"' | '`' => Some((Str::Quoted(c), 1)),
            '\'' if matches!(
                style,
                CommentStyle::Hash
                    | CommentStyle::CLike {
                        single_quoted: true,
                        ..
                    }
            ) =>
            {
                Some((Str::Quoted('\''), 1))
            }
            _ => None,
        };
        if let Some((open, len)) = opened {
            carry.string = Some(open);
            out.extend(&chars[i..(i + len).min(chars.len())]);
            i += len;
            continue;
        }
        match c {
            // A char literal such as `'"'`; a lone `'` (Rust lifetime) is code.
            '\'' => {
                if let Some(len) = char_literal(&chars[i..]) {
                    out.extend(&chars[i..i + len]);
                    i += len;
                    continue;
                }
            }
            // `$#`, `${#a}`, `a#b` are shell/YAML/Perl code, so `#` starts
            // a comment only at a word start. Keeping a comment is harmless.
            '#' if style == CommentStyle::Hash && (i == 0 || chars[i - 1].is_whitespace()) => break,
            '/' if clike && next == Some('/') => break,
            '/' if clike && next == Some('*') => {
                carry.block = 1;
                out.push_str("  ");
                i += 2;
                continue;
            }
            _ => {}
        }
        out.push(c);
        i += 1;
    }
    // Hash-language and `'` strings end with their line; `"""`, C-like `"`
    // and template strings span lines.
    if matches!(carry.string, Some(Str::Quoted('\'')))
        || (style == CommentStyle::Hash && matches!(carry.string, Some(Str::Quoted(_))))
    {
        carry.string = None;
    }
    out
}

/// Delimiter of a C++ raw string `R"delim(` whose `"` follows `before` and
/// precedes `after` (`R`, `u8R`, `uR`, `UR`, `LR` prefixes).
fn cpp_raw_delimiter<'a>(before: &[char], after: &'a [char]) -> Option<&'a [char]> {
    let rest = before.strip_suffix(&['R'])?;
    let rest = ["u8", "u", "U", "L"]
        .iter()
        .find_map(|p| rest.strip_suffix(p.chars().collect::<Vec<_>>().as_slice()))
        .unwrap_or(rest);
    if rest
        .last()
        .is_some_and(|&c| c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    let open = after.iter().take(17).position(|&c| c == '(')?;
    let delim = &after[..open];
    delim
        .iter()
        .all(|&c| !c.is_whitespace() && !matches!(c, '\\' | ')' | '"'))
        .then_some(delim)
}

/// `#` count of a Rust raw string whose `"` follows `before` (`r"`, `r#"`,
/// `br##"`); `None` for an ordinary string.
fn raw_hashes(before: &[char]) -> Option<usize> {
    let hashes = before.iter().rev().take_while(|&&c| c == '#').count();
    let rest = &before[..before.len() - hashes];
    let rest = rest.strip_suffix(&['r'])?;
    let rest = rest.strip_suffix(&['b']).unwrap_or(rest);
    match rest.last() {
        Some(&c) if c.is_alphanumeric() || c == '_' => None,
        _ => Some(hashes),
    }
}

/// Length of a char literal (`'a'`, `'"'`, `'\''`, `'\u{1F600}'`) at the
/// start of `chars`.
fn char_literal(chars: &[char]) -> Option<usize> {
    match chars.get(1)? {
        '\\' => chars
            .iter()
            .skip(3)
            .take(10)
            .position(|&c| c == '\'')
            .map(|p| p + 4),
        '\'' => None,
        _ => (chars.get(2) == Some(&'\'')).then_some(3),
    }
}

/// `call`, `reference` or `import` for the first occurrence of `identifier`
/// in the comment-free code text of a line; `None` when absent.
pub(super) fn classify_line(line: &str, identifier: &str) -> Option<&'static str> {
    let trimmed = line.trim_start();
    let is_import = [
        "use ", "pub use ", "import ", "from ", "#include", "require(",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix));
    let bytes = line.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut from = 0;
    while let Some(offset) = line[from..].find(identifier) {
        let start = from + offset;
        let end = start + identifier.len();
        from = end;
        if (start > 0 && word(bytes[start - 1])) || (end < bytes.len() && word(bytes[end])) {
            continue;
        }
        if is_import {
            return Some("import");
        }
        // `fn name`, `def name`, `class name`: a definition Tree-sitter did not
        // extract (macro bodies, unsupported languages).
        let before = line[..start].trim_end();
        if DEFINITION_KEYWORDS.iter().any(|keyword| {
            before.ends_with(keyword)
                && !before[..before.len() - keyword.len()]
                    .ends_with(|c: char| c.is_alphanumeric() || c == '_')
        }) {
            return Some("definition");
        }
        let rest = line[end..].trim_start();
        let macro_call = rest
            .strip_prefix('!')
            .is_some_and(|after| after.trim_start().starts_with(['(', '[', '{']));
        let call = rest.starts_with('(') || rest.starts_with("::<") || macro_call;
        return Some(if call { "call" } else { "reference" });
    }
    None
}

/// Every occurrence of `identifier` on the line is a `.identifier` member access.
pub(super) fn only_method_syntax(line: &str, identifier: &str) -> bool {
    let all = line.matches(identifier).count();
    all > 0 && line.matches(&format!(".{identifier}")).count() == all
}

pub(super) const CODE_EXTENSIONS: &[&str] = &[
    "bash", "bats", "c", "cc", "cjs", "clj", "cpp", "cs", "cts", "cxx", "dart", "erl", "ex", "exs",
    "fs", "go", "h", "hh", "hpp", "hs", "hxx", "java", "jl", "js", "jsx", "kt", "kts", "l", "lua",
    "m", "mjs", "ml", "mm", "mts", "nim", "php", "pl", "pm", "ps1", "psm1", "py", "pyi", "r",
    "rake", "rb", "rs", "scala", "sh", "svelte", "swift", "ts", "tsx", "vue", "y", "zig", "zsh",
];

pub(crate) fn is_code_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| CODE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

const DEFINITION_KEYWORDS: &[&str] = &[
    "fn",
    "def",
    "class",
    "struct",
    "enum",
    "trait",
    "type",
    "interface",
    "function",
    "macro_rules!",
];

pub(crate) fn is_test_path(path: &str) -> bool {
    // Match FooTest.java and FooTests.cs without treating latest.rs as a test.
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .split('.')
        .next()
        .unwrap_or_default();
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    lower.split('/').any(|part| {
        matches!(
            part,
            "test" | "tests" | "__tests__" | "spec" | "specs" | "testing"
        )
    }) || name.starts_with("test_")
        || stem.ends_with("Test")
        || stem.ends_with("Tests")
        || [".test.", ".spec.", "_test.", "_tests.", "_spec."]
            .iter()
            .any(|marker| name.contains(marker))
}

fn directories(path: &str) -> impl Iterator<Item = String> + '_ {
    path.rsplit_once('/')
        .map_or("", |(directory, _)| directory)
        .split('/')
        .map(str::to_lowercase)
}

/// Third-party code copied into the tree. A nested `packages` directory is a
/// bundled copy (`requests/packages`); a top-level one is a monorepo layout.
pub(crate) fn is_vendored_path(path: &str) -> bool {
    directories(path).enumerate().any(|(depth, part)| {
        matches!(
            part.as_str(),
            "vendor"
                | "vendored"
                | "_vendor"
                | "third_party"
                | "third-party"
                | "thirdparty"
                | "extern"
                | "external"
                | "deps"
                | "node_modules"
                | "site-packages"
        ) || (depth > 0 && part == "packages")
    })
}

/// Documentation, examples and build helpers: rarely where a source fix lands.
pub(crate) fn is_auxiliary_path(path: &str) -> bool {
    directories(path).any(|part| {
        matches!(
            part.as_str(),
            "doc"
                | "docs"
                | "documentation"
                | "support"
                | "example"
                | "examples"
                | "sample"
                | "samples"
                | "benchmark"
                | "benchmarks"
                | "bench"
                | "scripts"
        )
    })
}

pub(super) fn throw_site(path: &str, lines: &[&str], names: &[String]) -> Option<usize> {
    let raises = |line: &str| {
        let mut words = line.split_whitespace();
        if !matches!(words.next(), Some("raise" | "throw")) {
            return false;
        }
        let mut target = words.next().unwrap_or_default();
        if target == "new" {
            target = words.next().unwrap_or_default();
        }
        let class = target
            .split(['(', '{', ';', ','])
            .next()
            .unwrap_or_default()
            .rsplit(['.', ':'])
            .next()
            .unwrap_or_default();
        names.iter().any(|name| name == class)
    };
    if !lines.iter().any(|line| raises(line)) {
        return None;
    }
    let style = comment_style(path);
    let mut carry = Carry::default();
    lines.iter().position(|line| {
        let in_string = carry.string.is_some();
        let code = code_text(line, style, &mut carry);
        !in_string && raises(&code)
    })
}
