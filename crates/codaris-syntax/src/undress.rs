//! Macros that decorate a declaration (`API int open(void)`, `void lock() ACQUIRE(mu) {`) leave a parser without them
//! at a loss. They are written over with blanks: every other byte keeps its place, and no line moves.

mod rows;

use std::borrow::Cow;
use std::collections::HashSet;

/// C or C++ without what only the preprocessor understands: of the same length, every line in its place.
#[must_use]
pub fn plain_c(source: &str) -> Cow<'_, str> {
    let quiet = quiet(source);
    let unfolded = unfold(quiet.as_deref().unwrap_or(source)).or(quiet);
    let text = unfolded.as_deref().unwrap_or(source).as_bytes();
    let rows = rows::trimmed(text, &tokens(text)).and_then(|t| String::from_utf8(t).ok());
    let rows = rows.or(unfolded);
    match undress(rows.as_deref().unwrap_or(source)) {
        Some(text) => text.into(),
        None => rows.map_or(source.into(), Into::into),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Word,
    /// All capitals: what macros are called by.
    Loud,
    Sign,
}

#[derive(Clone, Copy)]
struct Token {
    kind: Kind,
    from: usize,
    to: usize,
    /// First of its line.
    first: bool,
    /// A directive stands between it and the token before.
    apart: bool,
}

fn is_loud(word: &[u8]) -> bool {
    word.len() > 2
        && word.iter().any(u8::is_ascii_uppercase)
        && word
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

fn tokens(text: &[u8]) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let (mut at, mut first, mut apart) = (0, true, true);
    while at < text.len() {
        let byte = text[at];
        if byte == b'\n' {
            first = true;
            at += 1;
        } else if byte.is_ascii_whitespace() {
            at += 1;
        } else if byte == b'#' && first {
            // A directive, with the lines that a backslash adds.
            while at < text.len()
                && !(text[at] == b'\n'
                    && text[..at].iter().rev().find(|b| **b != b'\r') != Some(&b'\\'))
            {
                at += 1;
            }
            apart = true;
        } else if text[at..].starts_with(b"//") {
            while at < text.len() && text[at] != b'\n' {
                at += 1;
            }
        } else if text[at..].starts_with(b"/*") {
            at += 2;
            while at < text.len() && !text[at..].starts_with(b"*/") {
                at += 1;
            }
            at = (at + 2).min(text.len());
        } else if byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80 {
            let from = at;
            while at < text.len()
                && (text[at].is_ascii_alphanumeric() || text[at] == b'_' || text[at] >= 0x80)
            {
                at += 1;
            }
            // `R"(…)"`
            if text.get(at) == Some(&b'"') && text[from..at].ends_with(b"R") {
                let open = text[at..].iter().position(|b| *b == b'(');
                if let Some(open) = open.filter(|o| *o < 20) {
                    let mut end = vec![b')'];
                    end.extend_from_slice(&text[at + 1..at + open]);
                    end.push(b'"');
                    while at < text.len() && !text[at..].starts_with(&end) {
                        at += 1;
                    }
                    at = (at + end.len()).min(text.len());
                }
            }
            let kind = match is_loud(&text[from..at]) {
                true => Kind::Loud,
                false => Kind::Word,
            };
            out.push(Token {
                kind,
                from,
                to: at,
                first,
                apart,
            });
            (first, apart) = (false, false);
        } else {
            let from = at;
            at += 1;
            if byte == b'"' || byte == b'\'' {
                while at < text.len() && text[at] != byte && text[at] != b'\n' {
                    at += if text[at] == b'\\' { 2 } else { 1 };
                }
                at = (at + 1).min(text.len());
            } else if byte.is_ascii_digit() {
                while at < text.len()
                    && (text[at].is_ascii_alphanumeric() || matches!(text[at], b'.' | b'\''))
                {
                    at += 1;
                }
            }
            out.push(Token {
                kind: Kind::Sign,
                from,
                to: at,
                first,
                apart,
            });
            (first, apart) = (false, false);
        }
    }
    out
}

/// Behind the `>` that closes a list of template parameters. Inside parentheses it only compares.
fn end_of_template(all: &[Token], text: &[u8], from: usize) -> usize {
    let (mut angles, mut parens) = (0i32, 0i32);
    for (at, token) in all.iter().enumerate().skip(from).take(400) {
        if token.kind != Kind::Sign {
            continue;
        }
        match text[token.from] {
            b'(' => parens += 1,
            b')' => parens -= 1,
            b'<' if parens == 0 => angles += 1,
            b'>' if parens == 0 => {
                angles -= 1;
                if angles == 0 {
                    return at + 1;
                }
            }
            b';' | b'{' => return from,
            _ => {}
        }
    }
    from
}

/// Template parameters without a name, such as `typename = std::enable_if_t<…>`: conditions, that say nothing about
/// calls and that the grammar often reads wrong. Each with the comma before it.
fn conditions(all: &[Token], text: &[u8], from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if to <= from + 1 {
        return out;
    }
    let sign = |at: usize| match all[at].kind {
        Kind::Sign => text[all[at].from],
        _ => 0,
    };
    let (mut angles, mut parens) = (0i32, 0i32);
    // The comma or `<` before the parameter, and its first `=`.
    let (mut start, mut equals) = (from, None);
    for at in from..to {
        match sign(at) {
            b'(' => parens += 1,
            b')' => parens -= 1,
            b'<' if parens == 0 => angles += 1,
            b'>' if parens == 0 => angles -= 1,
            b'=' if parens == 0 && angles == 1 && equals.is_none() => equals = Some(at),
            _ => {}
        }
        let ends = parens == 0 && (angles == 0 || angles == 1 && sign(at) == b',');
        if !ends || at == from {
            continue;
        }
        if let Some(equals) = equals.filter(|e| *e > start + 1) {
            let before = &text[all[equals - 1].from..all[equals - 1].to];
            let bare = matches!(before, b"typename" | b"class" | b">" | b"*" | b"type");
            if bare && start > from {
                out.push((all[start].from, all[at - 1].to));
            }
        }
        (start, equals) = (at, None);
    }
    out
}

/// Whether one argument is a type (`const char`) or an operator (`<=`), which no function takes.
fn no_value(argument: &[Token], text: &[u8]) -> bool {
    let word = |token: &Token| &text[token.from..token.to];
    let Some(first) = argument.first() else {
        return false;
    };
    // `PRAGMA(diagnostic push)`
    let plain = |at: usize| {
        argument.get(at).is_some_and(|t| t.kind == Kind::Word)
            && !matches!(
                word(&argument[at]),
                b"new"
                    | b"sizeof"
                    | b"typename"
                    | b"throw"
                    | b"delete"
                    | b"not"
                    | b"struct"
                    | b"class"
                    | b"co_await"
                    | b"alignof"
            )
    };
    if plain(0)
        && plain(1)
        && argument
            .iter()
            .all(|t| t.kind != Kind::Sign || text[t.from] == b'"')
    {
        return true;
    }
    // `WARNING_OFF(c++98-compat)`
    let sign = |at: usize| argument.get(at).map(word) == Some(b"+");
    if sign(1) && sign(2) && argument.get(3).is_some_and(|t| word(t)[0].is_ascii_digit()) {
        return true;
    }
    let signs = |token: &Token| {
        matches!(
            word(token),
            b"<" | b">" | b"=" | b"!" | b"+" | b"-" | b"*" | b"/" | b"%" | b"&" | b"|"
        )
    };
    if argument.iter().all(signs) {
        return true;
    }
    let typed = matches!(
        word(first),
        b"const"
            | b"void"
            | b"char"
            | b"int"
            | b"bool"
            | b"float"
            | b"double"
            | b"unsigned"
            | b"long"
            | b"short"
    ) || argument.len() == 1 && word(first).ends_with(b"_t");
    typed
        && argument.iter().all(|token| {
            token.kind != Kind::Sign || matches!(word(token), b"*" | b"&" | b":" | b"<" | b">")
        })
}

/// `Error &`, `const shelf::Error &`
fn is_reference(argument: &[Token], text: &[u8]) -> bool {
    let names = |token: &Token| token.kind != Kind::Sign || text[token.from] == b':';
    let ends = |token: &Token| token.kind == Kind::Sign && text[token.from] == b'&';
    match argument {
        [] => true,
        [path @ .., last] => {
            !path.is_empty()
                && path.iter().all(names)
                && (ends(last) || path.len() > 1 && names(last))
        }
    }
}

const BEFORE: &[&[u8]] = &[
    b"static",
    b"inline",
    b"extern",
    b"const",
    b"constexpr",
    b"virtual",
    b"explicit",
    b"friend",
    b"typedef",
    b"template",
    b"public",
    b"private",
    b"protected",
    b"else",
    b"do",
];

/// Words that start a type or a declaration: no name of a type stands before them.
const MAKE_TYPES: &[&[u8]] = &[
    b"char",
    b"double",
    b"enum",
    b"extern",
    b"float",
    b"inline",
    b"int",
    b"long",
    b"short",
    b"signed",
    b"static",
    b"struct",
    b"union",
    b"unsigned",
    b"void",
];

/// Words behind which a name in capitals is a value or a type.
const NO_TYPES: &[&[u8]] = &[
    b"return",
    b"case",
    b"struct",
    b"union",
    b"enum",
    b"class",
    b"sizeof",
    b"volatile",
    b"unsigned",
    b"new",
    b"in",
    b"typename",
    b"delete",
    b"goto",
    b"throw",
];

/// Words that say how far a pointer reaches: the word before them is a type.
const REACHES: &[&[u8]] = &[
    b"CONST",
    b"FAR",
    b"HUGE",
    b"NEAR",
    b"RESTRICT",
    b"UNALIGNED",
    b"VOLATILE",
];

/// Words of the languages that may stand before a type.
const KEYWORDS: &[&[u8]] = &[
    b"_Atomic",
    b"_Noreturn",
    b"_Thread_local",
    b"alignas",
    b"auto",
    b"bool",
    b"break",
    b"case",
    b"char",
    b"class",
    b"co_await",
    b"co_return",
    b"co_yield",
    b"concept",
    b"const",
    b"consteval",
    b"constexpr",
    b"constinit",
    b"continue",
    b"default",
    b"delete",
    b"do",
    b"double",
    b"else",
    b"enum",
    b"explicit",
    b"export",
    b"extern",
    b"final",
    b"float",
    b"friend",
    b"goto",
    b"if",
    b"import",
    b"inline",
    b"int",
    b"long",
    b"module",
    b"mutable",
    b"namespace",
    b"new",
    b"operator",
    b"private",
    b"protected",
    b"public",
    b"register",
    b"requires",
    b"restrict",
    b"return",
    b"short",
    b"signed",
    b"sizeof",
    b"static",
    b"struct",
    b"template",
    b"thread_local",
    b"throw",
    b"typedef",
    b"typename",
    b"union",
    b"unsigned",
    b"using",
    b"virtual",
    b"void",
    b"volatile",
    b"wchar_t",
];

/// The same text with decorations blanked, or nothing where there are none.
fn undress(source: &str) -> Option<String> {
    let text = source.as_bytes();
    let all = tokens(text);
    let sign = |at: usize| match all.get(at) {
        Some(token) if token.kind == Kind::Sign => text[token.from],
        _ => 0,
    };
    let is_word = |at: usize| all.get(at).is_some_and(|t| t.kind != Kind::Sign);
    // Behind a balanced pair that opens at `at`.
    let skip = |mut at: usize, open: u8, close: u8, most: usize| {
        let (end, mut depth) = (at + most, 0);
        while at < all.len() && at < end {
            match sign(at) {
                b if b == open => depth += 1,
                b if b == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(at + 1);
                    }
                }
                b';' | b'{' if open == b'<' => return None,
                _ => {}
            }
            at += 1;
        }
        None
    };
    let word_at = |at: usize| all.get(at).map_or(&b""[..], |t| &text[t.from..t.to]);
    // Names that a constructor can have.
    let classes: HashSet<&[u8]> = (1..all.len())
        .filter(|at| matches!(word_at(at - 1), b"class" | b"struct"))
        .chain((3..all.len()).filter(|at| {
            all[at - 1].kind == Kind::Loud && matches!(word_at(at - 2), b"class" | b"struct")
        }))
        .map(word_at)
        .collect();
    let mut gone: Vec<(usize, usize)> = Vec::new();
    let mut numbers: Vec<(usize, usize)> = Vec::new();
    let mut named: Vec<usize> = Vec::new();
    let mut empty: Vec<(usize, usize)> = Vec::new();
    let mut last_gone = false;
    // Was what went last written behind parameters?
    let mut last_behind = false;
    let mut at = 0;
    // Where the parameters of the last `template <` end.
    let mut template = 0;
    while at < all.len() {
        let token = all[at];
        if &text[token.from..token.to] == b"template" && sign(at + 1) == b'<' {
            template = end_of_template(&all, text, at + 1);
            // `template <class T> ::std::string f()`: the grammar asks what `T> ::std` is.
            if template > 0 && sign(template) == b':' && sign(template + 1) == b':' {
                gone.push((all[template].from, all[template + 1].to));
            }
            gone.extend(conditions(&all, text, at + 1, template));
        }
        if token.kind != Kind::Loud {
            let word = &text[token.from..token.to];
            // `local size_t bound(size_t n) {`: no two names stand before a third, so the first is a macro.
            let opens =
                token.apart || at == 0 || last_gone || matches!(sign(at - 1), b';' | b'{' | b'}');
            let opens = token.first && opens;
            let given = at > 0 && matches!(sign(at - 1), b'(' | b',');
            if token.kind == Kind::Word && (opens || given) && !KEYWORDS.contains(&word) {
                let name = |one: usize| &text[all[one].from..all[one].to];
                let fixed = |one: usize| matches!(name(one), b"const" | b"volatile");
                let mut one = at + 1;
                while all.get(one).is_some_and(|t| !t.first) && (is_word(one) || sign(one) == b'*')
                {
                    one += 1;
                }
                // Between the first word and the last, which is the name.
                let between = || (at + 1..one.saturating_sub(1)).filter(|n| is_word(*n));
                let types = || between().filter(|n| !fixed(*n));
                let typed = types().any(|n| all[n].kind == Kind::Word)
                    || between().any(fixed) && types().next().is_some();
                let makes = is_word(at + 1) && MAKE_TYPES.contains(&name(at + 1));
                let named = one > at + 1 && all[one - 1].kind == Kind::Word;
                let ends = matches!(sign(one), b'(' | b'[' | b'=' | b';' | b',');
                if named && ends && typed && opens || makes {
                    gone.push((token.from, token.to));
                    last_gone = true;
                    at += 1;
                    continue;
                }
            }
            if (word.starts_with(b"PRI") || word.starts_with(b"SCN"))
                && at > 0
                && sign(at - 1) == b'"'
            {
                gone.push((token.from, token.to));
            }
            // `template <class T = Text<> >`: the grammar loses its way behind the empty pair.
            let bare_pair = sign(at + 1) == b'<' && sign(at + 2) == b'>';
            if bare_pair
                && token.kind == Kind::Word
                && !matches!(word, b"template" | b"operator")
                && matches!(sign(at + 3), b'>' | b',')
            {
                gone.push((all[at + 1].from, all[at + 2].to));
            }
            // `unsigned(size)` turns a value into a number; the grammar knows only `int(size)`.
            if matches!(word, b"unsigned" | b"signed" | b"long" | b"short")
                && sign(at + 1) == b'('
                && !matches!(sign(at + 2), b'*' | b'&')
            {
                numbers.push((token.from, token.to));
            }
            // `f(T a, typename enable_if<…>::type* = nullptr)`: the grammar wants a name there.
            if word == b"*"
                && sign(at + 1) == b'='
                && at > 0
                && all[at - 1].kind != Kind::Sign
                && all[at + 1].from > token.to
            {
                named.push(all[at + 1].from - 1);
            }
            // `Row row = {}` as a parameter: the grammar wants a value there.
            if word == b"="
                && sign(at + 1) == b'{'
                && sign(at + 2) == b'}'
                && matches!(sign(at + 3), b',' | b')')
            {
                empty.push((all[at + 1].from, all[at + 2].to));
            }
            // `extern template class Shelf<int>;` asks the compiler to write it out: nothing is declared or called.
            let written_out = word == b"template"
                && sign(at + 1) != b'<'
                && !matches!(sign(at.wrapping_sub(1)), b'.' | b':' | b'>');
            if written_out && (token.first || word_at(at.wrapping_sub(1)) == b"extern") {
                let end = (at..all.len().min(at + 200)).find(|e| matches!(sign(*e), b'{' | b';'));
                if let Some(end) = end.filter(|e| sign(*e) == b';') {
                    let from = if word_at(at.wrapping_sub(1)) == b"extern" {
                        at - 1
                    } else {
                        at
                    };
                    gone.push((all[from].from, all[end].to));
                    at = end + 1;
                    last_gone = false;
                    continue;
                }
            }
            // `using Base<T>::append;`
            if word == b"using" {
                let end =
                    (at..all.len().min(at + 60)).find(|e| matches!(sign(*e), b'=' | b';' | b'{'));
                let end = end.filter(|e| sign(*e) == b';').unwrap_or(at);
                if let Some(open) = (at..end).find(|e| sign(*e) == b'<') {
                    if let Some(close) = skip(open, b'<', b'>', 60).filter(|c| *c < end) {
                        gone.push((all[open].from, all[close - 1].to));
                    }
                }
            }
            // `decltype(size)(1)`
            if word == b"decltype" && sign(at + 1) == b'(' {
                let behind = skip(at + 1, b'(', b')', 60);
                if let Some(behind) = behind.filter(|b| sign(*b) == b'(' && sign(b + 1) != b'*') {
                    gone.push((token.from, all[behind - 1].to));
                    at = behind;
                    last_gone = false;
                    continue;
                }
            }
            // `return typename Shelf::key(3);`: the grammar knows it only where a type is asked for.
            if word == b"typename" && at > 0 && template <= at {
                let mut one = at + 1;
                while is_word(one) && sign(one + 1) == b':' && sign(one + 2) == b':' {
                    one += 3;
                }
                let value = one > at + 1 && is_word(one) && matches!(sign(one + 1), b'(' | b'{');
                let asked = matches!(sign(at - 1), b'(' | b',' | b'=' | b'{')
                    || word_at(at - 1) == b"return";
                if value && asked {
                    gone.push((token.from, token.to));
                }
            }
            // `enum : long { ONE }`
            if word == b"enum" {
                let mut one = at + 1;
                while is_word(one) {
                    one += 1;
                }
                if sign(one) == b':' && sign(one + 1) != b':' {
                    let end =
                        (one..all.len().min(one + 12)).find(|e| matches!(sign(*e), b'{' | b';'));
                    let end = end.filter(|e| sign(*e) == b'{');
                    if let Some(end) = end {
                        gone.push((all[one].from, all[end - 1].to));
                    }
                }
            }
            last_gone = false;
            at += 1;
            continue;
        }
        let before = at.checked_sub(1).map(|b| all[b]);
        let front = token.apart
            || last_gone
            || before.is_none_or(|b| match b.kind {
                Kind::Sign => matches!(text[b.from], b';' | b'}' | b'{' | b'>' | b':'),
                _ => BEFORE.contains(&&text[b.from..b.to]),
            });
        let bare = at + 1;
        let next = match sign(bare) {
            b'(' => skip(bare, b'(', b')', 400),
            _ => Some(bare),
        };
        let Some(next) = next else {
            last_gone = false;
            at += 1;
            continue;
        };
        let word_before = before.map_or(&b""[..], |b| match b.kind {
            Kind::Word => &text[b.from..b.to],
            _ => b"",
        });
        // `if LIKELY (ready)`
        if matches!(word_before, b"if" | b"while") && sign(bare) == b'(' {
            gone.push((token.from, token.to));
            at = bare;
            continue;
        }
        // `template <typename T, ENABLE_IF(is_small<T>::value)>`, with the comma that sets it off.
        if at < template && next > bare {
            let comma = before.filter(|_| at > 0 && sign(at - 1) == b',');
            match (comma, sign(next)) {
                (Some(comma), b'>' | b',') => gone.push((comma.from, all[next - 1].to)),
                (None, b',') => gone.push((token.from, all[next].to)),
                _ => {}
            }
            at = next;
            continue;
        }
        // `f(int size UNUSED)`
        let typed = at > 1
            && !word_before.is_empty()
            && !matches!(
                word_before,
                b"return" | b"case" | b"sizeof" | b"new" | b"const"
            )
            && (all[at - 2].kind != Kind::Sign || matches!(sign(at - 2), b'*' | b'&' | b'>'));
        if typed && next == bare && matches!(sign(next), b')' | b',') {
            gone.push((token.from, token.to));
            at = next;
            continue;
        }
        // `API size_t open(`: a type and a name still follow.
        let declares = || {
            let mut one = next;
            // `API ~Shelf()`
            if sign(one) == b'~' {
                return true;
            }
            if !is_word(one) {
                return false;
            }
            // `ENABLE_IF((is_shelf<T>), (bool)) operator==(const T &other) {`
            if next > bare && word_at(one) == b"operator" {
                return true;
            }
            loop {
                one += 1;
                if sign(one) == b':' && sign(one + 1) == b':' && is_word(one + 2) {
                    one += 2;
                    continue;
                }
                break;
            }
            if sign(one) == b'<' {
                match skip(one, b'<', b'>', 200) {
                    Some(behind) => one = behind,
                    None => return false,
                }
            }
            // `API Shelf(int size) : size_(size) {`
            if sign(one) == b'(' {
                let Some(mut behind) = skip(one, b'(', b')', 400) else {
                    return false;
                };
                while word_at(behind) == b"noexcept" {
                    behind += 1;
                    if sign(behind) == b'(' {
                        behind = skip(behind, b'(', b')', 40).unwrap_or(behind);
                    }
                }
                while matches!(word_at(behind), b"const" | b"override" | b"final") {
                    behind += 1;
                }
                // `API Shelf(Shelf &&other) NOEXCEPT: size_(0) {`
                while all.get(behind).is_some_and(|t| t.kind == Kind::Loud) {
                    behind += 1;
                    if sign(behind) == b'(' {
                        behind = skip(behind, b'(', b')', 40).unwrap_or(behind);
                    }
                }
                let named = classes.contains(word_at(one - 1));
                if next > bare && sign(behind) == b'{' && !token.apart {
                    return true;
                }
                return match sign(behind) {
                    b':' => sign(behind + 1) != b':',
                    b'=' => matches!(word_at(behind + 1), b"default" | b"delete"),
                    b'{' | b';' => named,
                    _ => false,
                };
            }
            while matches!(sign(one), b'*' | b'&') {
                one += 1;
            }
            is_word(one) || sign(one) == b'~'
        };
        let alone = || {
            let ends = all.get(next).is_none_or(|n| n.first || n.apart);
            let open = matches!(
                sign(next),
                b')' | b',' | b'|' | b'&' | b'+' | b'(' | b'=' | b'?' | b':' | b'.'
            );
            let after = before.is_none_or(|b| {
                token.apart || b.kind == Kind::Sign && matches!(text[b.from], b';' | b'}' | b'{')
            });
            // `DWORD`, and on the next line `open_shelf(int of) {`: its type.
            let typed = all.get(next).is_some_and(|n| n.kind == Kind::Word)
                && sign(next + 1) == b'('
                && skip(next + 1, b'(', b')', 400).is_some_and(|b| sign(b) == b'{');
            next == bare && token.first && ends && !open && after && !typed
        };
        // `void lock() ACQUIRE(mu) {`
        let behind = || {
            let mut one = at;
            while one > 0 && all[one - 1].kind == Kind::Word {
                let word = &text[all[one - 1].from..all[one - 1].to];
                if !matches!(word, b"const" | b"noexcept" | b"override" | b"final") {
                    return false;
                }
                one -= 1;
            }
            // `END_TEST` and then `START_TEST(opens) {`: the second is a function, not one more word behind the first.
            let closed = one > 0 && sign(one - 1) == b')' || last_gone && last_behind;
            // `void lock() ACQUIRE(mu) RELEASE(other) {`
            let mut end = next;
            while all.get(end).is_some_and(|t| t.kind == Kind::Loud) && sign(end + 1) == b'(' {
                let Some(more) = skip(end + 1, b'(', b')', 400) else {
                    break;
                };
                end = more;
            }
            // `Lock(Mutex *mu) ACQUIRE(mu) : mu_(mu) {`
            let starts =
                sign(end) == b':' && is_word(end + 1) && matches!(sign(end + 2), b'(' | b'{');
            closed && (sign(end) == b'{' || starts)
        };
        // `VersionSet *const versions_ GUARDED_BY(mu);`: a type and a name stand before it.
        let held = || {
            let typed = at > 1 && (is_word(at - 2) || matches!(sign(at - 2), b'*' | b'&' | b'>'));
            let named = at > 1
                && all[at - 1].kind == Kind::Word
                && !BEFORE.contains(&&text[all[at - 1].from..all[at - 1].to]);
            let first = at > 1 && text[all[at - 2].from..all[at - 2].to] != *b"return";
            next != bare && typed && named && first && matches!(sign(next), b';' | b'=')
        };
        // `class API Shelf {`
        let names = before.is_some_and(|b| {
            matches!(
                &text[b.from..b.to],
                b"class" | b"struct" | b"union" | b"enum"
            )
        }) && all.get(next).is_some_and(|n| n.kind != Kind::Sign);
        // `DEFINE_LIST(const Shelf, <)`: what is given is no value, so there is no call in it.
        let makes = || {
            let ends = sign(next) == b';' || all.get(next).is_none_or(|n| n.first || n.apart);
            let mut depth = 0;
            let mut start = bare + 1;
            let mut odd = false;
            for one in bare..next {
                match sign(one) {
                    b'(' | b'{' | b'[' => depth += 1,
                    b')' | b'}' | b']' => depth -= 1,
                    _ => {}
                }
                if one > bare && (depth == 0 || depth == 1 && sign(one) == b',') {
                    odd |= no_value(&all[start..one], text);
                    start = one + 1;
                }
            }
            next > bare && token.first && ends && odd
        };
        // `ERROR_DEF(Error, NotFound)` and more of the kind, each on a line of its own up to the end of a class.
        let filled = || {
            let opened = last_gone
                || before.is_some_and(|b| matches!(text[b.from], b'{' | b';' | b'}' | b':'));
            if !token.first || next == bare || !opened {
                return false;
            }
            let mut one = at;
            while all
                .get(one)
                .is_some_and(|t| t.kind == Kind::Loud && t.first)
            {
                let behind = match sign(one + 1) {
                    b'(' => skip(one + 1, b'(', b')', 60).unwrap_or(one + 1),
                    _ => one + 1,
                };
                let names = |n: usize| is_word(n) || matches!(sign(n), b',' | b':' | b'<' | b'>');
                if behind > one + 1 && !(one + 2..behind - 1).all(names) {
                    return false;
                }
                one = behind;
            }
            sign(one) == b'}' && all[one].first && sign(one + 1) == b';'
        };
        // `WARNINGS_POP()` as the last line of a class or a file.
        let last = || {
            let ends = all.get(next).is_none_or(|n| n.first && sign(next) == b'}');
            next == bare + 2 && token.first && ends
        };
        // `ASM(("" : "+r"(mask)));`: what only an assembler reads.
        let foreign = || {
            let within = || bare + 1..next;
            let text_at = |one: usize| sign(one) == b'"';
            next > bare
                && within().all(|one| sign(one) != b'?')
                && within().any(|one| {
                    sign(one) == b':'
                        && text_at(one + 1)
                        && (sign(one - 1) == b'(' || text_at(one - 1) || sign(one - 1) == b')')
                })
        };
        // `TRY {` and `} CATCH(Error &) {` open a block. A call before a block is left: `EACH(item, list) {`.
        let opens = sign(next) == b'{'
            && before.is_some_and(|b| {
                b.kind == Kind::Sign
                    && match text[b.from] {
                        b'}' => {
                            next == bare || {
                                let given = &all[bare + 1..next - 1];
                                no_value(given, text) || is_reference(given, text)
                            }
                        }
                        b';' | b'{' => next == bare,
                        _ => false,
                    }
            });
        if opens {
            gone.push((token.from, all[next - 1].to));
            last_gone = false;
            at = next;
            continue;
        }
        // `int API open(void);`, `extern int INTERNAL depth;`
        let after = all
            .get(next)
            .is_some_and(|n| n.kind == Kind::Word && !n.first);
        let held_by_type = before.is_some_and(|b| b.kind == Kind::Word)
            && !BEFORE.contains(&word_before)
            && !NO_TYPES.contains(&word_before)
            && word_before != b"else";
        let between = next == bare
            && !token.first
            && after
            && (held_by_type && matches!(sign(next + 1), b'(' | b';' | b'=' | b'[')
                || at > 1 && sign(at - 1) == b'*' && is_word(at - 2) && sign(next + 1) == b'('
                // `} FAR shelf;`
                || sign(at.wrapping_sub(1)) == b'}' && sign(next + 1) == b';');
        if between {
            gone.push((token.from, token.to));
            last_gone = false;
            at = next;
            continue;
        }
        // `THROWS_AS(read(3), shelf::error &)`: the grammar wants a value behind `&`.
        let given = all.iter().enumerate().take(next.max(1) - 1).skip(bare + 1);
        for (one, token) in given {
            if sign(one) == b'&' && matches!(sign(one + 1), b')' | b',') && is_word(one - 1) {
                gone.push((token.from, token.to));
            }
        }
        // `PRIVATE_UNLESS_TESTED:` stands for `private:`.
        let part = token.first
            && sign(next) == b':'
            && next == bare
            && all.get(next + 1).is_none_or(|n| n.first)
            && before.is_some_and(|b| matches!(text[b.from], b';' | b'}'));
        if part {
            gone.push((token.from, all[next].to));
            last_gone = false;
            at = next + 1;
            continue;
        }
        // `WARNING_OFF(switch-enum)` under a directive or under another of its kind.
        let setting = || {
            let ends = all.get(next).is_none_or(|n| n.first || n.apart);
            let mut within = bare + 1..next.saturating_sub(1);
            let words = within.all(|n| is_word(n) || matches!(sign(n), b'-' | b'+'));
            token.first && next > bare + 2 && ends && words && (token.apart || last_gone)
        };
        // `"%" PRId64 "\n"`
        let joined = || next == bare && at > 0 && sign(at - 1) == b'"' && sign(next) == b'"';
        // `struct state FAR *next;`, `code FAR * FAR *table`, `typedef uch FAR uchf;`
        let reach = || {
            let word = &word_before;
            let given = at > 1
                && (matches!(sign(at - 2), b'(' | b',')
                    || text[all[at - 2].from..all[at - 2].to] == *b"const");
            let typed = before.is_some_and(|b| {
                (b.kind == Kind::Word && !b.apart || b.kind == Kind::Loud && given) && !token.first
            }) && !BEFORE.contains(word)
                && !NO_TYPES.contains(word);
            let again = at > 1
                && sign(at - 1) == b'*'
                && gone
                    .last()
                    .is_some_and(|g| *g == (all[at - 2].from, all[at - 2].to));
            let points = sign(next) == b'*'
                && (is_word(next + 1) || matches!(sign(next + 1), b'*' | b')' | b','));
            let names = at > 1 && text[all[at - 2].from..all[at - 2].to] == *b"typedef";
            let ends = names && is_word(next) && sign(next + 1) == b';';
            next == bare && (typed && (points || ends) || again && points)
        };
        // `SHELF_FIELDS` or `ALL_FIELDS(ONE)`, each alone on a line, the last of them at the end of a type.
        let fields = || {
            let opened = last_gone
                || matches!(word_before, b"")
                    && matches!(before.map_or(0, |b| text[b.from]), b'{' | b';' | b'}');
            let loud = |one: usize| all.get(one).is_some_and(|t| t.kind == Kind::Loud);
            let capital = |one: usize| {
                all.get(one)
                    .is_some_and(|t| text[t.from..t.to].iter().all(u8::is_ascii_uppercase))
            };
            let follows = all.get(next + 1).is_some_and(|t| t.first);
            let whole = next == bare || next == bare + 3 && capital(bare + 1);
            let more = loud(next) && (follows || sign(next + 1) == b'(');
            let ends = all.get(next).is_some_and(|n| n.first) && (sign(next) == b'}' || more);
            token.first && whole && ends && opened
        };
        // `const U8 FAR *p`
        let is_type = next == bare
            && all
                .get(next)
                .is_some_and(|n| n.kind == Kind::Loud && !n.first)
            && sign(next + 1) == b'*'
            // `SHELF_API FILE *open(`
            && (REACHES.contains(&word_at(next)) || !word_at(at).contains(&b'_'))
            && !matches!(word_at(next), b"FILE" | b"DIR");
        // `typedef uint16_t type UNALIGNED;`
        let plain = |one: usize| {
            all[one].kind == Kind::Word && !all[one].first && !KEYWORDS.contains(&word_at(one))
        };
        let trails = next == bare
            && at > 2
            && sign(next) == b';'
            && word_at(at - 3) == b"typedef"
            && plain(at - 2)
            && plain(at - 1);
        // `SHELF_PUBLIC(const char *) shelf_name(int of) {`: the type is what is given.
        let wraps = || {
            let typed = bare + 1..next.saturating_sub(1);
            let first = word_at(bare + 1).first();
            let is_type = first.is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
                && typed
                    .into_iter()
                    .all(|n| is_word(n) || matches!(sign(n), b'*' | b'&' | b':' | b'<' | b'>'));
            let named = is_word(next) && sign(next + 1) == b'(' && !classes.contains(word_at(next));
            let behind = skip(next + 1, b'(', b')', 400);
            next > bare + 2 && front && is_type && named && behind.is_some_and(|b| sign(b) == b'{')
        };
        if wraps() {
            gone.push((token.from, all[bare].to));
            gone.push((all[next - 1].from, all[next - 1].to));
            (last_gone, last_behind) = (false, false);
            at = next;
            continue;
        }
        let is_gone = names
            || trails
            || fields()
            || reach()
            || joined()
            || setting()
            || foreign()
            || last()
            || filled()
            || front && makes()
            || front && !is_type && (declares() || alone())
            || behind()
            || held();
        if is_gone {
            // `friend ENABLE_IF((is<T>), (bool)) operator==(…) {`: without a type the grammar knows no friend.
            if word_before == b"friend" && next > bare && word_at(next) == b"operator" {
                gone.extend(before.map(|b| (b.from, b.to)));
            }
            gone.push((token.from, all[next - 1].to));
        }
        last_behind = is_gone && behind();
        last_gone = is_gone;
        at = if is_gone { next } else { at + 1 };
    }
    if gone.is_empty() && numbers.is_empty() && named.is_empty() && empty.is_empty() {
        return None;
    }
    let mut out = text.to_vec();
    for at in named {
        // Not in the middle of a longer character, nor in place of a line's end.
        if out[at] == b' ' {
            out[at] = b'_';
        }
    }
    for (from, to) in empty {
        out[from] = b'0';
        out[to - 1] = b' ';
    }
    for (from, to) in numbers {
        out[from..to].fill(b' ');
        out[from..from + 3].copy_from_slice(b"int");
    }
    for (from, to) in gone {
        for byte in &mut out[from..to] {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Does a line that is given open an `enum`, whose names follow on lines of their own?
fn opens_enum(line: &[u8]) -> bool {
    let mut words = line.split(|b| !(b.is_ascii_alphanumeric() || *b == b'_'));
    let first = words.next().unwrap_or(b"");
    (first == b"enum" || first == b"typedef" && words.next() == Some(b"enum"))
        && line.ends_with(b"{")
}

/// `ALL_KINDS(ONE)`, alone on its line.
fn is_loud_call(line: &[u8]) -> bool {
    let line = line.strip_suffix(b",").unwrap_or(line);
    let open = line.iter().position(|b| *b == b'(').unwrap_or(0);
    is_loud(line[..open].trim_ascii()) && line.ends_with(b")")
}

/// Comments in a macro of several lines end it for the grammar: blanks take their place. So do the macros that write
/// the names of an `enum`, with the lines that define them there.
fn quiet(source: &str) -> Option<String> {
    let mut out: Option<Vec<u8>> = None;
    let text = source.as_bytes();
    let mut at = 0;
    let mut names = false;
    while at < text.len() {
        // The lines of one directive.
        let mut end = at;
        loop {
            end += text[end..]
                .iter()
                .position(|b| *b == b'\n')
                .map_or(text.len() - end, |n| n + 1);
            let last = &text[at..end];
            let last = last.strip_suffix(b"\n").unwrap_or(last);
            let goes_on = last.strip_suffix(b"\r").unwrap_or(last).ends_with(b"\\");
            if !goes_on || end >= text.len() {
                break;
            }
        }
        let whole = &text[at..end];
        let line = whole.trim_ascii();
        let word = line.strip_prefix(b"#").map(<[u8]>::trim_ascii_start);
        let define = word.is_some_and(|word| word.starts_with(b"define"));
        let undefine = word.is_some_and(|word| word.starts_with(b"undef"));
        names = opens_enum(line) || names && !line.starts_with(b"}");
        if names && (define || undefine || is_loud_call(line)) {
            for byte in &mut out.get_or_insert_with(|| text.to_vec())[at..end] {
                if !matches!(byte, b'\n' | b'\r') {
                    *byte = b' ';
                }
            }
            at = end;
            continue;
        }
        // `#endif /* …`, where the comment ends lines below.
        let from = whole.windows(2).position(|w| w == b"/*").map(|n| at + n);
        let open = from.filter(|from| {
            let ends = text[*from..end].windows(2).skip(2).any(|w| w == b"*/");
            word.is_some() && !define && !ends && !text[at..*from].contains(&b'"')
        });
        if let Some(from) = open {
            let close = text[from..].windows(2).position(|w| w == b"*/");
            let close = close.map_or(text.len(), |n| from + n + 2);
            for byte in &mut out.get_or_insert_with(|| text.to_vec())[from..close] {
                if !matches!(byte, b'\n' | b'\r') {
                    *byte = b' ';
                }
            }
            at = close;
            continue;
        }
        if define && whole.iter().filter(|b| **b == b'\n').count() > 1 {
            let mut one = at;
            while one + 1 < end {
                if text[one] == b'"' {
                    one += 1;
                    while one < end && text[one] != b'"' && text[one] != b'\n' {
                        one += if text[one] == b'\\' { 2 } else { 1 };
                    }
                } else if text[one] == b'/' && text[one + 1] == b'*' {
                    let close = text[one + 2..end].windows(2).position(|w| w == b"*/");
                    let close = close.map_or(end, |n| one + n + 4);
                    for byte in &mut out.get_or_insert_with(|| text.to_vec())[one..close] {
                        if !matches!(byte, b'\n' | b'\r' | b'\\') {
                            *byte = b' ';
                        }
                    }
                    one = close - 1;
                }
                one += 1;
            }
        }
        at = end;
    }
    out.and_then(|out| String::from_utf8(out).ok())
}

/// One line: where it is, and which conditional directive it opens with.
struct Line {
    from: usize,
    to: usize,
    word: &'static str,
}

fn lines(source: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let (mut from, mut goes_on) = (0, "");
    for text in source.split_inclusive('\n') {
        let to = from + text.len();
        let word = match goes_on.is_empty() {
            false => goes_on,
            true => {
                let rest = text
                    .trim_start()
                    .strip_prefix('#')
                    .map_or("", str::trim_start);
                if rest.starts_with("if") {
                    "if"
                } else if rest.starts_with("el") {
                    "else"
                } else if rest.starts_with("endif") {
                    "end"
                } else {
                    ""
                }
            }
        };
        // The lines a backslash adds to a directive go with it.
        let more = text.trim_end().ends_with('\\') && !word.is_empty();
        out.push(Line { from, to, word });
        goes_on = if more { "more" } else { "" };
        from = to;
    }
    out
}

/// Can this stand on its own, whatever is written around it?
fn is_whole(text: &[u8]) -> bool {
    let mut depth = 0i32;
    let mut last = b';';
    let all = tokens(text);
    if let Some(first) = all.first() {
        let word = &text[first.from..first.to];
        if word == b"else"
            || matches!(
                word[0],
                b')' | b'}' | b',' | b'|' | b'&' | b'+' | b'?' | b'=' | b'.'
            )
        {
            return false;
        }
    }
    for token in all {
        last = text[token.to - 1];
        if token.kind != Kind::Sign || token.to - token.from != 1 {
            continue;
        }
        match last {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0 && matches!(last, b';' | b'}' | b',' | b':')
}

/// The text without its conditional directives. Every branch stays where each can stand on its own; of branches
/// that split a statement or a pair of braces only the first does.
fn unfold(source: &str) -> Option<String> {
    let lines = lines(source);
    if !lines.iter().any(|l| l.word == "if") {
        return None;
    }
    let mut out = source.as_bytes().to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for byte in &mut out[from..to] {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
    };
    // Lines where the branches of each open `#if` start.
    let mut open: Vec<(bool, Vec<usize>)> = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        match line.word {
            "" => continue,
            "if" => {
                let text = source[line.from..line.to].trim();
                let never = text.trim_start_matches('#').trim() == "if 0";
                open.push((never, vec![at]));
            }
            "else" => {
                if let Some((_, branches)) = open.last_mut() {
                    branches.push(at);
                }
            }
            "end" => {
                let Some((never, branches)) = open.pop() else {
                    blank(&mut out, line.from, line.to);
                    continue;
                };
                // Inner ones are unfolded already.
                let ends = branches.iter().skip(1).copied().chain([at]);
                let parts: Vec<(usize, usize)> = branches
                    .iter()
                    .zip(ends)
                    .map(|(from, to)| (lines[*from].to, lines[to].from))
                    .collect();
                let whole = !never && parts.iter().all(|(from, to)| is_whole(&out[*from..*to]));
                if !whole {
                    let full = |part: &&(usize, usize)| {
                        out[part.0..part.1].iter().any(|b| !b.is_ascii_whitespace())
                    };
                    // Of a branch for Windows and one for the rest, the one for this machine.
                    let text = &source[lines[branches[0]].from..lines[branches[0]].to];
                    let windows = ["_WIN32", "WIN32", "_MSC_VER", "_WIN64"]
                        .iter()
                        .any(|w| text.contains(w))
                        && !text.contains("ifndef")
                        && !text.contains('!');
                    let windows = windows && !cfg!(windows);
                    let skip = usize::from(never || windows);
                    let kept = parts
                        .iter()
                        .skip(skip)
                        .chain(&parts[..usize::from(windows)]);
                    let mut kept = kept;
                    let kept = kept.find(|p| full(p)).copied();
                    for part in &parts {
                        if Some(*part) != kept {
                            blank(&mut out, part.0, part.1);
                        }
                    }
                }
            }
            _ => {}
        }
        blank(&mut out, line.from, line.to);
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::{undress, unfold};

    #[test]
    fn branches_stay_where_each_is_whole() {
        let whole = "#if A\nint f() { return 1; }\n#else\nint f() { return 2; }\n#endif\n";
        let out = unfold(whole).expect("changed");
        assert_eq!(
            (out.len(), out.matches("int f()").count()),
            (whole.len(), 2)
        );
        let split =
            "#if A && \\\n    B\nint f(int a) {\n#else\nint f() {\n#endif\n  return 1;\n}\n";
        let out = unfold(split).expect("changed");
        let words: Vec<&str> = out.split_whitespace().collect();
        assert_eq!(words.join(" "), "int f(int a) { return 1; }");
        assert_eq!(out.lines().count(), split.lines().count());
        let never = "#if 0\nint gone;\n#else\nint kept;\n#endif\n";
        assert_eq!(unfold(never).expect("changed").trim(), "int kept;");
    }

    fn words(source: &str) -> String {
        let out = undress(source).unwrap_or_else(|| source.to_owned());
        assert_eq!(out.len(), source.len());
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn decorations_go_and_types_stay() {
        assert_eq!(
            words("LIB_API size_t bound(size_t n);"),
            "size_t bound(size_t n);"
        );
        assert_eq!(
            words("template <class T>\nLIB_NODISCARD LIB_INLINE auto format(T t) {"),
            "template <class T> auto format(T t) {"
        );
        assert_eq!(
            words("static ALWAYS U32 read32(void* p) {"),
            "static U32 read32(void* p) {"
        );
        assert_eq!(
            words("DWORD start(HANDLE h);\nFILE *f;"),
            "DWORD start(HANDLE h); FILE *f;"
        );
        assert_eq!(
            words("bool f(int a)\n  LOCKS(mu.get()) {\n}"),
            "bool f(int a) { }"
        );
        assert_eq!(
            words("class A {\nA(M *m) LOCKS(m)\n : m_(m) {}\nSet *const v_ GUARDED_BY(m_);\nint n GUARDED_BY(m_) = 1;\n};"),
            "class A { A(M *m) : m_(m) {} Set *const v_ ; int n = 1; };"
        );
        assert_eq!(
            words("template <typename T, ENABLE_IF(a<T>::value > 0)>\nvoid f(T t);"),
            "template <typename T > void f(T t);"
        );
        assert_eq!(
            words("template <class T, typename = typename enable_if<(sizeof(T) > 1) && !is<T>::value>::type>\nint f(T t);"),
            "template <class T > int f(T t);"
        );
        assert_eq!(
            words("template <class T, class A = less<T>> int f(T t);"),
            "template <class T, class A = less<T>> int f(T t);"
        );
        assert_eq!(
            words("API Shelf(int n UNUSED) : n_(n) {}"),
            "Shelf(int n ) : n_(n) {}"
        );
        assert_eq!(words("x = unsigned(a) << 1;"), "x = int (a) << 1;");
        assert_eq!(words("enum Bits : long { ONE };"), "enum Bits { ONE };");
        assert_eq!(
            words("CHECK_ONE(\"a\", 1);\nint x;"),
            "CHECK_ONE(\"a\", 1); int x;"
        );
        assert_eq!(
            words("CHECK_ONE((void)f(), 1);"),
            "CHECK_ONE((void)f(), 1);"
        );
        assert_eq!(
            words("template <class T>\n::std::string f(T);"),
            "template <class T> std::string f(T);"
        );
        assert_eq!(
            words("struct A {\nint x;\nWARNINGS_POP()\n};\nWARNINGS_POP()"),
            "struct A { int x; };"
        );
        assert_eq!(
            words("struct A {\nBASE_FIELDS\nOWN_FIELDS\nMORE_FIELDS\nALL_OF(X)\n};\nstruct B {\nint x;\nOWN_FIELDS\n};"),
            "struct A { }; struct B { int x; };"
        );
        assert_eq!(
            words("struct state FAR *next;\nvoid f(const char FAR * FAR *a, int FAR *, int n);\ntypedef uch FAR uchf;"),
            "struct state *next; void f(const char * *a, int *, int n); typedef uch uchf;"
        );
        assert_eq!(
            words("local size_t bound(size_t n);\nlocal const char *name = 0;\nLIB int API open(int a);\nLIB const char * API said(int a);\nsize_t API bound(int a);\nlocal ATTR LOOSE size_t f(int a) {}\nlocal const U8 k[2] = {};\nlocal volatile long known;\nlocal int g(k_const char *, const U8 FAR *);\nconst U8 FAR *p;\nextern int HIDDEN depth;\nstruct { int a; } FAR shelf;"),
            "size_t bound(size_t n); const char *name = 0; int open(int a); const char * said(int a); size_t bound(int a); size_t f(int a) {} const U8 k[2] = {}; volatile long known; int g( char *, const U8 *); const U8 *p; extern int depth; struct { int a; } shelf;"
        );
        assert_eq!(
            words("#if A\nWARNING_OFF(switch-enum)\nWARNING_OFF(c++98-compat)\n#endif\nint x;\nstruct A {\ntemplate <class T> ONLY((is<T>), (bool)) operator==(T b) const { return 1; }\ntemplate <class T> ONLY((is<T>), (bool)) same(T b) const { return 1; }\ntemplate <class T> friend ONLY((is<T>), (bool)) operator==(T a, T b) { return 1; }\n};\nchar *f = \"%\" PRId64 \" \";"),
            "#if A #endif int x; struct A { template <class T> operator==(T b) const { return 1; } template <class T> same(T b) const { return 1; } template <class T> operator==(T a, T b) { return 1; } }; char *f = \"%\" \" \";"
        );
        assert_eq!(
            words("template <class A, class B = Text<> >\nstruct C { D<Text<>, int> d; };\ntemplate <> void f();"),
            "template <class A, class B = Text > struct C { D<Text , int> d; }; template <> void f();"
        );
        assert_eq!(words("DEFINE_ALL(const char, <=)\nint x;"), "int x;");
        assert_eq!(
            words("f(int a, enable<T>::type* = nullptr);"),
            "f(int a, enable<T>::type*_= nullptr);"
        );
        assert_eq!(
            words("enum Bits : long; struct A { };"),
            "enum Bits : long; struct A { };"
        );
        assert_eq!(
            words("struct A {\nFAST A(int n) noexcept\n: n_(n) {}\nFAST A(A&&) = default;\n};"),
            "struct A { A(int n) noexcept : n_(n) {} A(A&&) = default; };"
        );
        assert_eq!(words("extern template class A<int>;\nint x;"), "int x;");
        assert_eq!(
            words("template <> int f<int>();"),
            "template <> int f<int>();"
        );
        assert_eq!(words("using a::B<T>::c;"), "using a::B ::c;");
        assert_eq!(words("using c = a::B<T>;"), "using c = a::B<T>;");
        assert_eq!(words("x = decltype(y)(1);"), "x = (1);");
        assert_eq!(words("PRAGMA(diagnostic push)\nint x;"), "int x;");
        assert_eq!(
            words("void f() { ASM((\"\" : \"+r\"(d))); g(); }"),
            "void f() { ; g(); }"
        );
        assert_eq!(
            words("class A {\nint x;\nOPEN_IN_TESTS:\nint y;\n};"),
            "class A { int x; int y; };"
        );
        assert_eq!(words("return typename A::key(3);"), "return A::key(3);");
        assert_eq!(
            words("template <class T, class U = typename T::x> int f(typename T::y a);"),
            "template <class T, class U = typename T::x> int f(typename T::y a);"
        );
        assert_eq!(words("if LIKELY (a) f();"), "if (a) f();");
        assert_eq!(
            words("class LIB_API Shelf : Base {"),
            "class Shelf : Base {"
        );
        assert_eq!(words("BEGIN_EXPORT\n\nstruct A {};"), "struct A {};");
    }

    #[test]
    fn calls_and_values_stay() {
        for source in [
            "int x = MAX_SIZE;",
            "f(A_FLAG, B_FLAG);",
            "if (bad) CHECK(open(1));",
            "CHECK(open(1));\nnext();",
            "f(1,\n  LAST_ONE\n);",
            "int a = b\n  + SOME_SIZE;",
            "const int MAX_SIZE = 3;",
            "return OPEN(3);",
            "Shelf OPEN(3);",
            "Shelf const one = 3;",
            "unsigned long x;",
            "struct shelf *open(int);",
            "return a * SIZE;",
            "x = a * SIZE * b;",
            "if (a) {\n} else if (b) {\n}",
            "const DWORD *p;",
            "return SIZE * n;",
            "static DWORD *p;",
            "a = b ? c : OPEN(3);",
            "g(a, LAST_ONE);",
        ] {
            assert!(undress(source).is_none(), "{source}");
        }
    }

    #[test]
    fn a_wrapped_type_comes_out() {
        let text =
            "int a;\nPUBLIC(const char *) name(const T *const of)\n{\n}\nPUBLIC(int) size(void);\n";
        let out = undress(text).unwrap();
        assert!(out.contains("       const char *  name(const T"));
        assert!(out.contains("PUBLIC(int) size"));
    }

    #[test]
    fn tests_between_macros_stay() {
        let text = "ST(a) {\n  f();\n}\nEND_TEST\n\nSTART_TEST(opens) {\n  g();\n}\nEND_TEST\n";
        let out = undress(text).unwrap();
        assert!(out.contains("START_TEST(opens) {") && !out.contains("END_TEST"));
        let text = "void lock()\n    ACQUIRE(a)\n    RELEASE(b) {\n}\n";
        let out = undress(text).unwrap();
        assert!(!out.contains("ACQUIRE") && !out.contains("RELEASE"));
    }

    #[test]
    fn comments_in_a_macro_go() {
        let text = "#define A(x) \\\n  f(x); /* what \"this\" does */ \\\n  g(\"/* no */\")\nint x; /* stays */\n";
        let out = super::quiet(text).unwrap();
        assert_eq!(out.len(), text.len());
        assert!(!out.contains("does") && out.contains("/* no */") && out.contains("stays"));
        assert_eq!(super::quiet("#define A 1 /* stays */\n"), None);
        let text = "#if A\nint x;\n#endif /* A ||\n  B */\nint y; /* stays */\n";
        let out = super::quiet(text).unwrap();
        assert!(out.len() == text.len() && !out.contains('B') && out.contains("stays"));
        let text = "#define U(a) \\\n  a \\\n\ntypedef enum {\n#define X(a) K_##a,\n  ALL(X)\n#undef X\n  LAST = MAX(1, 2)\n} kind;\n#define B 1\nALL(X)\n";
        let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            words(&super::quiet(text).unwrap()),
            "#define U(a) \\ a \\ typedef enum { LAST = MAX(1, 2) } kind; #define B 1 ALL(X)"
        );
    }
}
