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
/// What can stand before the `get` or `set` of a property.
const MARKS: &[&[u8]] = &[
    b"private",
    b"protected",
    b"internal",
    b"public",
    b"inline",
    b"external",
    b"override",
];
/// Those of them that the grammar takes for nothing else even where they stand as a name.
const MODIFIERS: &[&str] = &[
    "open", "abstract", "final", "sealed", "external", "override", "operator", "infix", "inline",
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

/// Just behind the text that starts at `from`, as far as one line or three quotes go.
fn behind_text(bytes: &[u8], from: usize) -> usize {
    let long = bytes[from..].starts_with(b"\"\"\"");
    let mut at = from + if long { 3 } else { 1 };
    while at < bytes.len() {
        match bytes[at] {
            b'"' if !long => return at + 1,
            b'"' if bytes[at..].starts_with(b"\"\"\"") => {
                at += 3;
                while bytes.get(at) == Some(&b'"') {
                    at += 1;
                }
                return at;
            }
            b'\n' if !long => return at,
            b'\\' if !long => at += 2,
            _ => at += 1,
        }
    }
    at
}

/// Just behind the bracket that closes the one at `from`.
fn behind(bytes: &[u8], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = from;
    while at < bytes.len() && at < from + 8000 {
        match bytes[at] {
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            b'"' => {
                at = behind_text(bytes, at);
                continue;
            }
            b'\'' => {
                at += if bytes.get(at + 1) == Some(&b'\\') {
                    3
                } else {
                    2
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

struct Pass<'a> {
    bytes: &'a [u8],
    /// The source with changes, once there is one.
    out: Option<Vec<u8>>,
    /// The last word looked at, and where its line starts.
    seen: (usize, usize),
}

impl Pass<'_> {
    fn put(&mut self, at: usize, with: &[u8]) {
        let out = self.out.get_or_insert_with(|| self.bytes.to_vec());
        let Some(place) = out.get_mut(at..at + with.len()) else {
            return;
        };
        // A letter that was taken out with what stands around it stays out.
        if with.len() > 1 || place != b" " || !with[0].is_ascii_alphabetic() {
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

    /// Brings a constructor to the line of its class, and what stands before it or, where that takes more lines, the
    /// word alone.
    fn joined(&mut self, from: usize, to: usize, line: usize) {
        let bytes = self.bytes;
        let before = bytes[line..from].trim_ascii();
        let marks = |words: &[u8]| {
            let mut words = words.iter();
            words.all(|b| is_word(*b) || b" @\t.()\"".contains(b))
        };
        // Lines of annotations between the two.
        let mut above = line - 1;
        let head = loop {
            let head = bytes[..above]
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |n| n + 1);
            let words = bytes[head..above].trim_ascii();
            if head == 0
                || words.first() != Some(&b'@')
                || !marks(words)
                || words.windows(6).any(|w| w == b"class ")
            {
                break head;
            }
            above = head - 1;
        };
        let class = &bytes[head..above];
        let named = class.last().is_some_and(|b| is_word(*b) || *b == b'>');
        let indented = matches!(bytes.get(line), Some(b' ' | b'\t'));
        if !named || !indented || !marks(before) || !class.windows(6).any(|w| w == b"class ") {
            return;
        }
        let lines = bytes[above..from].iter().filter(|b| **b == b'\n').count();
        let mut out = vec![b' '];
        let word = &bytes[from..to];
        let last = match (before, lines) {
            ([], _) | (_, 2..) => {
                out.extend_from_slice(word);
                &[][..]
            }
            (before, _) => {
                out.extend_from_slice(before);
                word
            }
        };
        out.resize(out.len() + lines, b'\n');
        let Some(room) = (to - above).checked_sub(out.len() + last.len()) else {
            return;
        };
        out.resize(out.len() + room, b' ');
        out.extend_from_slice(last);
        self.put(above, &out);
    }

    fn word(&mut self, from: usize, to: usize) {
        let bytes = self.bytes;
        let Ok(word) = std::str::from_utf8(&bytes[from..to]) else {
            return;
        };
        let next = bytes.get(to).copied().unwrap_or(b'\n');
        // From the last word on: one line can hold the whole file.
        let (last, line) = self.seen;
        let line = bytes[last..from]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(line, |n| last + n + 1);
        self.seen = (from, line);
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
            "get" | "set" => {
                let start = before
                    .iter()
                    .rposition(|b| b.is_ascii_whitespace())
                    .map_or(0, |n| n + 1);
                let last = &before[start..];
                let marked = MARKS.contains(&last) || last.first() == Some(&b'@');
                if next != b'(' {
                    // `private set`, and `x.get id` or `a and set` where it is a name.
                    // `set = set or bit`: with more behind it, it is one at the start of a line too.
                    let more = bytes.get(to + 1).is_some_and(|b| b"=.+-?![".contains(b));
                    if !marked && (!before.is_empty() || next == b' ' && more) {
                        self.put(from + 1, b"E");
                    }
                    return;
                }
                // `get()` and `set(value)` belong to the property above, `get("/orders") { … }` is a call.
                let end = behind(bytes, to).unwrap_or(to + 1);
                let within = bytes[to + 1..end.max(to + 2) - 1].trim_ascii();
                let accessor = match word {
                    "get" => within.is_empty(),
                    _ => {
                        !within.is_empty()
                            && within.iter().all(|b| is_word(*b) || b" :?<>".contains(b))
                    }
                };
                if (before.is_empty() || marked) && !accessor {
                    self.put(from + 1, b"E");
                } else if accessor && before.trim_ascii_start().first() == Some(&b'@') && marked {
                    self.blank(line, line + before.len());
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
            // `class Order⏎ private constructor(…)`: inside a class the line end ends the declaration.
            "constructor" if line > 0 => self.joined(from, to, line),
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
            soft if SOFT.contains(&soft) => {
                let then = bytes[to..]
                    .iter()
                    .find(|b| **b != b' ' && MODIFIERS.contains(&soft));
                if next == b'(' || then.is_some_and(|b| b":,)=.?!<>[".contains(b)) {
                    self.put(to - 1, &[bytes[to - 1].to_ascii_uppercase()]);
                }
            }
            // `in1.close()` at the start of a line reads like `in 1`.
            name if before.is_empty()
                && name.starts_with("in")
                && name.as_bytes().get(2).is_some_and(u8::is_ascii_digit) =>
            {
                self.put(from, b"I");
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
                // `@Test` at the start of a line: nothing is defined or called by it, and the grammar can take what
                // it stands before for an expression.
                b'@' if bytes.get(at + 1).is_some_and(|b| is_word(*b))
                    && !bytes[at..].starts_with(b"@file:")
                    && matches!(
                        bytes[..at]
                            .iter()
                            .rev()
                            .find(|b| !matches!(b, b' ' | b'\t')),
                        None | Some(b'\n')
                    ) =>
                {
                    let from = at;
                    at += 1;
                    while bytes
                        .get(at)
                        .is_some_and(|b| is_word(*b) || matches!(b, b'.' | b':'))
                    {
                        at += 1;
                    }
                    if bytes.get(at) == Some(&b'(') {
                        at = behind(bytes, at).unwrap_or(at);
                    }
                    line += bytes[from..at].iter().filter(|b| **b == b'\n').count();
                    self.blank(from, at);
                }
                // `prices[id, ]`, `<Key, Value, >`
                b',' if matches!(bytes.get(skip_blank(bytes, at + 1)), Some(b']' | b'>')) => {
                    self.blank(at, at + 1);
                    at += 1;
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
        seen: (0, 0),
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
        becomes("fun <A,\n B,\n> f() {}", "fun <A,\n B \n> f() {}");
        becomes("val a = suspend { 1 }", "val a =         { 1 }");
        becomes("  is Order if (o.open) -> 1", "  is Order             -> 1");
        becomes("val a = $$\"cost $$price\"", "val a =   \"cost $$price\"");
        becomes(
            "annotation class A(val b: Array<Int> = [])",
            "annotation class A(val b: Array<Int> = 0 )",
        );
    }

    #[test]
    fn a_constructor_on_a_line_of_its_own_stays_with_its_class() {
        becomes(
            "class A {\n class B\n  private constructor(a: Int)\n}",
            "class A {\n class B private\n  constructor(a: Int)\n}",
        );
        becomes(
            "class A {\n class B<T>\n  constructor(a: Int)\n constructor(b: Int)\n}",
            "class A {\n class B<T> constructor\n (a: Int)\n constructor(b: Int)\n}",
        );
        becomes(
            "class A\n  @Inject(\")\")\n  internal constructor(a: Int)",
            "class A constructor\n\n                        (a: Int)",
        );
        becomes(
            "var a: Int\n  @Volatile get() = b\n  @Volatile set(value) {}",
            "var a: Int\n            get() = b\n            set(value) {}",
        );
        becomes("a[\n  b,\n]", "a[\n  b \n]");
        becomes("@A(\")\")\n@B fun f() {}", "       \n   fun f() {}");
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
        becomes(
            "fun allow(override: Boolean)",
            "fun allow(overridE: Boolean)",
        );
        becomes("if (bit and set != 0) 1", "if (bit and sEt != 0) 1");
        becomes("set = set or bit", "sEt = sEt or bit");
        becomes("val a = b\nin1.close()", "val a = b\nIn1.close()");
        becomes(
            "val a by b()\nget(\"/orders\") { }",
            "val a by b()\ngEt(\"/orders\") { }",
        );
    }

    #[test]
    fn what_the_grammar_reads_stays_as_it_is() {
        for source in [
            "val x: Int get() = 1",
            "var x = 1\n    private set\n",
            "var x: Int\n    get() = 1\n    set(value) { y = value }\n    private set\n",
            "open class A(open val b: Int, override val c: Int)",
            "fun <T> f() where T : Order {}",
            "open class A { fun f() {\n } }",
            "context(session) { run() }",
            "val x = if (a) b else c",
            "list.map { if (it > 0) 1 else 2 }",
            "@file:JvmName(\"A\")\nval a = b@{ 1 }",
            "// open(x) } get y\n/* suspend { /* } */ */",
            "val s = \"open(x) ${a.b { c }} }\"\nval t = \"\"\"{ \"open(x)\" }\"\"\"\"\nval c = '\"'\nval `open(x)` = 1",
        ] {
            assert!(matches!(plain_kotlin(source), Cow::Borrowed(_)), "{source}");
        }
    }
}
