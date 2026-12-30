//! Kotlin that the grammar stumbles over, rewritten so that it does not: newer syntax, words that are keywords only in
//! some places, and members on one line. Every byte keeps its place, so names and lines are read from the source itself.

use std::borrow::Cow;

/// An open `{`, or the `${` of a string.
struct Open {
    line: usize,
    /// Something is declared right inside.
    declares: bool,
    /// Closes back into a string: three quotes or one.
    string: Option<bool>,
}

/// Words that mean something before a declaration and are ordinary names where they are called.
const SOFT: &[&str] = &[
    "open", "data", "inner", "value", "abstract", "final", "sealed", "external", "expect",
    "actual", "override", "operator", "infix", "inline", "enum",
];
const DECLARING: &[&str] = &[
    "fun",
    "val",
    "var",
    "class",
    "object",
    "interface",
    "private",
    "public",
    "internal",
    "protected",
    "override",
    "open",
    "abstract",
    "suspend",
    "inline",
    "operator",
    "final",
];

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn skip_blank(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

/// Just behind the bracket that closes the one at `from`. Strings inside are taken as they come: an annotation or a
/// condition rarely holds an unmatched bracket.
fn behind(bytes: &[u8], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, b) in bytes.iter().enumerate().skip(from).take(4000) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

struct Pass<'a> {
    bytes: &'a [u8],
    /// The source with changes, once there is one.
    out: Option<Vec<u8>>,
}

impl Pass<'_> {
    fn put(&mut self, at: usize, with: &[u8]) {
        let out = self.out.get_or_insert_with(|| self.bytes.to_vec());
        if let Some(place) = out.get_mut(at..at + with.len()) {
            place.copy_from_slice(with);
        }
    }

    fn blank(&mut self, from: usize, to: usize) {
        let out = self.out.get_or_insert_with(|| self.bytes.to_vec());
        for b in out.iter_mut().take(to).skip(from) {
            if *b != b'\n' && *b != b'\r' {
                *b = b' ';
            }
        }
    }

    fn word(&mut self, from: usize, to: usize) {
        let bytes = self.bytes;
        let Ok(word) = std::str::from_utf8(&bytes[from..to]) else {
            return;
        };
        let next = bytes.get(to).copied().unwrap_or(b'\n');
        let line = bytes[..from]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |n| n + 1);
        let before = bytes[line..from].trim_ascii_end();
        match word {
            // `context(_: Session) fun …`
            "context" if next == b'(' && before.is_empty() => {
                if let Some(end) = behind(bytes, to) {
                    let then = skip_blank(bytes, end);
                    let stop = (then..bytes.len())
                        .find(|n| !is_word(bytes[*n]))
                        .unwrap_or(then);
                    let then = std::str::from_utf8(&bytes[then..stop]).unwrap_or_default();
                    if DECLARING.contains(&then) || bytes.get(skip_blank(bytes, end)) == Some(&b'@')
                    {
                        self.blank(from, end);
                    }
                }
            }
            "suspend" if bytes.get(skip_blank(bytes, to)) == Some(&b'{') => self.blank(from, to),
            // `insert { … } get id`: a call written between its operands.
            "get" | "set" if next == b' ' && !before.is_empty() => {
                let then = bytes.get(to + 1).copied().unwrap_or(b' ');
                let operand = is_word(then) || then == b'"' || then == b'(';
                let last = before[before.len() - 1];
                let start = before
                    .iter()
                    .rposition(|b| !is_word(*b))
                    .map_or(0, |n| n + 1);
                let modifier = matches!(
                    &before[start..],
                    b"private" | b"protected" | b"internal" | b"public" | b"inline" | b"external"
                );
                if operand
                    && (is_word(last) && !modifier || matches!(last, b'}' | b')' | b']' | b'"'))
                {
                    self.put(from + 1, b"E");
                }
            }
            // `is Order if (order.open) -> …`
            "if" if !before.is_empty() => {
                let end = (to..bytes.len())
                    .find(|n| bytes[*n] == b'\n')
                    .unwrap_or(bytes.len());
                let rest = &bytes[to..end];
                let arrow = rest.windows(2).position(|w| w == b"->");
                if let Some(arrow) = arrow.filter(|a| !rest[..*a].contains(&b'{')) {
                    self.blank(from, to + arrow);
                } else if let Some(end) = rest
                    .trim_ascii()
                    .starts_with(b"(")
                    .then(|| behind(bytes, to))
                {
                    let end = end.filter(|e| bytes[skip_blank(bytes, *e)..].starts_with(b"->"));
                    if let Some(end) = end {
                        self.blank(from, end);
                    }
                }
            }
            // A constraint reads `where T : Order`; anything else is a name.
            "where" => {
                let name = skip_blank(bytes, to);
                let end = (name..bytes.len())
                    .find(|n| !is_word(bytes[*n]))
                    .unwrap_or(name);
                if end == name || bytes.get(skip_blank(bytes, end)) != Some(&b':') {
                    self.put(to - 1, b"E");
                }
            }
            soft if next == b'(' && SOFT.contains(&soft) => {
                self.put(to - 1, &[bytes[to - 1].to_ascii_uppercase()]);
            }
            _ => {}
        }
    }

    fn run(&mut self) {
        let bytes = self.bytes;
        let mut open: Vec<Open> = Vec::new();
        let (mut at, mut line) = (0, 0);
        // Inside a string: whether it is one with three quotes.
        let mut string: Option<bool> = None;
        while at < bytes.len() {
            let b = bytes[at];
            line += usize::from(b == b'\n');
            if let Some(long) = string {
                let ends = if long {
                    bytes[at..].starts_with(b"\"\"\"")
                } else {
                    b == b'"'
                };
                if ends {
                    at += if long { 3 } else { 1 };
                    // `""""`: more quotes belong to the text before the last three.
                    while long && bytes.get(at) == Some(&b'"') {
                        at += 1;
                    }
                    string = None;
                } else if b == b'\\' && !long {
                    at += 2;
                } else if b == b'$' && bytes.get(at + 1) == Some(&b'{') {
                    open.push(Open {
                        line,
                        declares: false,
                        string,
                    });
                    string = None;
                    at += 2;
                } else if b == b'\n' && !long {
                    // Never closed.
                    string = None;
                    at += 1;
                } else {
                    at += 1;
                }
                continue;
            }
            match b {
                b'/' if bytes.get(at + 1) == Some(&b'/') => {
                    while at < bytes.len() && bytes[at] != b'\n' {
                        at += 1;
                    }
                }
                b'/' if bytes.get(at + 1) == Some(&b'*') => {
                    let mut depth = 0;
                    while at < bytes.len() {
                        if bytes[at..].starts_with(b"/*") {
                            depth += 1;
                            at += 2;
                        } else if bytes[at..].starts_with(b"*/") {
                            depth -= 1;
                            at += 2;
                            if depth == 0 {
                                break;
                            }
                        } else {
                            line += usize::from(bytes[at] == b'\n');
                            at += 1;
                        }
                    }
                }
                b'"' => {
                    let long = bytes[at..].starts_with(b"\"\"\"");
                    string = Some(long);
                    at += if long { 3 } else { 1 };
                }
                b'\'' => {
                    at += if bytes.get(at + 1) == Some(&b'\\') {
                        3
                    } else {
                        2
                    };
                    while at < bytes.len() && !matches!(bytes[at], b'\'' | b'\n') {
                        at += 1;
                    }
                    at += usize::from(bytes.get(at) == Some(&b'\''));
                }
                b'`' => {
                    let end = bytes[at + 1..]
                        .iter()
                        .position(|b| matches!(b, b'`' | b'\n'));
                    at += end.map_or(1, |n| n + 1 + usize::from(bytes[at + 1 + n] == b'`'));
                }
                // `$$"…"`: how many signs begin a name inside.
                b'$' => {
                    let from = at;
                    while bytes.get(at) == Some(&b'$') {
                        at += 1;
                    }
                    if bytes.get(at) == Some(&b'"') {
                        self.blank(from, at);
                    }
                }
                b'{' => {
                    open.push(Open {
                        line,
                        declares: false,
                        string: None,
                    });
                    at += 1;
                }
                b'}' => {
                    if let Some(last) = open.pop() {
                        string = last.string;
                        // `{ fun of() = 1 }`: a member wants a line end or a semicolon behind it.
                        if last.declares && last.line == line && bytes[at - 1] == b' ' {
                            self.put(at - 1, b";");
                        }
                    }
                    at += 1;
                }
                b'[' if bytes.get(at + 1) == Some(&b']')
                    && bytes[..at].trim_ascii_end().last() == Some(&b'=') =>
                {
                    self.put(at, b"0 ");
                    at += 2;
                }
                b if is_word(b) => {
                    let from = at;
                    while at < bytes.len() && is_word(bytes[at]) {
                        at += 1;
                    }
                    let word = std::str::from_utf8(&bytes[from..at]).unwrap_or_default();
                    // A keyword has a blank behind it; `open(…)` is a call.
                    if bytes.get(at) == Some(&b' ') && DECLARING.contains(&word) {
                        if let Some(last) = open.last_mut() {
                            last.declares = true;
                        }
                    }
                    self.word(from, at);
                }
                _ => at += 1,
            }
        }
    }
}

/// The source as the grammar can read it.
#[must_use]
pub fn plain_kotlin(source: &str) -> Cow<'_, str> {
    let mut pass = Pass {
        bytes: source.as_bytes(),
        out: None,
    };
    pass.run();
    match pass.out.map(String::from_utf8) {
        Some(Ok(text)) => text.into(),
        _ => source.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn becomes(source: &str, plain: &str) {
        assert_eq!(plain_kotlin(source), plain);
        assert_eq!(source.len(), plain.len());
    }

    #[test]
    fn newer_syntax_is_taken_out() {
        becomes(
            "context(_: Session)\nfun f() {}",
            "                   \nfun f() {}",
        );
        becomes("val a = suspend { 1 }", "val a =         { 1 }");
        becomes("  is Order if (o.open) -> 1", "  is Order             -> 1");
        becomes("val a = $$\"cost $$price\"", "val a =   \"cost $$price\"");
        becomes(
            "annotation class A(val b: Array<Int> = [])",
            "annotation class A(val b: Array<Int> = 0 )",
        );
    }

    #[test]
    fn words_that_are_names_here_do_not_look_like_keywords() {
        becomes("guard { open(closer) }", "guard { opeN(closer) }");
        becomes("val a = insert { } get id", "val a = insert { } gEt id");
        becomes(
            "if (where != null) where?.let { }",
            "if (wherE != null) wherE?.let { }",
        );
        becomes("object R { fun add() {} }", "object R { fun add() {};}");
    }

    #[test]
    fn what_the_grammar_reads_stays_as_it_is() {
        for source in [
            "val x: Int get() = 1",
            "var x = 1\n    private set\n",
            "fun <T> f() where T : Order {}",
            "open class A { fun f() {\n } }",
            "context(session) { run() }",
            "val x = if (a) b else c",
            "list.map { if (it > 0) 1 else 2 }",
            "// open(x) } get y\n/* suspend { /* } */ */",
            "val s = \"open(x) ${a.b { c }} }\"\nval t = \"\"\"{ \"open(x)\" }\"\"\"\"\nval c = '\"'\nval `open(x)` = 1",
        ] {
            assert!(matches!(plain_kotlin(source), Cow::Borrowed(_)), "{source}");
        }
    }
}
