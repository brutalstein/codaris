//! Rule-based task intent routing, identifier extraction, and file-path detection.

use super::MAX_IDENTIFIERS;
use crate::request;
use codaris_core::languages::LANGUAGES;

pub(super) const STOPWORDS: &[&str] = &[
    "a",
    "an",
    "and",
    "any",
    "are",
    "as",
    "at",
    "be",
    "by",
    "can",
    "code",
    "codebase",
    "do",
    "does",
    "explain",
    "file",
    "files",
    "find",
    "for",
    "from",
    "function",
    "functions",
    "get",
    "how",
    "i",
    "if",
    "in",
    "is",
    "it",
    "its",
    "list",
    "locate",
    "me",
    "method",
    "methods",
    "of",
    "on",
    "or",
    "please",
    "repo",
    "repository",
    "show",
    "so",
    "that",
    "the",
    "their",
    "there",
    "this",
    "to",
    "we",
    "what",
    "when",
    "where",
    "which",
    "who",
    "why",
    "with",
    "you",
];
const CALLER_WORDS: &[&str] = &[
    "call",
    "called",
    "caller",
    "callers",
    "calls",
    "depend",
    "dependent",
    "depending",
    "depends",
    "implement",
    "invoke",
    "invoked",
    "invokes",
    "reference",
    "referenced",
    "references",
    "usage",
    "usages",
    "use",
    "used",
    "uses",
];
const TEST_WORDS: &[&str] = &["spec", "specs", "test", "tested", "testing", "tests"];
const IMPACT_WORDS: &[&str] = &[
    "affect", "affected", "affects", "blast", "break", "breaks", "change", "changing", "delete",
    "deleted", "deleting", "deletion", "impact", "modify", "refactor", "rename", "ripple",
];

pub(super) fn words(task: &str) -> Vec<String> {
    task.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Router-only word prefixes (Turkish is agglutinative: `çağır` matches
/// `çağırıyor`, `çağıranlar`), kept out of the `*_WORDS` lists so concept
/// search terms stay unchanged.
const CALLER_STEMS: &[&str] = &[
    "calling",
    "callsite",
    "çağır",
    "çağrı",
    "implementations",
    "implementers",
    "implementors",
    "implements",
    "import",
    "instantiat",
    "invoking",
    "kullan",
    "oluşturan",
    "oluşturuyor",
    "reach",
    "referans",
    "referencing",
    "using",
];
const IMPACT_STEMS: &[&str] = &[
    "adlandır",
    "bozar",
    "bozul",
    "changed",
    "changes",
    "değiş",
    "etki",
    "kırar",
    "kırıl",
    "modif",
    "refactor",
    "renam",
    "siler",
    "silin",
];

/// First sentence of `prose`, sliced at `. `, `? `, `! `, or `\n` (preserving `?`/`!`).
fn opening_sentence(prose: &str) -> &str {
    let prose = prose.trim_start();
    let bytes = prose.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            return &prose[..i];
        }
        if matches!(b, b'.' | b'?' | b'!') && bytes.get(i + 1) == Some(&b' ') {
            return if b == b'.' { &prose[..i] } else { &prose[..=i] };
        }
    }
    prose
}

/// Intent of a task from its text alone, before any index access. Callers
/// and impact need a named identifier; without one the task is a concept
/// search, or a file request when it names a file.
pub(super) fn route(task: &str) -> &'static str {
    // `show tests/util.rs` names a file: words inside a path state no intent.
    let prose = task
        .lines()
        .map(|line| {
            line.split_whitespace()
                .filter(|token| file_paths(token).is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let terms = words(&prose);
    if terms.len() > 14 {
        let opening = opening_sentence(&prose);
        let opening_terms = words(opening);
        let opening_quoted = opening.contains('`');
        return match classify(&opening_terms, opening_quoted) {
            "tests" => "tests",
            intent @ ("callers" | "impact") if !identifiers(opening).is_empty() => intent,
            _ => "concept",
        };
    }
    let intent = classify(&terms, prose.contains('`'));
    let explicit_definition = asks_where_defined(&terms);
    let defect = terms.iter().any(|word| {
        matches!(
            word.as_str(),
            "bug"
                | "regression"
                | "fails"
                | "incorrect"
                | "wrong"
                | "invalid"
                | "panic"
                | "panics"
                | "validation"
                | "lost"
        )
    });
    if intent == "definition" && defect && !explicit_definition {
        return "concept";
    }
    match intent {
        intent if intent == "tests" || !identifiers(task).is_empty() => intent,
        _ if file_paths(task).is_empty() => "concept",
        _ => "file",
    }
}

fn asks_where_defined(words: &[String]) -> bool {
    words.iter().any(|word| {
        matches!(
            word.as_str(),
            "where" | "defined" | "definition" | "locate" | "nerede" | "tanımı" | "tanımını"
        )
    })
}

/// Words a problem report adds around the code it names: `MissingSchema error
/// raised when schema present` has four, a bare lookup has none.
fn descriptive_words(words: &[String], identifiers: &[String]) -> usize {
    let named: Vec<String> = identifiers.iter().map(|name| name.to_lowercase()).collect();
    words
        .iter()
        .flat_map(|word| word.split('_'))
        .filter(|word| word.chars().count() > 1)
        .filter(|w| !STOPWORDS.contains(w) && !CALLER_WORDS.contains(w) && !TEST_WORDS.contains(w))
        .filter(|word| {
            !named
                .iter()
                .any(|name| name.split('_').any(|part| part == *word))
        })
        .count()
}

/// A task with at least this many descriptive words is a report, not a lookup.
const REPORT_WORDS: usize = 2;
/// With this many, a `where` or `defined` in it is part of the story.
const LONG_REPORT_WORDS: usize = 12;

pub(super) fn is_report(task: &str, identifiers: &[String]) -> bool {
    let described = descriptive_words(&words(&request::subject(task)), identifiers);
    described >= LONG_REPORT_WORDS
        || described >= REPORT_WORDS
            && !asks_where_defined(&words(&request::clauses_about_code(task)))
}

fn classify(words: &[String], quoted: bool) -> &'static str {
    // Turkish passive `implement edilmiş` asks how it is built, not who implements it.
    let passive = |i: usize| {
        words[i] == "implement" && words.get(i + 1).is_some_and(|n| n.starts_with("edil"))
    };
    let has = |set: &[&str], stems: &[&str]| {
        words.iter().enumerate().any(|(i, w)| {
            !passive(i) && (set.contains(&w.as_str()) || stems.iter().any(|s| w.starts_with(s)))
        })
    };
    if has(IMPACT_WORDS, IMPACT_STEMS) {
        "impact"
    } else if asks_for_tests(words, quoted) {
        "tests"
    } else if has(CALLER_WORDS, CALLER_STEMS) {
        "callers"
    } else {
        "definition"
    }
}

/// Whether the task asks to be shown tests. Beside quoted code any test word
/// does (`is `parse` tested?`). Otherwise a test runner, a protocol spec or a
/// cipher suite is a subject like any other, and tests must be asked for.
fn asks_for_tests(words: &[String], quoted: bool) -> bool {
    let quoted = quoted && words.len() <= 12;
    let is = |w: &String, set: &[&str]| set.contains(&w.as_str());
    let test = |w: &String| {
        w.starts_with("test")
            || w.starts_with("sına")
            || is(w, &["spec", "specs", "suite", "suites"])
    };
    words.iter().enumerate().any(|(i, word)| {
        let asked = || {
            let mut before = words[..i].iter().rev().take(3);
            before.any(|w| is(w, &["find", "which", "where", "show", "list", "hangi"]))
        };
        let covers = || {
            let mut after = words[i + 1..].iter().take(3);
            after.any(|w| w.starts_with("cover") || w.starts_with("exercis"))
        };
        let subject = || {
            is(word, &["tests", "specs"]) && words.get(i + 1).is_some_and(|w| is(w, &["for", "of"]))
        };
        test(word) && (quoted || asked() || covers() || subject())
            || word.starts_with("sına")
            || word.starts_with("testl")
    })
}

const TEXT_EXTENSIONS: &[&str] = &[
    "cfg", "css", "html", "ini", "json", "md", "rst", "sql", "toml", "txt", "xml", "yaml", "yml",
];

/// Files a task names by path or file name (`src/lib.rs`, `a\b.py`,
/// `README.md`), with `/` separators: tokens whose last segment has a known
/// source or text extension. A Turkish suffix after `'` is dropped.
pub(super) fn file_paths(task: &str) -> Vec<(String, Option<usize>)> {
    let mut found = Vec::new();
    for token in task.split_whitespace() {
        let token = token
            .trim_matches(|c: char| {
                matches!(c, '`' | '"' | '\'' | '(' | ')' | ',' | ';' | '?' | '!')
            })
            .trim_end_matches(['.', ':'])
            .split('\'')
            .next()
            .unwrap_or_default()
            .replace('\\', "/");
        // Editor and compiler locations: path:line[:column].
        let token = token.strip_prefix("./").unwrap_or(&token);
        let location = |s: &str| s.parse::<usize>().ok().filter(|n| *n > 0);
        let (token, line) = match token.rsplit_once(':') {
            Some((path, n)) if location(n).is_some() => match path.rsplit_once(':') {
                Some((path, row)) if location(row).is_some() => (path, location(row)),
                _ => (path, location(n)),
            },
            _ => (token, None),
        };
        let named = token.rsplit('/').next().unwrap_or_default();
        let known = named.rsplit_once('.').is_some_and(|(stem, ext)| {
            let ext = ext.to_ascii_lowercase();
            !stem.is_empty()
                && (LANGUAGES
                    .iter()
                    .any(|l| l.extensions.contains(&ext.as_str()))
                    || TEXT_EXTENSIONS.contains(&ext.as_str()))
        });
        if known && !token.contains("://") {
            let target = (token.to_owned(), line);
            if !found.contains(&target) {
                found.push(target);
            }
        }
    }
    found
}

/// Code identifiers named in the task: backticked names, snake_case and
/// camelCase/PascalCase tokens, and the last segment of `a::b` / `a.b`.
/// Plain English words are never treated as identifiers.
pub(super) fn identifiers(task: &str) -> Vec<String> {
    // A file name is not an identifier: `claude_ab.py` names a file.
    let task = task
        .split_whitespace()
        .filter(|token| file_paths(token).is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let task = task.as_str();
    let mut found: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        if name.trim_start().starts_with('-') {
            return;
        }
        let name = name.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
        if name.chars().count() >= 3
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
            && !found.iter().any(|f| f == name)
            && found.len() < MAX_IDENTIFIERS
        {
            found.push(name.to_string());
        }
    };
    for part in qualified_parts(task) {
        if part.trim().contains(char::is_whitespace) {
            continue;
        }
        if let Some(last) = part
            .trim_end_matches("()")
            .rsplit(|c: char| c == ':' || c == '.' || c.is_whitespace())
            .find(|s| !s.is_empty())
        {
            push(last);
        }
    }
    for token in task.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        // camelCase / PascalCase need a lower-to-upper step; `SQLite` and
        // `HTTP` are words.
        let chars: Vec<char> = token.chars().collect();
        let inner_upper = chars
            .windows(2)
            .any(|pair| pair[0].is_lowercase() && pair[1].is_uppercase());
        let snake = token.contains('_') && token.chars().any(char::is_alphabetic);
        let acronym_type = token.chars().next().is_some_and(char::is_uppercase)
            && crate::camel_parts(token)
                .first()
                .is_some_and(|part| part.len() >= 3)
            && crate::camel_parts(token).len() > 1;
        if inner_upper || snake || acronym_type {
            push(token);
        }
    }
    found
}

/// Backticked names plus unbackticked `a::b` paths of a task.
fn qualified_parts(task: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = task.split('`').skip(1).step_by(2).collect();
    parts.extend(
        task.split('`')
            .step_by(2)
            .flat_map(str::split_whitespace)
            .filter(|token| token.contains("::"))
            .map(|token| token.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_'))),
    );
    parts
}

/// (name, owner) for each `Owner::name` / `Owner.name` the task names; the
/// owner is the segment right before the name (`a::Disk::flush` -> `Disk`).
pub(super) fn qualifiers(task: &str) -> Vec<(String, String)> {
    let named = |s: &str| {
        s.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_alphanumeric() || c == '_')
    };
    let mut found = Vec::new();
    for part in qualified_parts(task) {
        let segments: Vec<&str> = part
            .trim_end_matches("()")
            .split([':', '.'])
            .filter(|s| !s.is_empty())
            .collect();
        let [.., owner, name] = segments.as_slice() else {
            continue;
        };
        let owner = owner.split('<').next().unwrap_or_default();
        if named(owner) && named(name) && !matches!(owner, "self" | "Self" | "crate" | "super") {
            found.push((name.to_string(), owner.to_string()));
        }
    }
    found
}
