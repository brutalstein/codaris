//! What a call of a project's own `macro_rules!` macro turns into, as text: only to learn the type of its value.

use std::collections::HashMap;

/// Longer results are not looked at.
const MAX_TEXT: usize = 64 * 1024;
const MAX_NESTED: u32 = 64;

/// Longest first, so that `..=` is not read as `..`. `<<` and `>>` stay apart: they can close type arguments.
const JOINED: &[&str] = &[
    "..=", "...", "=>", "::", "->", "..", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=",
    "/=", "%=", "^=", "&=", "|=",
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Leaf<'t> {
    text: &'t str,
    /// Something separates it from what is before.
    apart: bool,
}

#[derive(Clone, Debug)]
enum Tok<'t> {
    Leaf(Leaf<'t>),
    Group(char, Vec<Tok<'t>>),
}

impl<'t> Tok<'t> {
    fn is(&self, text: &str) -> bool {
        matches!(self, Tok::Leaf(l) if l.text == text)
    }

    fn word(&self) -> Option<&'t str> {
        match self {
            Tok::Leaf(l) if l.text.starts_with(|c: char| c == '_' || c.is_alphabetic()) => {
                let quoted = l.text.ends_with(['"', '\'', '#']);
                (!quoted).then_some(l.text)
            }
            _ => None,
        }
    }
}

/// End of a string that starts here, with its `r##` and the like.
fn string(rest: &str) -> Option<usize> {
    let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    if letters > 2 || !matches!(&rest[..letters], "" | "r" | "b" | "c" | "br" | "cr") {
        return None;
    }
    let raw = rest[..letters].ends_with('r');
    let marks = rest[letters..].bytes().take_while(|b| *b == b'#').count();
    let open = letters + marks;
    if rest.as_bytes().get(open) != Some(&b'"') || (marks > 0 && !raw) {
        return None;
    }
    if raw {
        let close = format!("\"{}", "#".repeat(marks));
        let end = rest[open + 1..].find(&close)?;
        return Some(open + 1 + end + close.len());
    }
    let mut escaped = false;
    for (at, byte) in rest.bytes().enumerate().skip(open + 1) {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return Some(at + 1),
            _ => {}
        }
    }
    None
}

fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Length of the token at the start.
fn length(rest: &str) -> Option<usize> {
    let first = rest.chars().next()?;
    if let Some(end) = string(rest) {
        return Some(end);
    }
    let word = |from: usize| {
        let end = rest[from..].find(|c| !is_word(c));
        end.map_or(rest.len(), |e| from + e)
    };
    if first == '\'' {
        // `'a'` and `'\n'`, or a lifetime.
        let mut chars = rest.char_indices().skip(1);
        let (_, inner) = chars.next()?;
        if inner == '\\' {
            chars.next();
            return chars.find(|(_, c)| *c == '\'').map(|(at, _)| at + 1);
        }
        return match chars.next() {
            Some((at, '\'')) => Some(at + 1),
            _ => Some(word(1)),
        };
    }
    if first.is_ascii_digit() {
        let end = word(0);
        let more = rest[end..].strip_prefix('.');
        return Some(match more {
            Some(more) if more.starts_with(|c: char| c.is_ascii_digit()) => word(end + 1),
            _ => end,
        });
    }
    if is_word(first) {
        let raw = rest
            .strip_prefix("r#")
            .is_some_and(|r| r.starts_with(is_word));
        return Some(word(if raw { 2 } else { 0 }));
    }
    let joined = JOINED.iter().find(|j| rest.starts_with(**j));
    Some(joined.map_or(first.len_utf8(), |j| j.len()))
}

/// Length of the space and comments at the start.
fn gap(rest: &str) -> usize {
    let mut at = 0;
    loop {
        let here = &rest[at..];
        let blank = here.len() - here.trim_start().len();
        let more = if blank > 0 {
            blank
        } else if here.starts_with("//") {
            here.find('\n').unwrap_or(here.len())
        } else if here.starts_with("/*") {
            here.find("*/").map_or(here.len(), |e| e + 2)
        } else {
            return at;
        };
        at += more;
    }
}

fn tokens(text: &str) -> Option<Vec<Tok<'_>>> {
    let mut open: Vec<(char, Vec<Tok>)> = Vec::new();
    let mut here = Vec::new();
    let mut at = 0;
    loop {
        let skipped = gap(&text[at..]);
        at += skipped;
        let rest = &text[at..];
        let Some(first) = rest.chars().next() else {
            return open.is_empty().then_some(here);
        };
        match first {
            '(' | '[' | '{' => {
                if open.len() > MAX_NESTED as usize {
                    return None;
                }
                open.push((first, std::mem::take(&mut here)));
                at += 1;
            }
            ')' | ']' | '}' => {
                let (kind, before) = open.pop()?;
                let inner = std::mem::replace(&mut here, before);
                here.push(Tok::Group(kind, inner));
                at += 1;
            }
            _ => {
                let end = length(rest)?;
                here.push(Tok::Leaf(Leaf {
                    text: rest.get(..end)?,
                    apart: skipped > 0,
                }));
                at += end;
            }
        }
    }
}

/// A part of a rule, on either side of its arrow.
enum Part<'t> {
    Leaf(Leaf<'t>),
    Group(char, Vec<Part<'t>>),
    /// `$name:kind`; without a kind on the right side.
    Var(&'t str, &'t str),
    /// `$( … ) separator operator`
    Repeat(Vec<Part<'t>>, Option<&'t str>, char),
    Crate,
}

fn parts<'t>(all: &[Tok<'t>], left: bool) -> Option<Vec<Part<'t>>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(tok) = all.get(at) {
        at += 1;
        match tok {
            Tok::Group(kind, inner) => out.push(Part::Group(*kind, parts(inner, left)?)),
            Tok::Leaf(leaf) if leaf.text == "$" => {
                let next = all.get(at)?;
                at += 1;
                if let Tok::Group(_, inner) = next {
                    let operator = |tok: Option<&Tok>| match tok {
                        Some(Tok::Leaf(l)) if matches!(l.text, "*" | "+" | "?") => {
                            l.text.chars().next()
                        }
                        _ => None,
                    };
                    let (between, kind) = match operator(all.get(at)) {
                        Some(kind) => (None, kind),
                        None => {
                            let Some(Tok::Leaf(between)) = all.get(at) else {
                                return None;
                            };
                            at += 1;
                            (Some(between.text), operator(all.get(at))?)
                        }
                    };
                    at += 1;
                    out.push(Part::Repeat(parts(inner, left)?, between, kind));
                    continue;
                }
                let name = next.word()?;
                if name == "crate" {
                    out.push(Part::Crate);
                } else if left {
                    if !all.get(at)?.is(":") {
                        return None;
                    }
                    out.push(Part::Var(name, all.get(at + 1)?.word()?));
                    at += 2;
                } else {
                    out.push(Part::Var(name, ""));
                }
            }
            Tok::Leaf(leaf) => out.push(Part::Leaf(*leaf)),
        }
    }
    Some(out)
}

#[derive(Clone, Debug)]
enum Bound<'t> {
    /// The flag marks an expression, which stays one.
    One(Vec<Tok<'t>>, bool),
    Many(Vec<Bound<'t>>),
}

type Names<'t> = HashMap<&'t str, Bound<'t>>;

/// Where an expression, type or pattern ends: at what may follow it.
fn extent(all: &[Tok], kind: &str) -> usize {
    let (mut deep, mut at) = (0u32, 0);
    let mut starts = true;
    while let Some(tok) = all.get(at) {
        let text = match tok {
            Tok::Leaf(leaf) => leaf.text,
            Tok::Group('{', _) if kind == "ty" => break,
            Tok::Group(..) => "",
        };
        let ends = match kind {
            "ty" => matches!(text, "," | ";" | "=>" | "=" | "|" | ":" | "as" | "where"),
            "pat" | "pat_param" => {
                matches!(text, "," | "=>" | "=" | "if" | "in") || kind != "pat" && text == "|"
            }
            _ => matches!(text, "," | ";" | "=>"),
        };
        if ends && deep == 0 {
            break;
        }
        let types = kind == "ty" || at > 0 && all[at - 1].is("::");
        match text {
            "<" if types || deep > 0 => deep += 1,
            ">" => deep = deep.saturating_sub(1),
            // The parameters of a closure hold commas.
            "|" if starts && kind == "expr" => {
                let close = all[at + 1..].iter().position(|t| t.is("|"));
                at += close.map_or(0, |c| c + 1);
            }
            _ => {}
        }
        starts = matches!(tok, Tok::Leaf(l) if matches!(l.text, "=" | "move" | "return" | "&&"));
        at += 1;
    }
    at
}

fn fragment<'t>(all: &[Tok<'t>], kind: &str) -> Option<(usize, Bound<'t>)> {
    let first = all.first();
    let literal = |tok: &Tok| {
        let Tok::Leaf(leaf) = tok else { return false };
        let quoted = leaf.text.ends_with(['"', '#']) || leaf.text.ends_with('\'');
        quoted || leaf.text.starts_with(|c: char| c.is_ascii_digit())
    };
    let count = match kind {
        "ident" => usize::from(first?.word().is_some_and(|w| w != "_")),
        "lifetime" => usize::from(matches!(first?, Tok::Leaf(l) if l.text.starts_with('\''))),
        "tt" => usize::from(first.is_some()),
        "block" => usize::from(matches!(first?, Tok::Group('{', _))),
        "literal" => {
            let minus = usize::from(first?.is("-"));
            let named = first?.is("true") || first?.is("false");
            if named || all.get(minus).is_some_and(literal) {
                minus + 1
            } else {
                0
            }
        }
        "vis" => {
            let named = first.is_some_and(|f| f.is("pub"));
            let inside = matches!(all.get(1), Some(Tok::Group('(', _)));
            let count = usize::from(named) + usize::from(named && inside);
            return Some((count, Bound::One(all[..count].to_vec(), false)));
        }
        "ty" | "path" => extent(all, "ty"),
        "expr" | "expr_2021" | "stmt" => extent(all, "expr"),
        "pat" | "pat_param" => extent(all, kind),
        "meta" => extent(all, "expr"),
        _ => 0,
    };
    let single = count == 1;
    let whole = kind.starts_with("expr") && !single;
    (count > 0).then(|| (count, Bound::One(all[..count].to_vec(), whole)))
}

fn names_in<'t>(parts: &[Part<'t>], out: &mut Vec<&'t str>) {
    for part in parts {
        match part {
            Part::Var(name, _) => out.push(name),
            Part::Group(_, inner) | Part::Repeat(inner, ..) => names_in(inner, out),
            Part::Leaf(_) | Part::Crate => {}
        }
    }
}

/// How many tokens the parts take.
fn fit<'t>(parts: &[Part<'t>], all: &[Tok<'t>], names: &mut Names<'t>) -> Option<usize> {
    let mut at = 0;
    for part in parts {
        match part {
            Part::Leaf(leaf) => {
                if !all.get(at)?.is(leaf.text) {
                    return None;
                }
                at += 1;
            }
            Part::Group(kind, inner) => {
                let Tok::Group(own, held) = all.get(at)? else {
                    return None;
                };
                if own != kind || fit(inner, held, names)? != held.len() {
                    return None;
                }
                at += 1;
            }
            Part::Var(name, kind) => {
                let (count, bound) = fragment(&all[at..], kind)?;
                names.insert(name, bound);
                at += count;
            }
            Part::Crate => return None,
            Part::Repeat(inner, between, kind) => {
                let mut own = Vec::new();
                names_in(inner, &mut own);
                let mut rounds: Vec<Names> = Vec::new();
                loop {
                    let mut from = at;
                    if let Some(between) = between.filter(|_| !rounds.is_empty()) {
                        if !all.get(from).is_some_and(|t| t.is(between)) {
                            break;
                        }
                        from += 1;
                    }
                    let mut round = Names::new();
                    match fit(inner, &all[from..], &mut round) {
                        Some(count) if count > 0 => at = from + count,
                        _ => break,
                    }
                    rounds.push(round);
                    if *kind == '?' {
                        break;
                    }
                }
                if *kind == '+' && rounds.is_empty() {
                    return None;
                }
                for name in own {
                    let each = rounds.iter_mut().filter_map(|r| r.remove(name));
                    let each = each.collect();
                    names.insert(name, Bound::Many(each));
                }
            }
        }
    }
    Some(at)
}

fn put(text: &str, apart: bool, out: &mut String) -> Option<()> {
    if apart {
        out.push(' ');
    }
    out.push_str(text);
    (out.len() <= MAX_TEXT).then_some(())
}

fn close(kind: char) -> char {
    match kind {
        '(' => ')',
        '[' => ']',
        _ => '}',
    }
}

fn copy(all: &[Tok], out: &mut String) -> Option<()> {
    for tok in all {
        match tok {
            Tok::Leaf(leaf) => put(leaf.text, leaf.apart, out)?,
            Tok::Group(kind, inner) => {
                out.push(*kind);
                copy(inner, out)?;
                out.push(close(*kind));
            }
        }
    }
    Some(())
}

fn write<'t>(parts: &[Part<'t>], names: &Names<'t>, home: &str, out: &mut String) -> Option<()> {
    for part in parts {
        match part {
            Part::Leaf(leaf) => put(leaf.text, leaf.apart, out)?,
            Part::Crate => put(home, true, out)?,
            Part::Group(kind, inner) => {
                out.push(*kind);
                write(inner, names, home, out)?;
                out.push(close(*kind));
            }
            Part::Var(name, _) => match names.get(name) {
                Some(Bound::One(all, whole)) => {
                    out.push_str(if *whole { " (" } else { " " });
                    copy(all, out)?;
                    out.push_str(if *whole { ") " } else { " " });
                }
                Some(Bound::Many(_)) => return None,
                None => {
                    out.push_str(" $");
                    out.push_str(name);
                }
            },
            Part::Repeat(inner, between, _) => {
                let mut own = Vec::new();
                names_in(inner, &mut own);
                let count = own.iter().find_map(|n| match names.get(n) {
                    Some(Bound::Many(all)) => Some(all.len()),
                    _ => None,
                });
                for round in 0..count? {
                    if let Some(between) = between.filter(|_| round > 0) {
                        put(between, false, out)?;
                    }
                    let mut here = names.clone();
                    for name in &own {
                        if let Some(Bound::Many(all)) = names.get(name) {
                            here.insert(name, all.get(round)?.clone());
                        }
                    }
                    write(inner, &here, home, out)?;
                }
            }
        }
    }
    Some(())
}

/// The text that `name!(given)` stands for. `home` is what `$crate` is written as.
pub(super) fn expand(definition: &str, given: &str, home: &str) -> Option<String> {
    let given = tokens(given)?;
    let [Tok::Group(_, given)] = given.as_slice() else {
        return None;
    };
    let definition = tokens(definition)?;
    let Some(Tok::Group(_, rules)) = definition.iter().rfind(|t| matches!(t, Tok::Group(..)))
    else {
        return None;
    };
    for rule in rules.split(|t| t.is(";")) {
        let [Tok::Group(_, left), arrow, Tok::Group(_, right)] = rule else {
            continue;
        };
        if !arrow.is("=>") {
            continue;
        }
        let mut names = Names::new();
        let Some(left) = parts(left, true) else {
            continue;
        };
        if fit(&left, given, &mut names) == Some(given.len()) {
            let mut out = String::new();
            write(&parts(right, false)?, &names, home, &mut out)?;
            return Some(out);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_tried_in_order_and_repeats_are_written_out() {
        let sum = "macro_rules! sum { () => { 0 }; ($a:expr $(, $b:expr)* $(,)?) => {{ $crate::add($a $(, $b)*) }}; }";
        let plain = |given: &str| {
            let text = expand(sum, given, "home");
            text.map(|t| t.split_whitespace().collect::<String>())
        };
        assert_eq!(plain("()").as_deref(), Some("0"));
        assert_eq!(
            plain("(1, f(2, 3), |a, b| a,)").as_deref(),
            Some("{home::add(1,(f(2,3)),(|a,b|a))}")
        );
        assert_eq!(plain("(1; 2)"), None);
    }

    #[test]
    fn odd_text_is_refused_without_harm() {
        for given in [
            "(",
            ")",
            "(\"",
            "('",
            "(/*",
            "(r#\"a\")",
            "($)",
            "(é 'é' \\)",
        ] {
            let _ = expand("macro_rules! m { ($($t:tt)*) => { $($t)* } }", given, "h");
        }
        for definition in ["", "m", "m {", "m { ($) => {} }", "m { ($a:tt $(a) => $ }"] {
            assert_eq!(expand(definition, "(1)", "h"), None);
        }
    }
}
