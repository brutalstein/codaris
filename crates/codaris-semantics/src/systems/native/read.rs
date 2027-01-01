//! What a C or C++ file declares: namespaces, types with their members, functions, aliases and includes.

use super::super::{arc, field, host, kids, line, span, text, DefInfo, Span, Written};
use super::ways::{way, By, Way};
use crate::lower::has_token;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Marks {
    /// `static` outside a type, or in a namespace without a name: known to its own file only.
    pub local: bool,
    /// `static` inside a type.
    pub fixed: bool,
    /// Another method can run in its place.
    pub open: bool,
    /// Makes a value of its type.
    pub makes: bool,
    /// Written out here, not only declared.
    pub body: bool,
    /// `int count() const`
    pub steady: bool,
    /// `Row take() &&`, `Row &look() &`: what kind of value it can be called on.
    pub on: By,
    /// `= delete`: written down so that no call may mean it.
    pub gone: bool,
    /// Used only where it is written out: `explicit Shelf(int size)`.
    pub explicit: bool,
    /// `void Printer<int>::run()`: for those arguments of the template alone.
    pub special: bool,
    /// Written for another system, or behind a name that nothing sets.
    pub away: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Func {
    /// None for a function that is only declared here.
    pub def: Option<u32>,
    pub name: Arc<str>,
    /// The namespace, or the type, it is written in: `a::b`.
    pub space: Arc<str>,
    /// `Shelf::` of `int Shelf::count() { … }`.
    pub through: Vec<Arc<str>>,
    /// Position of the type whose braces it stands in.
    pub owner: Option<u32>,
    pub generics: Vec<Arc<str>>,
    pub params: Vec<Written>,
    pub ways: Vec<Way>,
    /// How its result is given back.
    pub back: Way,
    pub least: usize,
    /// Takes any number of arguments after those.
    pub any: bool,
    pub result: Written,
    pub marks: Marks,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Type {
    pub def: u32,
    pub name: Arc<str>,
    pub space: Arc<str>,
    pub generics: Vec<Arc<str>>,
    /// `struct Printer<int>`: found only from inside.
    pub special: bool,
    pub choice: bool,
    pub supers: Vec<Written>,
    pub fields: Vec<(Arc<str>, Written, Way)>,
}

/// Another name for a type, a namespace or a function.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Alias {
    pub name: Arc<str>,
    pub space: Arc<str>,
    pub generics: Vec<Arc<str>>,
    pub to: Written,
    pub way: Way,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Decl {
    pub(super) includes: Vec<Arc<str>>,
    /// Those of them that stand in quotes, and so are not a library's.
    pub(super) own_includes: Vec<Arc<str>>,
    pub(super) types: Vec<Type>,
    pub(super) funcs: Vec<Func>,
    pub(super) aliases: Vec<Alias>,
    /// Variables outside functions.
    pub(super) values: Vec<(Arc<str>, Arc<str>, Written)>,
    /// `using namespace a::b;`, by the namespace it stands in.
    pub(super) opened: Vec<(Arc<str>, Vec<Arc<str>>)>,
    pub(super) macros: Vec<Arc<str>>,
    /// Names that stand for something else: `#define CHAR_TYPE char`.
    pub(super) words: Vec<Arc<str>>,
    pub(super) spaces: Vec<Arc<str>>,
    /// Namespaces that a macro of this file opens: `#define BEGIN namespace app {`.
    pub(super) hidden: Vec<Arc<str>>,
}

pub(super) struct Param<'a> {
    pub name: Option<&'a str>,
    pub ty: Written,
    pub way: Way,
    pub optional: bool,
    pub any: bool,
}

pub(super) struct Reader<'a> {
    source: &'a str,
    away: host::Lines,
    pub decl: Decl,
    pub infos: Vec<DefInfo>,
    pub spans: Vec<Span>,
    /// Definitions by the byte where their node starts.
    pub starts: HashMap<usize, u32>,
    /// Namespaces as the braces show them; only for a file that the grammar did not read whole.
    braced: Vec<(Range<usize>, Arc<str>)>,
}

pub(super) const TYPES: &[&str] = &[
    "class_specifier",
    "struct_specifier",
    "union_specifier",
    "enum_specifier",
];

/// One name for the number types that calls tell apart.
fn number(words: &str) -> &str {
    let has = |word: &str| words.split_whitespace().any(|w| w == word);
    let long = words.split_whitespace().filter(|w| *w == "long").count();
    match (has("unsigned"), long) {
        _ if has("double") => "double",
        _ if has("char") && has("unsigned") => "uchar",
        _ if has("char") && has("signed") => "schar",
        _ if has("char") => "char",
        (true, _) if has("short") => "ushort",
        (false, _) if has("short") => "short",
        (true, 0) => "uint",
        (true, 1) => "ulong",
        (true, _) => "ullong",
        (false, 0) => "int",
        (false, 1) => "long",
        (false, _) => "llong",
    }
}

pub(super) fn join(space: &str, name: &str) -> Arc<str> {
    match space.is_empty() {
        true => arc(name),
        false => arc(&format!("{space}::{name}")),
    }
}

fn pointer(ty: Written, times: usize) -> Written {
    (0..times).fold(ty, |ty, _| Written::Path(vec![arc("*")], vec![ty]))
}

/// The names of `a::b<int>::c`, and what is given to the last of them.
pub(super) fn dotted<'a>(node: Node, source: &'a str) -> (Vec<&'a str>, Vec<Written>) {
    let mut path = Vec::new();
    let mut at = node;
    loop {
        match at.kind() {
            "qualified_identifier" => {
                if let Some(scope) = field(at, "scope") {
                    path.extend(dotted(scope, source).0);
                }
                match field(at, "name") {
                    Some(name) => at = name,
                    None => return (path, Vec::new()),
                }
            }
            "nested_namespace_specifier" => {
                for part in kids(at) {
                    path.extend(dotted(part, source).0);
                }
                return (path, Vec::new());
            }
            "template_type" | "template_function" | "template_method" => {
                let name = field(at, "name").map(|n| text(n, source));
                path.push(name.unwrap_or_default());
                let args = field(at, "arguments").map(kids).unwrap_or_default();
                return (path, args.into_iter().map(|a| written(a, source)).collect());
            }
            "dependent_name" | "dependent_type" => match kids(at).into_iter().next() {
                Some(inner) => at = inner,
                None => return (path, Vec::new()),
            },
            "decltype" => return (vec!["decltype()"], Vec::new()),
            _ => {
                path.push(text(at, source).trim_start_matches("template").trim());
                return (path, Vec::new());
            }
        }
    }
}

/// A type as it is written. References and `const` say nothing about where a call goes and are left out.
pub(super) fn written(node: Node, source: &str) -> Written {
    match node.kind() {
        "primitive_type" => Written::Path(vec![arc(text(node, source))], Vec::new()),
        "sized_type_specifier" => Written::Path(vec![arc(number(text(node, source)))], Vec::new()),
        "type_identifier" | "namespace_identifier" | "identifier" | "field_identifier" => {
            Written::Path(vec![arc(text(node, source))], Vec::new())
        }
        "qualified_identifier" | "template_type" | "template_function" => {
            let (path, args) = dotted(node, source);
            Written::Path(path.into_iter().map(arc).collect(), args)
        }
        "dependent_type" => match kids(node).into_iter().next() {
            Some(inner) => written(inner, source),
            None => Written::Unknown,
        },
        kind if TYPES.contains(&kind) => match field(node, "name") {
            Some(name) => written(name, source),
            None => Written::Unknown,
        },
        "type_descriptor" => {
            let Some(ty) = field(node, "type") else {
                return Written::Unknown;
            };
            let ty = written(ty, source);
            let mut times = 0;
            let mut at = field(node, "declarator");
            while let Some(one) = at {
                match one.kind() {
                    "abstract_pointer_declarator" | "abstract_array_declarator" => times += 1,
                    "abstract_function_declarator" => {
                        let list = field(one, "parameters").map(|p| params(p, source));
                        let list = list.unwrap_or_default().into_iter().map(|p| p.ty);
                        return Written::Fn(list.collect(), Box::new(pointer(ty, times)));
                    }
                    _ => {}
                }
                at = field(one, "declarator").or_else(|| {
                    let inner = kids(one).into_iter().next();
                    inner.filter(|n| n.kind().ends_with("_declarator"))
                });
            }
            pointer(ty, times)
        }
        _ => Written::Unknown,
    }
}

/// What a declarator says beside the type before it.
pub(super) struct Declared<'t> {
    pub name: Option<Node<'t>>,
    /// Where it declares a function, the node with its parameters.
    pub func: Option<Node<'t>>,
    /// A pointer to a function: its parameters.
    pub held: Option<Node<'t>>,
    pub pointers: usize,
}

pub(super) fn declared(node: Node) -> Declared {
    let mut out = Declared {
        name: None,
        func: None,
        held: None,
        pointers: 0,
    };
    let mut at = node;
    loop {
        let next = match at.kind() {
            "pointer_declarator" | "array_declarator" => {
                out.pointers += 1;
                field(at, "declarator")
            }
            "function_declarator" => {
                let inner = field(at, "declarator");
                let held = inner.is_some_and(|n| {
                    n.kind() == "parenthesized_declarator"
                        && kids(n).iter().any(|k| k.kind() == "pointer_declarator")
                });
                match held {
                    true => out.held = Some(at),
                    false => out.func = Some(at),
                }
                inner
            }
            "init_declarator" => field(at, "declarator"),
            "reference_declarator" | "parenthesized_declarator" | "attributed_declarator" => {
                let all = kids(at).into_iter();
                let mut all = all.filter(|n| !matches!(n.kind(), "ms_call_modifier"));
                all.next()
            }
            "identifier"
            | "field_identifier"
            | "type_identifier"
            | "qualified_identifier"
            | "destructor_name"
            | "operator_name"
            | "operator_cast"
            | "template_function"
            | "structured_binding_declarator" => {
                out.name = Some(at);
                None
            }
            _ => None,
        };
        match next {
            Some(next) => at = next,
            None => return out,
        }
    }
}

/// A function that a macro makes.
pub(super) struct Made<'a> {
    pub name: Node<'a>,
    /// The type whose members it knows by their bare names.
    pub within: Option<Node<'a>>,
}

/// `TEST_IMPL(opens) {`, `TEST(Shelf, Opens) {` and `TEST_F(ShelfTest, Opens) {`
pub(super) fn made_by_macro<'a>(node: Node<'a>, source: &str) -> Option<Made<'a>> {
    let loud = |n: Node| {
        let word = text(n, source).as_bytes();
        let fits = |b: &u8| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_';
        word.len() > 3 && word.iter().all(fits)
    };
    let bare = |n: &Node| matches!(n.kind(), "type_identifier" | "identifier");
    let declarator = field(node, "declarator")?;
    match (field(node, "type"), declarator.kind()) {
        (Some(ty), "parenthesized_declarator") if loud(ty) => {
            let name = kids(declarator).into_iter().next().filter(bare)?;
            Some(Made { name, within: None })
        }
        (None, "function_declarator") => {
            field(declarator, "declarator").filter(|n| n.kind() == "identifier" && loud(*n))?;
            let given = kids(field(declarator, "parameters")?);
            let words = given.iter().map(|one| match one.child_count() {
                1 => field(*one, "type").filter(bare),
                _ => None,
            });
            let words: Vec<Node> = words.collect::<Option<_>>()?;
            Some(Made {
                name: *words.last()?,
                within: (words.len() == 2).then(|| words[0]),
            })
        }
        _ => None,
    }
}

/// `operator ==` and `operator"" _view` are written without the space here.
fn operator(name: &str) -> Arc<str> {
    match name.strip_prefix("operator") {
        Some(rest)
            if !rest
                .trim_start()
                .starts_with(|c: char| c.is_alphanumeric() || c == '_') =>
        {
            let rest: String = rest.split_whitespace().collect();
            arc(&format!("operator{rest}"))
        }
        _ => arc(name),
    }
}

/// The type of something declared: that before it, with the stars of its declarator.
pub(super) fn shaped(ty: Written, one: &Declared, source: &str) -> Written {
    match one.held {
        Some(held) => {
            let list = field(held, "parameters").map(|p| params(p, source));
            let list = list.unwrap_or_default().into_iter().map(|p| p.ty);
            Written::Fn(list.collect(), Box::new(ty))
        }
        None => pointer(ty, one.pointers),
    }
}

pub(super) fn params<'a>(list: Node, source: &'a str) -> Vec<Param<'a>> {
    let mut out = Vec::new();
    for one in kids(list) {
        let kind = one.kind();
        if !matches!(
            kind,
            "parameter_declaration"
                | "optional_parameter_declaration"
                | "variadic_parameter_declaration"
        ) {
            continue;
        }
        let ty = field(one, "type").map_or(Written::Unknown, |t| written(t, source));
        let declarator = field(one, "declarator");
        let (name, ty) = match declarator {
            Some(node) if !node.kind().starts_with("abstract") => {
                // `T... rest`
                let node = match node.kind() {
                    "variadic_declarator" => kids(node).into_iter().next().unwrap_or(node),
                    _ => node,
                };
                let it = declared(node);
                let is_function = it.func.is_some();
                let ty = match is_function {
                    true => Written::Unknown,
                    false => shaped(ty, &it, source),
                };
                (it.name.map(|n| text(n, source)), ty)
            }
            Some(node) => {
                let stars = text(node, source);
                let times = stars.matches('*').count() + stars.matches('[').count();
                (None, pointer(ty, times))
            }
            None => (None, ty),
        };
        if matches!(&ty, Written::Path(path, _) if &*path[0] == "void") && name.is_none() {
            continue;
        }
        out.push(Param {
            name,
            ty,
            way: way(one, declarator, source),
            optional: kind != "parameter_declaration",
            any: kind == "variadic_parameter_declaration",
        });
    }
    if has_token(list, "...") {
        out.push(Param {
            name: None,
            ty: Written::Unknown,
            way: Way::default(),
            optional: true,
            any: true,
        });
    }
    out
}

pub(super) fn generics(list: Node, source: &str) -> Vec<Arc<str>> {
    let mut out = Vec::new();
    for one in kids(list) {
        let name = match one.kind() {
            "parameter_declaration" | "optional_parameter_declaration" => {
                field(one, "declarator").and_then(|d| declared(d).name)
            }
            _ => field(one, "name").or_else(|| {
                kids(one)
                    .into_iter()
                    .find(|n| n.kind() == "type_identifier")
            }),
        };
        out.push(name.map_or_else(|| arc("_"), |n| arc(text(n, source))));
    }
    out
}

fn has_word(node: Node, source: &str, word: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|n| {
        n.kind() == word
            || matches!(
                n.kind(),
                "storage_class_specifier"
                    | "virtual"
                    | "virtual_specifier"
                    | "virtual_function_specifier"
            ) && text(n, source) == word
    });
    found
}

/// Where the braces of each namespace open and close, and its whole name; an outer one comes before those in it.
/// Nothing for a text whose braces do not match.
fn braced(plain: &str) -> Vec<(Range<usize>, Arc<str>)> {
    let text = plain.as_bytes();
    let mut out: Vec<(Range<usize>, Arc<str>)> = Vec::new();
    // For each open brace, the namespace it opens.
    let mut open: Vec<Option<usize>> = Vec::new();
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let behind = |from: usize, end: &[u8]| {
        let found = text[from..].windows(end.len()).position(|w| w == end);
        found.map_or(text.len(), |at| from + at + end.len())
    };
    let mut at = 0;
    while at < text.len() {
        match text[at] {
            b'/' if text.get(at + 1) == Some(&b'/') => at = behind(at, b"\n"),
            b'/' if text.get(at + 1) == Some(&b'*') => at = behind(at + 2, b"*/"),
            b'#' if plain[..at].trim_end_matches([' ', '\t']).ends_with('\n') || at == 0 => loop {
                let end = behind(at, b"\n");
                let more = plain[at..end].trim_end().ends_with('\\');
                at = end;
                if !more || at >= text.len() {
                    break;
                }
            },
            b'"' if at > 0 && text[at - 1] == b'R' => {
                let mark = text[at..].iter().position(|b| *b == b'(').unwrap_or(0);
                let end = [b")", &text[at + 1..(at + mark).max(at + 1)], b"\""].concat();
                at = behind(at + 1, &end);
            }
            quote @ (b'"' | b'\'') if quote == b'"' || at == 0 || !is_name(&text[at - 1]) => {
                at += 1;
                while at < text.len() && !matches!(text[at], b'\n') && text[at] != quote {
                    at += 1 + usize::from(text[at] == b'\\');
                }
                at += 1;
            }
            b'{' => {
                open.push(None);
                at += 1;
            }
            b'}' => {
                let Some(closed) = open.pop() else {
                    return Vec::new();
                };
                if let Some(one) = closed {
                    out[one].0.end = at;
                }
                at += 1;
            }
            b if is_name(&b) => {
                let end = at + text[at..].iter().take_while(|b| is_name(b)).count();
                let word = &plain[at..end];
                let seen_through = plain[..at].trim_end().ends_with("inline");
                at = end;
                if word == "namespace" {
                    let head = text[end..]
                        .iter()
                        .position(|b| matches!(b, b'{' | b';' | b'='));
                    let head = head.map_or(end, |n| end + n);
                    if text.get(head) == Some(&b'{') {
                        let around = open.iter().rev().find_map(|one| *one);
                        let around = around.map_or(arc(""), |one| out[one].1.clone());
                        let name = plain[end..head].rsplit("]]").next().unwrap_or("");
                        let parts = name.split("::").map(str::trim);
                        let parts = parts.filter(|p| !p.is_empty() && !seen_through);
                        let space = parts.fold(around, |all, part| join(&all, part));
                        open.push(Some(out.len()));
                        out.push((head..text.len(), space));
                        at = head + 1;
                    }
                }
            }
            _ => at += 1,
        }
    }
    match open.is_empty() {
        true => out,
        false => Vec::new(),
    }
}

/// Where something is declared.
#[derive(Clone)]
struct Place {
    space: Arc<str>,
    owner: Option<u32>,
    local: bool,
    generics: Vec<Arc<str>>,
}

impl<'a> Reader<'a> {
    pub fn new(path: &str, source: &'a str) -> Self {
        Reader {
            source,
            away: host::elsewhere(path, source),
            decl: Decl::default(),
            infos: Vec::new(),
            spans: Vec::new(),
            starts: HashMap::new(),
            braced: Vec::new(),
        }
    }

    /// Takes the namespaces from the braces alone, for a file whose grammar lost its way.
    pub fn trust_braces(&mut self, plain: &str) {
        self.braced = braced(plain);
    }

    /// The namespace around a place, where the braces know more than the tree does.
    fn place_of(&self, at: usize, place: &Place) -> Option<Place> {
        let within = self.braced.iter().rev().find(|(r, _)| r.contains(&at))?;
        let deeper = place.owner.is_none() && within.1.len() > place.space.len();
        deeper.then(|| Place {
            space: within.1.clone(),
            ..place.clone()
        })
    }

    pub fn file(&mut self, root: Node) {
        let place = Place {
            space: arc(""),
            owner: None,
            local: false,
            generics: Vec::new(),
        };
        self.items(root, &place);
    }

    fn define(&mut self, name: &str, owner: Option<&str>, kind: &'static str, node: Node) -> u32 {
        self.infos.push(DefInfo {
            name: arc(name),
            owner: owner.map(arc),
            kind,
        });
        let mut whole = span(node);
        let mut above = node.parent().filter(|p| p.kind() == "template_declaration");
        while let Some(one) = above {
            whole.head = line(one);
            above = one.parent().filter(|p| p.kind() == "template_declaration");
        }
        self.spans.push(whole);
        let def = self.infos.len() as u32 - 1;
        self.starts.insert(node.start_byte(), def);
        def
    }

    fn items(&mut self, node: Node, place: &Place) {
        for one in kids(node) {
            let other = match self.braced.is_empty() {
                true => None,
                false => self.place_of(one.start_byte(), place),
            };
            self.item(one, other.as_ref().unwrap_or(place));
        }
    }

    fn item(&mut self, node: Node, place: &Place) {
        match node.kind() {
            "preproc_include" => {
                if let Some(path) = field(node, "path") {
                    let path = text(path, self.source);
                    if path.starts_with('"') {
                        self.decl.own_includes.push(arc(path.trim_matches('"')));
                    }
                    let path = path.trim_matches(|c| matches!(c, '"' | '<' | '>'));
                    self.decl.includes.push(arc(path));
                }
            }
            "preproc_function_def" => {
                if let Some(name) = field(node, "name") {
                    self.decl.macros.push(arc(text(name, self.source)));
                }
            }
            "preproc_def" => {
                if let (Some(name), Some(_)) = (field(node, "name"), field(node, "value")) {
                    self.decl.words.push(arc(text(name, self.source)));
                }
                let value = field(node, "value").map_or("", |v| text(v, self.source));
                let mut words = value.split(|c: char| !c.is_alphanumeric() && c != '_');
                while words.any(|w| w == "namespace") {
                    if let Some(name) = words.find(|w| !w.is_empty()) {
                        self.decl.hidden.push(arc(name));
                    }
                }
            }
            "namespace_definition" => self.namespace(node, place),
            "linkage_specification" => {
                if let Some(body) = field(node, "body") {
                    match body.kind() {
                        "declaration_list" => self.items(body, place),
                        _ => self.item(body, place),
                    }
                }
            }
            "namespace_alias_definition" => {
                let name = field(node, "name").map(|n| arc(text(n, self.source)));
                let to = kids(node).into_iter().last();
                if let (Some(name), Some(to)) = (name, to) {
                    let path = dotted(to, self.source).0.into_iter().map(arc).collect();
                    self.alias(name, place, Written::Path(path, Vec::new()), Way::default());
                }
            }
            "using_declaration" => {
                let Some(what) = kids(node).into_iter().last() else {
                    return;
                };
                let path: Vec<Arc<str>> =
                    dotted(what, self.source).0.into_iter().map(arc).collect();
                if has_token(node, "namespace") {
                    self.decl.opened.push((place.space.clone(), path));
                } else if let (Some(name), true) = (path.last().cloned(), path.len() > 1) {
                    self.alias(name, place, Written::Path(path, Vec::new()), Way::default());
                }
            }
            "alias_declaration" => {
                let ty = field(node, "type");
                if let Some(ty) = ty.and_then(|t| field(t, "type")) {
                    self.body_of(ty, place, None);
                }
                let to = ty.map_or(Written::Unknown, |t| written(t, self.source));
                if let Some(name) = field(node, "name") {
                    let way = ty.map(|t| way(t, field(t, "declarator"), self.source));
                    let way = way.unwrap_or_default();
                    self.alias(arc(text(name, self.source)), place, to, way);
                }
            }
            "type_definition" => self.type_definition(node, place),
            "template_declaration" => {
                let mut inner = place.clone();
                if let Some(list) = field(node, "parameters") {
                    inner.generics.extend(generics(list, self.source));
                }
                if let Some(what) = kids(node).into_iter().last() {
                    self.item(what, &inner);
                }
            }
            "friend_declaration" => {
                let mut outside = place.clone();
                outside.owner = None;
                for one in kids(node) {
                    if one.kind() == "function_definition" {
                        self.item(one, &outside);
                    }
                }
            }
            kind if TYPES.contains(&kind) => {
                self.body_of(node, place, None);
            }
            "declaration" | "field_declaration" => self.declaration(node, place),
            "function_definition" | "inline_method_definition" => self.function(node, place),
            "compound_statement" | "expression_statement" | "string_literal" => {}
            _ => self.items(node, place),
        }
    }

    fn namespace(&mut self, node: Node, place: &Place) {
        let mut inner = place.clone();
        match field(node, "name") {
            // `inline namespace v2` is seen through.
            Some(_) if has_token(node, "inline") => {}
            Some(name) => {
                for part in dotted(name, self.source).0 {
                    inner.space = join(&inner.space, part);
                    self.decl.spaces.push(inner.space.clone());
                }
            }
            None => inner.local = true,
        }
        if let Some(body) = field(node, "body") {
            self.items(body, &inner);
        }
    }

    fn alias(&mut self, name: Arc<str>, place: &Place, to: Written, way: Way) {
        self.decl.aliases.push(Alias {
            name,
            space: place.space.clone(),
            generics: place.generics.clone(),
            to,
            way,
        });
    }

    fn type_definition(&mut self, node: Node, place: &Place) {
        let Some(ty) = field(node, "type") else {
            return;
        };
        let mut cursor = node.walk();
        let names: Vec<Node> = node
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        let bare = names.iter().find(|n| n.kind() == "type_identifier");
        let bare = bare.map(|n| text(*n, self.source));
        let own = self.body_of(ty, place, bare);
        for name in names {
            let it = declared(name);
            let Some(name) = it.name.map(|n| text(n, self.source)) else {
                continue;
            };
            if own.is_some_and(|at| &*self.decl.types[at as usize].name == name) {
                continue;
            }
            let base = match own {
                Some(at) => {
                    let name = self.decl.types[at as usize].name.clone();
                    Written::Path(vec![name], Vec::new())
                }
                None => written(ty, self.source),
            };
            let to = match it.func {
                // `typedef int handler(int);`
                Some(func) => {
                    let list = field(func, "parameters").map(|p| params(p, self.source));
                    let list = list.unwrap_or_default().into_iter().map(|p| p.ty);
                    Written::Fn(list.collect(), Box::new(base))
                }
                None => shaped(base, &it, self.source),
            };
            if to != Written::Path(vec![arc(name)], Vec::new()) {
                self.alias(arc(name), place, to, Way::default());
            }
        }
    }

    /// Reads a type that is written out. `called`: the name a `typedef` gives one without its own.
    fn body_of(&mut self, node: Node, place: &Place, called: Option<&str>) -> Option<u32> {
        if !TYPES.contains(&node.kind()) {
            return None;
        }
        let body = field(node, "body")?;
        let named = field(node, "name");
        let (path, given) = named.map_or_else(Default::default, |n| dotted(n, self.source));
        let name = path.last().copied().or(called);
        if name.is_none() && place.owner.is_some() && node.kind() != "enum_specifier" {
            // `union { int a; float b; };` lends its fields to the type around.
            self.items(body, place);
            return None;
        }
        let name = name.unwrap_or("");
        let choice = node.kind() == "enum_specifier";
        let mut space = place.space.clone();
        for part in path.iter().rev().skip(1).rev() {
            space = join(&space, part);
        }
        let kind = match node.kind() {
            "class_specifier" => "class",
            "union_specifier" => "union",
            "enum_specifier" => "enum",
            _ => "struct",
        };
        let def = self.define(name, None, kind, node);
        let supers = kids(node)
            .into_iter()
            .filter(|n| n.kind() == "base_class_clause")
            .flat_map(kids)
            .filter(|n| !matches!(n.kind(), "access_specifier" | "attribute_declaration"))
            .map(|n| written(n, self.source))
            .filter(|w| *w != Written::Unknown);
        let supers = supers.collect();
        self.decl.types.push(Type {
            def,
            name: arc(name),
            space: space.clone(),
            generics: place.generics.clone(),
            special: !given.is_empty(),
            choice,
            supers,
            fields: Vec::new(),
        });
        let at = self.decl.types.len() as u32 - 1;
        if choice {
            // Its values: in a scope of their own, and beside it for a plain one.
            let own = Written::Path(vec![arc(name)], Vec::new());
            for one in kids(body) {
                if let Some(value) = field(one, "name").map(|n| arc(text(n, self.source))) {
                    let inside = (join(&space, name), value.clone(), own.clone());
                    self.decl.values.push(inside);
                    self.decl.values.push((space.clone(), value, own.clone()));
                }
            }
            return Some(at);
        }
        let inner = Place {
            space: join(&space, name),
            owner: Some(at),
            local: place.local,
            generics: Vec::new(),
        };
        self.items(body, &inner);
        Some(at)
    }

    fn declaration(&mut self, node: Node, place: &Place) {
        let ty = field(node, "type");
        let mut own = None;
        if let Some(ty) = ty {
            own = self.body_of(ty, place, None);
        }
        let base = match own {
            Some(at) => {
                let name = self.decl.types[at as usize].name.clone();
                Written::Path(vec![name], Vec::new())
            }
            None => ty.map_or(Written::Unknown, |t| written(t, self.source)),
        };
        let mut cursor = node.walk();
        let all: Vec<Node> = node
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        for one in all {
            let it = declared(one);
            let Some(name) = it.name else { continue };
            if it.func.is_some() {
                self.func(node, &it, base.clone(), place, false);
                continue;
            }
            let ty = shaped(base.clone(), &it, self.source);
            let word = arc(text(name, self.source));
            match place.owner {
                Some(owner) => self.decl.types[owner as usize].fields.push((
                    word,
                    ty,
                    way(node, Some(one), self.source),
                )),
                None => self.decl.values.push((place.space.clone(), word, ty)),
            }
        }
    }

    fn function(&mut self, node: Node, place: &Place) {
        let Some(declarator) = field(node, "declarator") else {
            return;
        };
        let it = declared(declarator);
        let ty = field(node, "type");
        if let Some(ty) = ty {
            self.body_of(ty, place, None);
        }
        let ty = ty.map_or(Written::Unknown, |t| written(t, self.source));
        if let Some(made) = made_by_macro(node, self.source).filter(|_| place.owner.is_none()) {
            self.define(text(made.name, self.source), None, "function", node);
        } else if it.func.is_some() {
            self.func(node, &it, ty, place, true);
        }
        if let Some(body) = field(node, "body") {
            self.inside(body, &place.space);
        }
    }

    /// Types written in a function: only the function knows them.
    fn inside(&mut self, body: Node, space: &str) {
        let mut stack = vec![body];
        while let Some(node) = stack.pop() {
            if TYPES.contains(&node.kind()) && field(node, "body").is_some() {
                let place = Place {
                    space: join(space, &format!("{}()", node.start_byte())),
                    owner: None,
                    local: true,
                    generics: Vec::new(),
                };
                self.body_of(node, &place, None);
            } else {
                stack.extend(kids(node).into_iter().rev());
            }
        }
    }

    fn func(&mut self, node: Node, it: &Declared, ty: Written, place: &Place, body: bool) {
        let (Some(name), Some(func)) = (it.name, it.func) else {
            return;
        };
        let (mut path, _) = match name.kind() {
            "destructor_name" | "operator_name" | "operator_cast" => {
                (vec![text(name, self.source)], Vec::new())
            }
            _ => dotted(name, self.source),
        };
        let Some(word) = path.pop() else { return };
        let holder = match place.owner {
            Some(owner) => Some(self.decl.types[owner as usize].name.to_string()),
            None => path.last().map(|p| (*p).to_owned()),
        };
        let makes = holder.as_deref() == Some(word);
        let list = field(func, "parameters").map(|p| params(p, self.source));
        let list = list.unwrap_or_default();
        // `Widget w(size);` reads like a declaration; a parameter without a type is an argument.
        let kind = match holder {
            Some(_) => "method",
            None => "function",
        };
        let gone = kids(node)
            .iter()
            .any(|n| n.kind() == "delete_method_clause");
        let def = (body || place.owner.is_some())
            .then(|| self.define(word, holder.as_deref(), kind, node));
        let late = kids(func)
            .into_iter()
            .find(|n| n.kind() == "trailing_return_type")
            .and_then(|n| kids(n).into_iter().last());
        let result = late.map_or_else(
            || shaped(ty.clone(), it, self.source),
            |t| written(t, self.source),
        );
        let back = match late {
            Some(late) => way(late, field(late, "declarator"), self.source),
            None => way(node, field(node, "declarator"), self.source),
        };
        let on = kids(func)
            .into_iter()
            .find(|n| n.kind() == "ref_qualifier")
            .map_or(By::Value, |n| match text(n, self.source) {
                "&&" => By::Right,
                _ => By::Left,
            });
        let scope = field(name, "scope").filter(|s| s.kind() == "template_type");
        let special = scope.is_some() && place.generics.is_empty();
        let steady = kids(func)
            .into_iter()
            .any(|n| n.kind() == "type_qualifier" && text(n, self.source) == "const");
        let fixed = has_word(node, self.source, "static");
        let open = has_word(node, self.source, "virtual")
            || kids(func).iter().any(|n| n.kind() == "virtual_specifier");
        self.decl.funcs.push(Func {
            def,
            name: operator(word),
            space: place.space.clone(),
            through: path.into_iter().map(arc).collect(),
            owner: place.owner,
            generics: place.generics.clone(),
            least: list.iter().filter(|p| !p.optional).count(),
            any: list.last().is_some_and(|p| p.any),
            ways: list.iter().map(|p| p.way).collect(),
            back,
            params: list.into_iter().map(|p| p.ty).collect(),
            result,
            marks: Marks {
                local: place.owner.is_none() && (place.local || fixed),
                fixed: place.owner.is_some() && fixed,
                open,
                makes,
                body: body && !gone,
                steady,
                on,
                gone,
                explicit: has_word(node, self.source, "explicit"),
                special,
                away: self
                    .away
                    .iter()
                    .any(|(a, b)| (*a..=*b).contains(&line(node))),
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::braced;

    #[test]
    fn braces_tell_where_a_namespace_ends() {
        let source = "namespace app { // }
#define OPEN namespace lost {
namespace { const char *a = \"}\"; char b = '{'; }
namespace v1::in { struct A {}; }
}
using namespace std;
";
        let found = braced(source);
        let names: Vec<_> = found.iter().map(|(_, name)| &**name).collect();
        assert!(
            names.contains(&"app") && names.contains(&"app::v1::in"),
            "{names:?}"
        );
        assert!(!names
            .iter()
            .any(|n| n.contains("lost") || n.contains("std")));
        assert_eq!(Some(found[0].0.end), source.find("}\nusing"));
        assert!(braced("namespace app { } }").is_empty());
    }
}
