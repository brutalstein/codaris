//! Types as PHP writes them, in declarations and in the comments above them: `Foo|null`, `list<Foo>`, `class-string<T>`.

use super::super::arc;
use std::sync::Arc;

/// A type as it is written; names mean something only together with the imports of their file.
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) enum Said {
    #[default]
    Nothing,
    /// A number, a text, nothing at all: no value with methods.
    Plain,
    Name(Arc<str>, Vec<Said>),
    /// `self`.
    Own,
    /// `static`, `$this`.
    Late,
    Parent,
    List(Box<Said>),
    Any(Vec<Said>),
    /// `class-string<T>`.
    ClassOf(Box<Said>),
    /// `callable(A): B`: what it takes and hands back.
    Fn(Vec<Said>, Box<Said>),
    /// What a property of the same object holds: `return $this->store;` of a method that says no type.
    Property(Arc<str>),
    /// What the declaration says, and what the comment above it says; the comment counts where it only narrows.
    Told(Box<Said>, Box<Said>),
}

pub(super) fn any(mut all: Vec<Said>) -> Said {
    // `Foo|null`: only an object can be called.
    let named = all.iter().any(|s| *s != Said::Plain);
    all.retain(|s| !named || *s != Said::Plain);
    match all.len() {
        0 => Said::Nothing,
        1 => all.swap_remove(0),
        _ => Said::Any(all),
    }
}

struct Reader<'a> {
    rest: &'a str,
    depth: u32,
}

impl<'a> Reader<'a> {
    fn take(&mut self, mark: &str) -> bool {
        self.rest = self.rest.trim_start_matches([' ', '\t']);
        match self.rest.strip_prefix(mark) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn word(&mut self) -> &'a str {
        self.rest = self.rest.trim_start_matches([' ', '\t']);
        let end = self
            .rest
            .find(|c: char| {
                !(c.is_alphanumeric() || matches!(c, '_' | '\\' | '-' | '$' | ':' | '*'))
            })
            .unwrap_or(self.rest.len());
        // `callable(): Foo`: the colon is no part of a name, `Foo::BAR` is.
        let (word, _) = self.rest.split_at(end);
        let word = match word.find(':') {
            Some(at) if !word[at..].starts_with("::") => &word[..at],
            _ => word,
        };
        self.rest = &self.rest[word.len()..];
        word
    }

    fn list(&mut self, end: &str) -> Vec<Said> {
        let mut out = Vec::new();
        while !self.take(end) && !self.rest.is_empty() && out.len() < 32 {
            out.push(self.union());
            if !self.take(",") && !self.rest.trim_start().starts_with(end) {
                // `array{name: Foo}` and other things that are not followed.
                let Some(at) = self.rest.find(end) else {
                    self.rest = "";
                    break;
                };
                self.rest = &self.rest[at..];
            }
        }
        out
    }

    /// `array{store: Store, size?: int}`: a list of whatever its fields hold.
    fn shape(&mut self) -> Said {
        let mut all = Vec::new();
        while !self.take("}") && !self.rest.is_empty() && all.len() < 64 {
            let whole = self.rest;
            let key = self.word().len();
            // The word ends at a colon, or at the mark of a field that may be missing.
            let named =
                key > 0 && (self.take("?:") || (!self.rest.starts_with("::") && self.take(":")));
            if !named {
                self.rest = whole;
            }
            all.push(self.union());
            if !self.take(",") && !self.rest.trim_start().starts_with('}') {
                let Some(at) = self.rest.find([',', '}']) else {
                    self.rest = "";
                    break;
                };
                self.rest = &self.rest[at..];
                self.take(",");
            }
        }
        all.retain(|s| *s != Said::Nothing);
        match any(all) {
            Said::Nothing => Said::List(Box::new(Said::Plain)),
            said => Said::List(Box::new(said)),
        }
    }

    fn union(&mut self) -> Said {
        self.depth += 1;
        if self.depth > 24 {
            self.rest = "";
            return Said::Nothing;
        }
        let mut all = vec![self.one()];
        while self.take("|") || self.take("&") {
            all.push(self.one());
        }
        self.depth -= 1;
        any(all)
    }

    fn one(&mut self) -> Said {
        let optional = self.take("?");
        let mut found = if self.take("(") {
            let mut inner = self.union();
            if self.take("is ") {
                // `($all is true ? A : B)`: one or the other.
                self.take("not ");
                self.union();
                self.take("?");
                let first = self.union();
                self.take(":");
                inner = any(vec![first, self.union()]);
            }
            self.take(")");
            inner
        } else {
            let name = self.word();
            if name.is_empty() {
                // A quoted text or a sign nobody expects.
                self.rest = self.rest.get(1..).unwrap_or_default();
                return Said::Nothing;
            }
            let args = if self.take("<") {
                self.list(">")
            } else {
                Vec::new()
            };
            if self.take("{") {
                self.shape()
            } else if self.rest.starts_with('(')
                && matches!(name, "callable" | "Closure" | "\\Closure")
            {
                self.take("(");
                let takes = self.list(")");
                let gives = if self.take(":") {
                    self.one()
                } else {
                    Said::Nothing
                };
                Said::Fn(takes, Box::new(gives))
            } else {
                name_of(name, args)
            }
        };
        while self.rest.starts_with("[]") {
            self.rest = &self.rest[2..];
            found = Said::List(Box::new(found));
        }
        match optional {
            true => any(vec![found, Said::Plain]),
            false => found,
        }
    }
}

fn name_of(name: &str, mut args: Vec<Said>) -> Said {
    let lower = name.to_ascii_lowercase();
    match lower.trim_start_matches('\\') {
        "int" | "integer" | "float" | "double" | "string" | "bool" | "boolean" | "null"
        | "void" | "never" | "false" | "true" | "resource" | "scalar" | "numeric"
        | "positive-int" | "negative-int" | "non-negative-int" | "non-empty-string"
        | "numeric-string" | "literal-string" | "array-key" | "callable-string"
        | "lowercase-string" => Said::Plain,
        "mixed" | "object" | "callable" | "" => Said::Nothing,
        "self" => Said::Own,
        "static" | "$this" => Said::Late,
        "parent" => Said::Parent,
        "class-string" | "interface-string" => {
            Said::ClassOf(Box::new(args.pop().unwrap_or_default()))
        }
        "array" | "list" | "iterable" | "non-empty-array" | "non-empty-list" => match args.pop() {
            Some(item) => Said::List(Box::new(item)),
            None => Said::List(Box::new(Said::Nothing)),
        },
        "generator" | "traversable" | "iterator" | "iteratoraggregate" if !args.is_empty() => {
            // `Generator<K, V, S, R>` hands out the second.
            let at = usize::from(args.len() > 1);
            Said::List(Box::new(args.swap_remove(at)))
        }
        _ if lower.contains("::") => Said::Nothing,
        _ => Said::Name(arc(name), args),
    }
}

/// One type at the start of a text, and what follows it.
pub(super) fn read(text: &str) -> (Said, &str) {
    let mut reader = Reader {
        rest: text,
        depth: 0,
    };
    let found = reader.union();
    (found, reader.rest)
}

/// Lines of a `/** … */` that start with one of these tags, without the tag.
pub(super) fn tagged<'a>(comment: &'a str, tags: &'a [&str]) -> impl Iterator<Item = &'a str> {
    let doc = comment.starts_with("/**");
    let lines = comment
        .trim_start_matches('/')
        .trim_end_matches('/')
        .lines();
    lines.filter(move |_| doc).filter_map(move |line| {
        let line = line
            .trim()
            .trim_start_matches('*')
            .trim_end_matches('*')
            .trim();
        let (tag, rest) = line.strip_prefix('@')?.split_once([' ', '\t'])?;
        let tag = tag
            .strip_prefix("phpstan-")
            .or(tag.strip_prefix("psalm-"))
            .unwrap_or(tag);
        tags.contains(&tag).then(|| rest.trim_start())
    })
}

/// The type of `@return`, `@var` without a name.
pub(super) fn tag(comment: &str, name: &str) -> Option<Said> {
    // The last one is the most precise: `@phpstan-return` stands below `@return`.
    tagged(comment, &[name])
        .last()
        .map(|rest| read(rest).0)
        .filter(|s| *s != Said::Nothing)
}

/// `@param Foo $x`, `@var Foo $x`, `@property Foo $x`: types by the name of a variable, without its sign.
pub(super) fn named(comment: &str, tags: &[&str]) -> Vec<(Arc<str>, Said)> {
    let mut out = Vec::new();
    for rest in tagged(comment, tags) {
        let (said, rest) = read(rest);
        let rest = rest.trim_start().trim_start_matches(['&', '.']);
        if let Some(rest) = rest.strip_prefix('$') {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            out.push((arc(&rest[..end]), said));
        }
    }
    out
}

/// `@template T of Foo`, `@template-covariant T`.
pub(super) fn templates(comment: &str) -> Vec<(Arc<str>, Said)> {
    let tags = ["template", "template-covariant", "template-contravariant"];
    let found = tagged(comment, &tags).map(|rest| {
        let mut words = rest.splitn(3, char::is_whitespace);
        let name = words.next().unwrap_or_default();
        let bound = match (words.next(), words.next()) {
            (Some("of" | "as"), Some(bound)) => read(bound).0,
            _ => Said::Nothing,
        };
        (arc(name), bound)
    });
    found.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(name: &str) -> Said {
        Said::Name(arc(name), Vec::new())
    }

    #[test]
    fn types_in_all_their_forms() {
        let of = |text| read(text).0;
        assert_eq!(of("Foo|null $x"), name("Foo"));
        assert_eq!(of("?\\A\\Foo"), name("\\A\\Foo"));
        assert_eq!(of("int|string"), Said::Any(vec![Said::Plain, Said::Plain]));
        assert_eq!(of("Foo[]"), Said::List(Box::new(name("Foo"))));
        assert_eq!(of("array<string, Foo>"), Said::List(Box::new(name("Foo"))));
        assert_eq!(
            of("\\Generator<int, Foo, mixed, void>"),
            Said::List(Box::new(name("Foo")))
        );
        assert_eq!(of("class-string<T>"), Said::ClassOf(Box::new(name("T"))));
        assert_eq!(
            of("callable(int, Foo): Bar"),
            Said::Fn(vec![Said::Plain, name("Foo")], Box::new(name("Bar")))
        );
        assert_eq!(
            of("(Foo|Bar)[]"),
            Said::List(Box::new(Said::Any(vec![name("Foo"), name("Bar")])))
        );
        assert_eq!(of("Box<Foo>"), Said::Name(arc("Box"), vec![name("Foo")]));
        assert_eq!(of("static"), Said::Late);
        assert_eq!(
            of("array{a: Foo, b?: int} $x"),
            Said::List(Box::new(name("Foo")))
        );
        assert_eq!(
            of("array{0: Foo, x?: list<Bar>}|null"),
            Said::List(Box::new(Said::Any(vec![
                name("Foo"),
                Said::List(Box::new(name("Bar")))
            ])))
        );
        assert_eq!(
            of("array{Foo, Bar}"),
            Said::List(Box::new(Said::Any(vec![name("Foo"), name("Bar")])))
        );
        assert_eq!(
            of("($all is true ? Foo : Bar)"),
            Said::Any(vec![name("Foo"), name("Bar")])
        );
        // Nonsense ends.
        of("'a'|<<<(((");
        of("array{a: Foo");
    }

    #[test]
    fn tags_of_a_comment() {
        let comment = "/**\n * Finds one.\n * @template T of Model\n * @param class-string<T> $class what\n * @param Foo ...$rest\n * @return array\n * @phpstan-return list<T>\n */";
        assert_eq!(templates(comment), [(arc("T"), name("Model"))]);
        let params = named(comment, &["param"]);
        assert_eq!(
            params[0],
            (arc("class"), Said::ClassOf(Box::new(name("T"))))
        );
        assert_eq!(params[1], (arc("rest"), name("Foo")));
        assert_eq!(
            tag(comment, "return"),
            Some(Said::List(Box::new(name("T"))))
        );
        // An ordinary comment says nothing.
        assert_eq!(tag("/* @return Foo */", "return"), None);
    }
}
