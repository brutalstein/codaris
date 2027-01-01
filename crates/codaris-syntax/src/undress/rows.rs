//! Words in the row of a declaration that say nothing of its type: `static OWN_INLINE size_t count(`, `T *NONNULL of`.
//! A grammar reads two names in a row as a type and what is declared; whatever more there is, a macro wrote.

use super::{Kind, Token, KEYWORDS, MAKE_TYPES};

/// Words that no declaration of a function holds: what stands behind them is a statement or a value.
const STOPS: &[&[u8]] = &[
    b"and",
    b"asm",
    b"__asm",
    b"__asm__",
    b"break",
    b"case",
    b"catch",
    b"co_await",
    b"co_return",
    b"co_yield",
    b"concept",
    b"continue",
    b"default",
    b"delete",
    b"do",
    b"else",
    b"export",
    b"for",
    b"goto",
    b"if",
    b"import",
    b"module",
    b"namespace",
    b"new",
    b"not",
    b"operator",
    b"or",
    b"private",
    b"protected",
    b"public",
    b"requires",
    b"return",
    b"sizeof",
    b"switch",
    b"template",
    b"throw",
    b"try",
    b"typedef",
    b"typename",
    b"using",
    b"while",
    b"xor",
];

/// Words with brackets of their own that every grammar knows.
const KNOWN: &[&[u8]] = &[
    b"__attribute__",
    b"__attribute",
    b"__declspec",
    b"_Alignof",
    b"alignas",
    b"alignof",
    b"typeof",
    b"__typeof__",
    b"_Alignas",
    b"decltype",
    b"explicit",
    b"noexcept",
    b"__extension__",
    b"__inline",
    b"__inline__",
    b"__restrict",
    b"__restrict__",
    b"__cdecl",
    b"__stdcall",
    b"__fastcall",
];

#[derive(Default)]
struct Edits {
    gone: Vec<(usize, usize)>,
    set: Vec<(usize, u8)>,
}

struct Row<'a> {
    text: &'a [u8],
    all: &'a [Token],
}

/// A name in the row, with its brackets where it has some.
struct Name {
    from: usize,
    to: usize,
    given: bool,
    /// Behind a `*`.
    behind_star: bool,
}

impl Row<'_> {
    fn sign(&self, at: usize) -> u8 {
        match self.all.get(at) {
            Some(token) if token.kind == Kind::Sign => self.text[token.from],
            _ => 0,
        }
    }

    fn word(&self, at: usize) -> &[u8] {
        match self.all.get(at) {
            Some(token) if token.kind != Kind::Sign => &self.text[token.from..token.to],
            _ => b"",
        }
    }

    fn is_loud(&self, at: usize) -> bool {
        self.all.get(at).is_some_and(|t| t.kind == Kind::Loud)
    }

    /// A name that somebody chose: no word of the language.
    fn is_name(&self, at: usize) -> bool {
        let word = self.word(at);
        !word.is_empty()
            && !KEYWORDS.contains(&word)
            && !STOPS.contains(&word)
            && !KNOWN.contains(&word)
    }

    /// Behind the bracket that closes the one at `at`.
    fn behind(&self, at: usize, most: usize) -> Option<usize> {
        let (open, close) = match self.sign(at) {
            b'(' => (b'(', b')'),
            b'<' => (b'<', b'>'),
            _ => return None,
        };
        let mut depth = 0;
        for one in at..self.all.len().min(at + most) {
            match self.sign(one) {
                // `of->size`
                b'>' if self.sign(one - 1) == b'-' => {}
                b'&' | b'|' if open == b'<' && self.sign(one - 1) == self.sign(one) => return None,
                b if b == open => depth += 1,
                b if b == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(one + 1);
                    }
                }
                b';' | b'{' | b'}' if open == b'<' => return None,
                _ => {}
            }
        }
        None
    }

    /// The bracket that the one before `end` closes.
    fn opened(&self, end: usize) -> Option<usize> {
        let mut depth = 0;
        for one in (end.saturating_sub(400)..end).rev() {
            match self.sign(one) {
                b')' => depth += 1,
                b'(' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(one);
                    }
                }
                b';' | b'{' | b'}' if depth == 1 => return None,
                _ => {}
            }
        }
        None
    }

    /// Nothing but what a type is written with, from a word on.
    fn is_type(&self, from: usize, to: usize) -> bool {
        let fits = |n: usize| {
            !self.word(n).is_empty() && !STOPS.contains(&self.word(n))
                || matches!(self.sign(n), b'*' | b'&' | b':' | b'<' | b'>')
        };
        from < to && !self.word(from).is_empty() && (from..to).all(fits)
    }

    /// Words that are never the type: how a function is called, or who may see it.
    fn is_manner(&self, at: usize) -> bool {
        let ends: [&[u8]; 6] = [b"API", b"CALL", b"CALLBACK", b"CDECL", b"ENTRY", b"EXPORT"];
        self.is_loud(at) && ends.iter().any(|e| self.word(at).ends_with(e))
    }

    /// Does `{` follow the bracket at `at`, or the one behind it as in `NAME(open)(int of) {`?
    fn has_body(&self, at: usize) -> bool {
        let behind = self.behind(at, 400);
        let behind = behind.and_then(|b| match self.sign(b) {
            b'(' => self.behind(b, 400),
            _ => Some(b),
        });
        behind.is_some_and(|b| self.sign(b) == b'{')
    }

    fn blank(&self, from: usize, to: usize, out: &mut Edits) {
        out.gone.push((self.all[from].from, self.all[to - 1].to));
    }

    /// `static OWN_INLINE size_t count(`: everything up to the name and its bracket, if that is what stands at `at`.
    fn function(&self, at: usize, out: &mut Edits) {
        let mut names: Vec<Name> = Vec::new();
        let (mut typed, mut star) = (false, false);
        let mut one = at;
        let end = self.all.len().min(at + 40);
        while one < end {
            let word = self.word(one);
            if matches!(self.sign(one), b'*' | b'&') && one > at {
                star = true;
                one += 1;
                continue;
            }
            // `API void *(shelf_open)(int of);`
            if self.sign(one) == b'(' && one > at {
                let bare = self.is_name(one + 1)
                    && self.sign(one + 2) == b')'
                    && self.sign(one + 3) == b'(';
                let declares = bare && (typed || star && !names.is_empty() || names.len() > 1);
                let ends = self.behind(one + 3, 400).map(|b| self.sign(b));
                if !declares || !matches!(ends, Some(b';' | b'{')) {
                    return;
                }
                self.blank(one, one + 1, out);
                self.blank(one + 2, one + 3, out);
                break;
            }
            if word.is_empty() || STOPS.contains(&word) {
                return;
            }
            if matches!(word, b"struct" | b"class" | b"union" | b"enum") {
                // `struct shelf *open(`
                typed = true;
                one += 2;
                continue;
            }
            if !self.is_name(one) {
                let base = !matches!(
                    word,
                    b"extern" | b"inline" | b"static" | b"const" | b"volatile"
                );
                typed |= base && (MAKE_TYPES.contains(&word) || matches!(word, b"bool" | b"auto"));
                one = self.behind(one + 1, 60).unwrap_or(one + 1);
                continue;
            }
            let from = one;
            one += 1;
            loop {
                if self.sign(one) == b'<' {
                    let Some(behind) = self.behind(one, 60) else {
                        return;
                    };
                    one = behind;
                }
                let path = self.sign(one) == b':' && self.sign(one + 1) == b':';
                if !path || self.word(one + 2).is_empty() {
                    break;
                }
                one += 3;
            }
            let given = self.sign(one) == b'(';
            if given {
                let Some(behind) = self.behind(one, 400) else {
                    return;
                };
                // The name of the function, unless a declaration goes on behind the brackets.
                let more = !self.word(behind).is_empty() && !STOPS.contains(&self.word(behind))
                    || matches!(self.sign(behind), b'*' | b'&') && !typed && names.is_empty();
                let more = more && one == from + 1;
                let marks: [&[u8]; 5] = [b"const", b"override", b"final", b"noexcept", b"volatile"];
                // `static void like_printf(1, 0)`, with the name of the function behind it.
                let named = (typed || !names.is_empty())
                    && behind > one + 2
                    && (one + 1..behind).all(|n| self.word(n).is_empty())
                    && self.is_name(behind)
                    && self.sign(behind + 1) == b'(';
                let fits = self.is_loud(from) || named;
                if !more || !fits || marks.contains(&self.word(behind)) {
                    break;
                }
                one = behind;
            }
            names.push(Name {
                from,
                to: one,
                given,
                behind_star: star,
            });
        }
        if one >= end {
            return;
        }
        // `Row *row GUARDED_BY(mu) = nullptr;`: a value, and no function.
        let whole = names.len() + usize::from(typed) > 1;
        if whole && one > 0 && self.is_loud(one.saturating_sub(1)) && !self.has_body(one) {
            return;
        }
        let plain = |n: &&Name| !n.given && !n.behind_star;
        let kept = match typed {
            true => None,
            false => {
                // `size_t`, `Shelf`, `app::row`
                let like_type = |n: &&Name| {
                    let word = self.word(n.from);
                    plain(n)
                        && !self.is_loud(n.from)
                        && (word.ends_with(b"_t")
                            || n.to > n.from + 1
                            || word.iter().any(u8::is_ascii_uppercase))
                };
                let quiet = |n: &&Name| plain(n) && !self.is_loud(n.from);
                let loud = |n: &&Name| plain(n) && !self.is_manner(n.from);
                let found = names.iter().rev().find(like_type);
                let found = found.or_else(|| names.iter().rev().find(quiet));
                let found = found.or_else(|| names.iter().rev().find(loud));
                found
                    .or_else(|| names.iter().rev().find(plain))
                    .map(|n| n.from)
            }
        };
        if !typed && kept.is_none() {
            // `SHELF_EXTERN(const char *) shelf_name(int of);`
            if let [Name { from, to, .. }] = names[..] {
                let base = self.word(from + 2);
                let base = base == b"const" || MAKE_TYPES.contains(&base) || base == b"bool";
                let ends = self.behind(one, 400).map(|b| self.sign(b));
                let ends = matches!(ends, Some(b';' | b'{'));
                if ends && self.is_type(from + 2, to - 1) && (base || self.sign(to - 2) == b'*') {
                    self.blank(from, from + 2, out);
                    self.blank(to - 1, to, out);
                }
            }
            return;
        }
        for name in names.iter().filter(|n| Some(n.from) != kept) {
            self.blank(name.from, name.to, out);
        }
    }

    /// `int print(const char *what, ...) LIKE_PRINTF(1, 2);`: what stands between the brackets of a declaration and its
    /// end.
    fn trailing(&self, at: usize, out: &mut Edits) {
        let Some(open) = self.opened(at) else { return };
        let Some(name) = open.checked_sub(1).filter(|n| self.is_name(*n)) else {
            return;
        };
        let before = name.checked_sub(1);
        let declared = before.is_some_and(|b| {
            let word = self.word(b);
            matches!(
                self.sign(b),
                b'*' | b'&' | b'~' | b'>' | b';' | b'{' | b'}' | b':'
            ) || !word.is_empty() && !STOPS.contains(&word)
        });
        if !declared
            || self.sign(name.wrapping_sub(1)) == b'>' && self.sign(name.wrapping_sub(2)) == b'-'
        {
            return;
        }
        let mut found = Edits::default();
        let mut one = at;
        while one < self.all.len() {
            if matches!(
                self.word(one),
                b"const" | b"noexcept" | b"override" | b"final" | b"volatile"
            ) {
                one = self.behind(one + 1, 60).unwrap_or(one + 1);
            } else if self.is_loud(one) {
                let behind = self.behind(one + 1, 60).unwrap_or(one + 1);
                self.blank(one, behind, &mut found);
                one = behind;
            } else if self.is_name(one) && self.sign(one + 1) == b';' {
                self.blank(one, one + 1, &mut found);
                one += 1;
            } else {
                break;
            }
        }
        let ends = match self.sign(one) {
            b';' | b'{' => true,
            b'=' => {
                matches!(self.word(one + 1), b"default" | b"delete") || self.sign(one + 1) == b'0'
            }
            _ => false,
        };
        if ends {
            out.gone.append(&mut found.gone);
        }
    }

    /// What stands at the start of a parameter: behind `(` or `,`.
    fn parameter(&self, at: usize, out: &mut Edits) {
        let ends = |n: usize| matches!(self.sign(n), b',' | b')' | b'=' | b'[');
        // `f(const TYPE_OF(Shelf) of)`, `f(READS(count) const int *from)`
        let name = at + usize::from(self.word(at) == b"const");
        if self.is_name(name) && self.sign(name + 1) == b'(' {
            let Some(behind) = self.behind(name + 1, 60) else {
                return;
            };
            let more = !self.word(behind).is_empty() && self.stars(behind + 1) > behind + 1
                || self.is_name(behind) && self.is_name(behind + 1);
            let kind = self.word(behind);
            if kind == b"const" || MAKE_TYPES.contains(&kind) || self.is_name(behind) && more {
                self.blank(name, behind, out);
            } else if self.is_type(name + 2, behind - 1) {
                let named = self.stars(behind);
                if self.is_name(named) && ends(named + 1) && (named == behind || name > at) {
                    self.blank(name, name + 2, out);
                    self.blank(behind - 1, behind, out);
                }
            }
            return;
        }
        if !self.is_name(at) {
            return;
        }
        let next = at + 1;
        let kind = self.word(next);
        // `f(UNUSED const char *name)`, and not `f(Shelf const &of)`.
        let behind_const = kind == b"const"
            && !self.word(next + 1).is_empty()
            && (matches!(self.sign(next + 2), b'*' | b'&') || self.is_name(next + 2));
        // `f(UNUSED size_t count)`
        let third = self.is_name(next)
            && (self.is_name(next + 1) && ends(next + 2)
                || matches!(self.sign(next + 1), b'*' | b'&')
                    && self.is_name(next + 2)
                    && ends(next + 3));
        let base = MAKE_TYPES.contains(&kind) || kind == b"bool";
        if base || behind_const || third {
            self.blank(at, next, out);
        }
    }

    /// Behind the stars at `at`.
    fn stars(&self, mut at: usize) -> usize {
        while self.sign(at) == b'*' {
            at += 1;
        }
        at
    }

    /// `LIST_OF(row) rows;`, where the brackets hold a type, and `long wide B32, high B32;`.
    fn field(&self, at: usize, out: &mut Edits) {
        let mut one = at;
        while matches!(
            self.word(one),
            b"const" | b"static" | b"extern" | b"volatile"
        ) {
            one += 1;
        }
        let ends = |n: usize| matches!(self.sign(n), b';' | b',' | b'=' | b'[');
        if self.is_name(one) && self.sign(one + 1) == b'(' {
            let Some(behind) = self.behind(one + 1, 30) else {
                return;
            };
            let named = self.stars(behind);
            let fits = self.is_name(named) && !self.is_loud(named) && ends(named + 1);
            if fits && self.is_type(one + 2, behind - 1) {
                self.blank(one, one + 2, out);
                self.blank(behind - 1, behind, out);
            }
            return;
        }
        while !self.word(one).is_empty() && !STOPS.contains(&self.word(one)) && !self.is_name(one) {
            one += 1;
        }
        if one == at && self.is_name(one) {
            one += 1;
        }
        let mut found = Edits::default();
        loop {
            one = self.stars(one);
            if !self.is_name(one) || !self.is_loud(one + 1) {
                return;
            }
            self.blank(one + 1, one + 2, &mut found);
            one += 2;
            match self.sign(one) {
                b',' => one += 1,
                b';' => break,
                _ => return,
            }
        }
        // `unsigned int SIZE;`: a name in capitals with its type before it.
        out.gone.append(&mut found.gone);
    }

    /// `always(ctx)`, alone on its line and without the `;` that a call ends with.
    fn alone(&self, at: usize, out: &mut Edits) -> bool {
        let first = self.all[at].first && self.is_name(at);
        let Some(behind) = self.behind(at + 1, 30).filter(|_| first) else {
            return false;
        };
        let word = self.word(behind);
        let goes_on = matches!(word, b"const" | b"try" | b"requires") || KNOWN.contains(&word);
        let next = self.all.get(behind).is_some_and(|n| n.first || n.apart);
        let plain = (at + 2..behind - 1).all(|n| !matches!(self.sign(n), b'(' | b'{' | b'"'));
        let is_gone = next
            && plain
            && !goes_on
            && !self.is_loud(at)
            && (!word.is_empty() || self.sign(behind) == b'}');
        if is_gone {
            self.blank(at, behind, out);
        }
        is_gone
    }

    /// `VALUE_OF(ap, char *)`: a type among the values of a call.
    fn values(&self, at: usize, only_last: bool, out: &mut Edits) {
        let Some(behind) = self.behind(at + 1, 60) else {
            return;
        };
        let (mut from, mut depth) = (at + 2, 0);
        for one in at + 2..behind {
            match self.sign(one) {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' if one + 1 < behind => depth -= 1,
                _ => {}
            }
            let ends = one + 1 == behind || depth == 0 && self.sign(one) == b',';
            if !ends {
                continue;
            }
            let first = from + usize::from(self.word(from) == b"const");
            let tagged = matches!(self.word(first), b"struct" | b"union" | b"enum");
            let of_type = |n: usize| {
                MAKE_TYPES.contains(&self.word(n))
                    || self.word(n) == b"bool"
                    || matches!(self.sign(n), b'*' | b'&')
            };
            let base = one > first
                && !self.word(first).is_empty()
                && (first + 2 * usize::from(tagged)..one).all(of_type);
            let star = one > from + 1 && self.sign(one - 1) == b'*';
            let asked = !only_last || one + 1 == behind && from > at + 2;
            // `later(a, b, >)`
            let compares = one > from
                && (from..one).all(|n| matches!(self.sign(n), b'<' | b'>' | b'=' | b'!' | b'|'));
            if asked && (compares || self.is_type(from, one) && (base || star)) {
                self.blank(from, one, out);
                out.set.push((self.all[from].from, b'0'));
            }
            from = one + 1;
        }
    }
}

/// The same text with such words blanked, or nothing where there are none.
pub(super) fn trimmed(text: &[u8], all: &[Token]) -> Option<Vec<u8>> {
    let row = Row { text, all };
    let mut out = Edits::default();
    // Where the parameters of the last `template <` end.
    let mut template = 0;
    // Behind the last macro that stood alone on its line.
    let mut behind_alone = 0;
    for at in 0..all.len() {
        let token = all[at];
        let before = match at {
            0 => 0,
            _ => row.sign(at - 1),
        };
        if token.kind == Kind::Sign {
            match text[token.from] {
                // `T *NONNULL of`
                b'*' | b'&' if row.is_name(at + 1) && row.is_name(at + 2) => {
                    if matches!(row.sign(at + 3), b',' | b')' | b'=' | b'[' | b';') {
                        // `f(Row *row UNUSED)`
                        let last = usize::from(row.is_loud(at + 2) && !row.is_loud(at + 1));
                        row.blank(at + 1 + last, at + 2 + last, &mut out);
                    }
                }
                // `void (APIENTRY *name)(int)`, and `void (APIENTRYP name)(int)`, where the star is in the word.
                b'(' if row.is_name(at + 1) => {
                    let star = usize::from(row.sign(at + 2) == b'*');
                    // `using Opens = bool (APIENTRY *)(int);`
                    let bare = star == 1 && row.sign(at + 3) == b')' && row.sign(at + 4) == b'(';
                    if bare && row.is_loud(at + 1) && at > 0 && row.is_name(at - 1) {
                        row.blank(at + 1, at + 2, &mut out);
                    }
                    let name = at + 2 + star;
                    let calls = row.sign(name + 1) == b')' && row.sign(name + 2) == b'(';
                    if calls && row.is_name(name) && before != b'.' {
                        row.blank(at + 1, at + 2, &mut out);
                        if star == 0 {
                            out.set.push((all[at + 1].from, b'*'));
                        }
                    }
                }
                b')' if row.is_loud(at + 1)
                    || row.is_name(at + 1) && row.sign(at + 2) == b';'
                    || matches!(row.word(at + 1), b"const" | b"noexcept" | b"override")
                        && row.is_loud(at + 2) =>
                {
                    row.trailing(at + 1, &mut out);
                }
                _ => {}
            }
            // `OVERRIDE(int, Shelf, size, )`
            if text[token.from] == b',' && matches!(row.sign(at + 1), b',' | b')') {
                row.blank(at, at + 1, &mut out);
            }
            if matches!(text[token.from], b'(' | b',') {
                row.parameter(at + 1, &mut out);
            }
            continue;
        }
        let word = row.word(at);
        // What a compiler is told beside the language.
        if matches!(word, b"__attribute__" | b"__attribute" | b"__declspec") {
            if let Some(behind) = row.behind(at + 1, 60) {
                row.blank(at, behind, &mut out);
            }
            continue;
        }
        // `.PRIVATE(size) = 3`
        if before == b'.' && token.kind == Kind::Loud && row.sign(at + 1) == b'(' {
            let behind = row.behind(at + 1, 20);
            if let Some(behind) = behind.filter(|b| row.sign(*b) == b'=') {
                row.blank(at + 1, behind, &mut out);
            }
        }
        if word == b"template" && row.sign(at + 1) == b'<' {
            template = row.behind(at + 1, 200).unwrap_or(0);
        }
        // `using typename Base::iterator;`
        if word == b"typename" && at > 0 && row.word(at - 1) == b"using" {
            row.blank(at, at + 1, &mut out);
        }
        // `class Shelf LAST : public Base {`
        if matches!(word, b"class" | b"struct") && row.is_name(at + 1) && row.is_loud(at + 2) {
            let base = row.sign(at + 3) == b':' && row.sign(at + 4) != b':';
            if base || row.sign(at + 3) == b'{' {
                row.blank(at + 2, at + 3, &mut out);
            }
        }
        // `offsetof(struct shelf, row.at[3])`
        if word == b"offsetof" && row.sign(at + 1) == b'(' {
            if let Some(behind) = row.behind(at + 1, 60) {
                let comma = (at..behind).find(|n| row.sign(*n) == b',');
                let inner = comma.filter(|c| c + 2 < behind - 1 && !row.word(c + 1).is_empty());
                if let Some(comma) = inner {
                    row.blank(comma + 2, behind - 1, &mut out);
                }
            }
        }
        // `"version " VERSION`
        if token.kind == Kind::Loud
            && before == b'"'
            && matches!(row.sign(at + 1), b',' | b')' | b';' | b'"')
        {
            row.blank(at, at + 1, &mut out);
        }
        // `enum { ONE OLD(1, ""), TWO }`
        if matches!(before, b'{' | b',') && row.is_name(at) && row.is_loud(at + 1) {
            let behind = row.behind(at + 2, 60);
            if let Some(behind) = behind.filter(|b| matches!(row.sign(*b), b',' | b'}' | b'=')) {
                row.blank(at + 1, behind, &mut out);
            }
        }
        let second = match at {
            0 | 1 => 0,
            _ => row.sign(at - 2),
        };
        let value = matches!(before, b'(' | b',' | b'=' | b'?' | b'!' | b'|')
            || before == b':' && second != b':' && !token.first
            || before == b'&' && second == b'&'
            || at > 0 && row.word(at - 1) == b"return";
        let starts = token.apart
            || matches!(before, b';' | b'{' | b'}')
            || before == b':' && at > 1 && !row.word(at - 2).is_empty() && token.first
            || template == at;
        if row.sign(at + 1) == b'(' && row.is_name(at) {
            // `THROWS(read(1), int);`
            let ends = || {
                let behind = row.behind(at + 1, 400);
                behind.is_some_and(|b| matches!(row.sign(b), b';' | b'<'))
            };
            if word == b"offsetof" {
                // Every grammar knows it.
            } else if before == b'=' && at > 2 && row.word(at - 3) == b"using" {
                // `using Opens = Shelf(int);`
            } else if value || word == b"va_arg" {
                row.values(at, false, &mut out);
            } else if starts && token.kind == Kind::Loud && ends() {
                row.values(at, true, &mut out);
            }
        }
        let starts = starts || behind_alone == at && at > 0;
        if starts && row.alone(at, &mut out) {
            behind_alone = row.behind(at + 1, 30).unwrap_or(0);
        } else if starts {
            row.function(at, &mut out);
            row.field(at, &mut out);
        }
    }
    if out.gone.is_empty() && out.set.is_empty() {
        return None;
    }
    let mut text = text.to_vec();
    for (from, to) in out.gone {
        for byte in &mut text[from..to] {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
    }
    for (at, byte) in out.set {
        text[at] = byte;
    }
    Some(text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::tokens;

    fn words(source: &str) -> String {
        let text = super::trimmed(source.as_bytes(), &tokens(source.as_bytes()));
        let text = text.map_or(source.to_owned(), |t| String::from_utf8(t).unwrap());
        assert_eq!(text.len(), source.len(), "{source}");
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn only_a_type_stays_before_a_name() {
        for (source, out) in [
            (
                "static own_inline size_t\ncount(int a) {",
                "static size_t count(int a) {",
            ),
            (
                "static size_t own_inline count(int a) {",
                "static size_t count(int a) {",
            ),
            (
                "static unused own_inline void *open(void);",
                "static void *open(void);",
            ),
            ("API int OLD(7.5, \"\") print(int a);", "int print(int a);"),
            (
                "static void like_printf(1, 0)\nlog(int a) {",
                "static void log(int a) {",
            ),
            (
                "EXTERN(const char *) name(int a);",
                "const char * name(int a);",
            ),
            (
                "API void *(shelf_open)(int a);",
                "void * shelf_open (int a);",
            ),
            ("LIST_OF(row) *rows;", "row *rows;"),
            ("long wide B32, high B32;", "long wide , high ;"),
            ("always(ctx)\n  close(ctx);", "close(ctx);"),
            (
                "class Shelf LAST : public Base {",
                "class Shelf : public Base {",
            ),
            (
                "int log(const char *f) LIKE(1, 2);",
                "int log(const char *f) ;",
            ),
        ] {
            assert_eq!(words(source), out, "{source}");
        }
    }

    #[test]
    fn only_a_type_stays_in_parameters() {
        for (source, out) in [
            (
                "void f(T *NONNULL a, int *RESTRICT b) {",
                "void f(T * a, int * b) {",
            ),
            (
                "void f(UNUSED const char *a, T const &b) {",
                "void f( const char *a, T const &b) {",
            ),
            ("void f(T *a UNUSED);", "void f(T *a );"),
            ("void f(const LIST_OF(row) *a);", "void f(const row *a);"),
            (
                "typedef void (APIENTRY *name)(int);",
                "typedef void ( *name)(int);",
            ),
            ("x = va_arg(ap, char *);", "x = va_arg(ap, 0 );"),
            ("THROWS(read(3), int);", "THROWS(read(3), 0 );"),
            ("if (later(a, b, >)) x = 1;", "if (later(a, b, 0)) x = 1;"),
            ("x = (const char *)NAME;", "x = (const char *)NAME;"),
        ] {
            assert_eq!(words(source), out, "{source}");
        }
    }

    #[test]
    fn plain_code_stays() {
        for source in [
            "unsigned int SIZE;",
            "return a * b;",
            "int main(int argc, char **argv) {",
            "Shelf shelf(3);",
            "struct shelf *open(int a);",
            "else if (x) CHECK(y);",
            "for (i = 0; i < of->size && read(line, LINE); i++) {",
            "std::vector<Row> rows(3);",
            "Shelf::Shelf(int a, int b) : a_(a) {",
            "a = (DWORD *)(b);",
            "void Lock() override { lock(); }",
            "foo(a, b);",
        ] {
            assert_eq!(
                words(source),
                source.split_whitespace().collect::<Vec<_>>().join(" ")
            );
        }
    }
}
