//! Rust: the module tree, `use`, impls and traits, and types of locals, fields, results and closures.

mod expand;
mod library;
mod macros;
mod names;
mod walk;

use super::{arc, field, kids, parse, span, text, DefInfo, Span, Written, MAX_DEPTH};
pub(super) use names::Rust;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use tree_sitter::Node;

thread_local! {
    static PARSER: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
}

fn tree(source: &str) -> Option<tree_sitter::Tree> {
    parse(&PARSER, tree_sitter_rust::LANGUAGE.into(), source)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Home {
    Module,
    Impl(u32),
    Trait(u32),
}

type Generics = Vec<(Arc<str>, Vec<Written>)>;

#[derive(Clone, Debug, PartialEq)]
struct Func {
    def: u32,
    name: Arc<str>,
    module: u32,
    home: Home,
    /// Written inside another function: known only there.
    inner: bool,
    generics: Generics,
    /// Without `self`.
    params: Vec<Written>,
    /// Takes a reference to a reference: `&&'static str`.
    twice: bool,
    /// What the type of the first parameter is written as.
    first: Form,
    has_self: bool,
    result: Written,
}

type Fields = Vec<(Arc<str>, Written)>;

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Struct(Fields),
    Enum(Vec<(Arc<str>, Fields)>),
    /// Traits it builds on.
    Trait(Vec<Written>),
    Alias(Written),
}

#[derive(Clone, Debug, PartialEq)]
struct Type {
    def: u32,
    name: Arc<str>,
    module: u32,
    generics: Generics,
    /// What stands for type parameters that are left out.
    defaults: Vec<Written>,
    shape: Shape,
}

/// What a type is written as beside its name, which is all that sets `impl Read for Tape` and `impl Read for &Tape` apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Form {
    held: By,
    list: List,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum By {
    #[default]
    Value,
    Shared,
    Mut,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum List {
    #[default]
    Named,
    Array,
    Slice,
}

impl Form {
    fn of(node: Option<Node>) -> Self {
        let mut held = By::Value;
        let mut node = node;
        if let Some(one) = node.filter(|n| n.kind() == "reference_type") {
            let changes = kids(one).iter().any(|n| n.kind() == "mutable_specifier");
            held = if changes { By::Mut } else { By::Shared };
            node = field(one, "type");
        }
        let list = match node.filter(|n| n.kind() == "array_type") {
            Some(one) if field(one, "length").is_some() => List::Array,
            Some(_) => List::Slice,
            None => List::Named,
        };
        Form { held, list }
    }

    /// How far a method written for `self` is from a value of this form: first the type itself, then a reference to it,
    /// then what it leads to.
    fn steps_from(self, value: Form) -> u8 {
        let same = self.list == value.list;
        match (self.held == value.held, same) {
            (true, true) => 0,
            (_, true) if value.held == By::Value => self.held as u8,
            (_, true) => 3 + self.held as u8,
            // `[T; 3]` and `Vec<T>` lead to `[T]`.
            _ if self.list == List::Slice => 6 + self.held as u8,
            _ => 9,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Impl {
    module: u32,
    generics: Generics,
    this: Written,
    form: Form,
    of: Option<Written>,
    /// Associated types, and constants with a colon after their name.
    assoc: Fields,
}

#[derive(Clone, Debug, PartialEq)]
struct Import {
    path: Vec<Arc<str>>,
    /// `None`: everything in there.
    name: Option<Arc<str>>,
}

/// The name of a module that is a block with types of its own. No path can say it.
const BLOCK: &str = "{}";

const TYPE_ITEMS: &[&str] = &[
    "struct_item",
    "union_item",
    "enum_item",
    "trait_item",
    "type_item",
];

#[derive(Clone, Debug, PartialEq)]
struct Module {
    parent: Option<u32>,
    name: Arc<str>,
    imports: Vec<Import>,
    /// `mod name;` with the path of a `#[path]` attribute.
    files: Vec<(Arc<str>, Option<Arc<str>>)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Decl {
    modules: Vec<Module>,
    funcs: Vec<Func>,
    types: Vec<Type>,
    impls: Vec<Impl>,
    consts: Vec<(u32, Arc<str>, Written)>,
    /// `macro_rules!` by name, as they are written.
    macros: Vec<(Arc<str>, Arc<str>)>,
    /// `include!("path")` between items: the module, and the path from this file.
    includes: Vec<(u32, Arc<str>)>,
}

struct Reader<'a> {
    source: &'a str,
    decl: Decl,
    infos: Vec<DefInfo>,
    spans: Vec<Span>,
    /// Where functions, modules, impls and traits start, to find them again.
    funcs: HashMap<usize, u32>,
    modules: HashMap<usize, u32>,
    impls: HashMap<usize, u32>,
    module: u32,
    depth: u32,
}

fn written(node: Node, source: &str) -> Written {
    let of = |name: &str| field(node, name).map_or(Written::Unknown, |n| written(n, source));
    match node.kind() {
        "type_identifier" | "primitive_type" | "identifier" | "crate" | "self" | "super"
        | "field_identifier" => Written::Path(vec![arc(text(node, source))], Vec::new()),
        "scoped_type_identifier" | "scoped_identifier" => {
            let Some(name) = field(node, "name").map(|n| arc(text(n, source))) else {
                return Written::Unknown;
            };
            let Some(path) = field(node, "path") else {
                return Written::Path(vec![arc(""), name], Vec::new());
            };
            match written(path, source) {
                Written::Path(mut path, args) if args.is_empty() => {
                    path.push(name);
                    Written::Path(path, Vec::new())
                }
                Written::Unknown => Written::Unknown,
                // `<T as Trait>::name`
                Written::Assoc(this, of, item) if of.is_some() && item.is_empty() => {
                    Written::Assoc(this, of, name)
                }
                other => Written::Assoc(Box::new(other), None, name),
            }
        }
        "generic_type" | "generic_type_with_turbofish" | "generic_function" | "generic_pattern" => {
            let mut args = Vec::new();
            for one in field(node, "type_arguments").map(kids).unwrap_or_default() {
                if one.kind() == "type_binding" {
                    let name = field(one, "name").map(|n| arc(text(n, source)));
                    let ty = field(one, "type").map(|t| written(t, source));
                    if let Some((name, ty)) = name.zip(ty) {
                        args.push(Written::Binding(name, Box::new(ty)));
                    }
                } else if one.kind() != "lifetime" {
                    args.push(written(one, source));
                }
            }
            let name = field(node, "type").or_else(|| field(node, "function"));
            match name
                .or_else(|| node.named_child(0))
                .map(|n| written(n, source))
            {
                Some(Written::Path(path, _)) => Written::Path(path, args),
                Some(other) => other,
                None => Written::Unknown,
            }
        }
        "reference_type" | "pointer_type" | "higher_ranked_trait_bound" => of("type"),
        "array_type" => Written::Path(vec![arc("Vec")], vec![of("element")]),
        "tuple_type" => {
            let all = kids(node).into_iter();
            Written::Tuple(all.map(|n| written(n, source)).collect())
        }
        "unit_type" => Written::Tuple(Vec::new()),
        "dynamic_type" | "abstract_type" => match of("trait") {
            all @ Written::Traits(_) => all,
            one => Written::Traits(vec![one]),
        },
        "bounded_type" => {
            let mut all = Vec::new();
            for one in kids(node).into_iter().filter(|n| n.kind() != "lifetime") {
                match written(one, source) {
                    Written::Traits(more) => all.extend(more),
                    Written::Unknown => {}
                    one => all.push(one),
                }
            }
            Written::Traits(all)
        }
        "function_type" => {
            let list = field(node, "parameters").map(kids).unwrap_or_default();
            let list = list.into_iter().map(|p| {
                let ty = if p.kind() == "parameter" {
                    field(p, "type")
                } else {
                    Some(p)
                };
                ty.map_or(Written::Unknown, |t| written(t, source))
            });
            let result = field(node, "return_type");
            let result = result.map_or(Written::Tuple(Vec::new()), |r| written(r, source));
            Written::Fn(list.collect(), Box::new(result))
        }
        "bracketed_type" => node
            .named_child(0)
            .map_or(Written::Unknown, |n| written(n, source)),
        // The name that follows is filled in by the path around it.
        "qualified_type" => {
            Written::Assoc(Box::new(of("type")), Some(Box::new(of("alias"))), arc(""))
        }
        _ => Written::Unknown,
    }
}

fn bounds(node: Option<Node>, source: &str) -> Vec<Written> {
    let all = node.map(kids).unwrap_or_default().into_iter();
    all.filter(|n| !matches!(n.kind(), "lifetime" | "removed_trait_bound"))
        .map(|n| written(n, source))
        .collect()
}

fn generics(node: Node, source: &str) -> Generics {
    let mut out: Generics = Vec::new();
    for one in field(node, "type_parameters").map(kids).unwrap_or_default() {
        if one.kind() == "type_parameter" {
            if let Some(name) = field(one, "name") {
                let own = bounds(field(one, "bounds"), source);
                out.push((arc(text(name, source)), own));
            }
        }
    }
    for clause in kids(node) {
        if clause.kind() != "where_clause" {
            continue;
        }
        for one in kids(clause) {
            let left = field(one, "left").map(|l| text(l, source));
            if let Some(known) = out.iter_mut().find(|g| Some(&*g.0) == left) {
                known.1.extend(bounds(field(one, "bounds"), source));
            }
        }
    }
    out
}

/// `type Result<T, E = Error>`: what stands for a type parameter that nobody gives.
fn defaults(node: Node, source: &str) -> Vec<Written> {
    let all = field(node, "type_parameters").map(kids).unwrap_or_default();
    let all = all.into_iter().filter(|n| n.kind() == "type_parameter");
    all.map(|n| field(n, "default_type").map_or(Written::Unknown, |t| written(t, source)))
        .collect()
}

fn fields(body: Option<Node>, source: &str) -> Fields {
    let Some(body) = body else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if body.kind() == "ordered_field_declaration_list" {
        let mut cursor = body.walk();
        for one in body.children_by_field_name("type", &mut cursor) {
            out.push((arc(&out.len().to_string()), written(one, source)));
        }
    } else {
        for one in kids(body) {
            if let (Some(name), Some(ty)) = (field(one, "name"), field(one, "type")) {
                out.push((arc(text(name, source)), written(ty, source)));
            }
        }
    }
    out
}

/// The name a type is known by: `Foo` of `a::Foo<T>`.
fn last_name(ty: &Written) -> Option<Arc<str>> {
    match ty {
        Written::Path(path, _) => path.last().cloned(),
        Written::Traits(all) => all.first().and_then(last_name),
        _ => None,
    }
}

impl<'a> Reader<'a> {
    fn new(source: &'a str) -> Self {
        let root = Module {
            parent: None,
            name: arc(""),
            imports: Vec::new(),
            files: Vec::new(),
        };
        Reader {
            source,
            decl: Decl {
                modules: vec![root],
                ..Decl::default()
            },
            infos: Vec::new(),
            spans: Vec::new(),
            funcs: HashMap::new(),
            modules: HashMap::new(),
            impls: HashMap::new(),
            module: 0,
            depth: 0,
        }
    }

    fn text(&self, node: Node) -> &'a str {
        text(node, self.source)
    }

    fn written(&self, node: Option<Node>) -> Written {
        node.map_or(Written::Unknown, |n| written(n, self.source))
    }

    fn define(
        &mut self,
        name: &str,
        owner: Option<Arc<str>>,
        kind: &'static str,
        node: Node,
    ) -> u32 {
        self.infos.push(DefInfo {
            name: arc(name),
            owner,
            kind,
        });
        self.spans.push(span(node));
        self.infos.len() as u32 - 1
    }

    /// `#[cfg(loom)]`: a switch that somebody has to set by hand.
    fn is_off(&self, node: Node) -> bool {
        let mut before = node.prev_named_sibling();
        while let Some(one) = before.filter(|n| n.kind() == "attribute_item") {
            let name = self.text(one).strip_prefix("#[cfg(");
            let name = name.and_then(|n| n.strip_suffix(")]")).map(str::trim);
            let usual = ["test", "unix", "windows", "debug_assertions"];
            let word = |n: &&str| n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if name.filter(word).is_some_and(|n| !usual.contains(&n)) {
                return true;
            }
            before = one.prev_named_sibling();
        }
        false
    }

    fn uses(&mut self, node: Node, before: &[Arc<str>]) {
        let path = |node: Node| -> Vec<Arc<str>> {
            let mut all = before.to_vec();
            if let Written::Path(more, _) = written(node, self.source) {
                all.extend(more);
            }
            // `a::{self}` is `a`.
            if all.len() > 1 && all.last().is_some_and(|l| &**l == "self") {
                all.pop();
            }
            all
        };
        let found = match node.kind() {
            "use_list" => {
                for one in kids(node) {
                    self.uses(one, before);
                }
                return;
            }
            "scoped_use_list" => {
                let before = field(node, "path").map_or_else(|| before.to_vec(), path);
                if let Some(list) = field(node, "list") {
                    self.uses(list, &before);
                }
                return;
            }
            "use_wildcard" => Import {
                path: node.named_child(0).map_or_else(|| before.to_vec(), path),
                name: None,
            },
            "use_as_clause" => {
                let (Some(from), Some(name)) = (field(node, "path"), field(node, "alias")) else {
                    return;
                };
                Import {
                    path: path(from),
                    name: Some(arc(self.text(name))),
                }
            }
            _ => {
                let path = path(node);
                let Some(name) = path.last().cloned() else {
                    return;
                };
                Import {
                    path,
                    name: Some(name),
                }
            }
        };
        self.decl.modules[self.module as usize].imports.push(found);
    }

    fn func(&mut self, node: Node, home: Home, owner: Option<Arc<str>>, inner: bool) {
        let Some(name) = field(node, "name") else {
            return;
        };
        let name = self.text(name);
        let kind = if home == Home::Module {
            "function"
        } else {
            "method"
        };
        let def = self.define(name, owner, kind, node);
        self.funcs.insert(node.start_byte(), def);
        let (mut params, mut has_self, mut twice) = (Vec::new(), false, false);
        let mut first = Form::default();
        for one in field(node, "parameters").map(kids).unwrap_or_default() {
            let itself = one.kind() == "self_parameter"
                || field(one, "pattern").is_some_and(|p| p.kind() == "self");
            if itself {
                has_self = true;
            } else if one.kind() == "parameter" {
                let ty = field(one, "type");
                let inner = ty.and_then(|t| field(t, "type"));
                if params.is_empty() {
                    first = Form::of(ty);
                }
                let refers = |n: Option<Node>| n.is_some_and(|n| n.kind() == "reference_type");
                twice |= refers(ty) && refers(inner);
                params.push(self.written(ty));
            }
        }
        let result = field(node, "return_type");
        self.decl.funcs.push(Func {
            def,
            name: arc(name),
            module: self.module,
            home,
            inner,
            generics: generics(node, self.source),
            params,
            twice,
            first,
            has_self,
            result: result.map_or(Written::Tuple(Vec::new()), |r| written(r, self.source)),
        });
        if let Some(body) = field(node, "body") {
            self.inner_items(body);
        }
    }

    fn members(&mut self, body: Option<Node>, home: Home, owner: Option<Arc<str>>) -> Fields {
        let mut assoc = Vec::new();
        for one in body.map(kids).unwrap_or_default() {
            let named = field(one, "name").zip(field(one, "type"));
            match one.kind() {
                "function_item" | "function_signature_item" => {
                    self.func(one, home, owner.clone(), false);
                }
                "type_item" | "const_item" => {
                    if let Some((name, ty)) = named {
                        let mut name = self.text(name).to_owned();
                        if one.kind() == "const_item" {
                            name.push(':');
                        }
                        assoc.push((arc(&name), written(ty, self.source)));
                    }
                }
                _ => {}
            }
        }
        assoc
    }

    fn items(&mut self, node: Node, inner: bool) {
        if self.depth > MAX_DEPTH {
            return;
        }
        self.depth += 1;
        let mut path = None;
        for one in kids(node) {
            if one.kind() == "attribute_item" {
                let rest = self.text(one).trim_start_matches(['#', '[', ' ']);
                if let Some(rest) = rest.strip_prefix("path") {
                    path = rest
                        .trim_start()
                        .strip_prefix('=')
                        .and_then(|r| r.split('"').nth(1))
                        .map(arc);
                }
                continue;
            }
            self.item(one, inner, path.take());
        }
        self.depth -= 1;
    }

    /// Items inside a function. `Foo` of one test function is not the `Foo` of the next, so a block with types is a module of its own.
    fn inner_items(&mut self, node: Node) {
        let own =
            node.kind() == "block" && kids(node).iter().any(|n| TYPE_ITEMS.contains(&n.kind()));
        if !own {
            return self.items(node, true);
        }
        let outer = self.module;
        self.decl.modules.push(Module {
            parent: Some(outer),
            name: arc(BLOCK),
            imports: Vec::new(),
            files: Vec::new(),
        });
        self.module = self.decl.modules.len() as u32 - 1;
        self.modules.insert(node.start_byte(), self.module);
        self.items(node, true);
        self.module = outer;
    }

    fn item(&mut self, node: Node, inner: bool, path: Option<Arc<str>>) {
        let name = field(node, "name").map(|n| self.text(n));
        match node.kind() {
            "function_item" => self.func(node, Home::Module, None, inner),
            "use_declaration" => {
                if let Some(argument) = field(node, "argument").filter(|_| !self.is_off(node)) {
                    self.uses(argument, &[]);
                }
            }
            "extern_crate_declaration" => {
                if let Some((name, alias)) = name.zip(field(node, "alias")) {
                    let alias = arc(self.text(alias));
                    self.decl.modules[self.module as usize]
                        .imports
                        .push(Import {
                            path: vec![arc(name)],
                            name: Some(alias),
                        });
                }
            }
            "mod_item" => {
                let Some(name) = name else { return };
                let Some(body) = field(node, "body") else {
                    self.decl.modules[self.module as usize]
                        .files
                        .push((arc(name), path));
                    return;
                };
                let outer = self.module;
                self.decl.modules.push(Module {
                    parent: Some(outer),
                    name: arc(name),
                    imports: Vec::new(),
                    files: Vec::new(),
                });
                self.module = self.decl.modules.len() as u32 - 1;
                self.modules.insert(node.start_byte(), self.module);
                self.items(body, false);
                self.module = outer;
            }
            kind if TYPE_ITEMS.contains(&kind) => {
                if let Some(name) = name {
                    self.type_item(node, name);
                }
            }
            "impl_item" => {
                let this = self.written(field(node, "type"));
                let owner = last_name(&this);
                let at = self.decl.impls.len();
                self.decl.impls.push(Impl {
                    module: self.module,
                    generics: generics(node, self.source),
                    this,
                    form: Form::of(field(node, "type")),
                    of: field(node, "trait").map(|t| written(t, self.source)),
                    assoc: Vec::new(),
                });
                self.impls.insert(node.start_byte(), at as u32);
                let assoc = self.members(field(node, "body"), Home::Impl(at as u32), owner);
                self.decl.impls[at].assoc = assoc;
            }
            "const_item" | "static_item" => {
                // One inside a function is known only there.
                if let Some((name, ty)) = name.zip(field(node, "type")).filter(|_| !inner) {
                    let ty = written(ty, self.source);
                    self.decl.consts.push((self.module, arc(name), ty));
                }
                if let Some(value) = field(node, "value") {
                    self.inner_items(value);
                }
            }
            "macro_definition" => {
                // One that only says which feature it needs is the other side of a `#[cfg]`.
                let whole = self.text(node);
                let refuses = |rule: Node| {
                    let body = field(rule, "right").map_or("", |b| self.text(b));
                    let body = body.trim_matches(|c: char| "{}() \n\t".contains(c));
                    body.starts_with("compile_error!") && body.matches(';').count() <= 1
                };
                let rules = kids(node).into_iter().filter(|n| n.kind() == "macro_rule");
                let mut rules = rules.peekable();
                if let Some(name) = name.filter(|_| rules.peek().is_none() || !rules.all(refuses)) {
                    self.decl.macros.push((arc(name), arc(whole)));
                }
            }
            "macro_invocation" | "expression_statement" if !inner => {
                let text = self.text(node);
                if let Some(rest) = text.strip_prefix("include!") {
                    if let Some(path) = rest.split('"').nth(1).filter(|p| p.ends_with(".rs")) {
                        self.decl.includes.push((self.module, arc(path)));
                    }
                }
            }
            "macro_invocation" | "line_comment" | "block_comment" => {}
            // Items can stand in any block of a function.
            _ if inner && node.named_child_count() > 0 => self.inner_items(node),
            _ => {}
        }
    }

    fn type_item(&mut self, node: Node, name: &str) {
        let kind = match node.kind() {
            "enum_item" => "enum",
            "trait_item" => "trait",
            "type_item" => "type",
            _ => "struct",
        };
        let def = self.define(name, None, kind, node);
        let body = field(node, "body");
        let shape = match kind {
            "enum" => {
                let mut all = Vec::new();
                for one in body.map(kids).unwrap_or_default() {
                    if let Some(name) = field(one, "name") {
                        let own = fields(field(one, "body"), self.source);
                        all.push((arc(self.text(name)), own));
                    }
                }
                Shape::Enum(all)
            }
            "trait" => Shape::Trait(bounds(field(node, "bounds"), self.source)),
            "type" => Shape::Alias(self.written(field(node, "type"))),
            _ => Shape::Struct(fields(body, self.source)),
        };
        let at = self.decl.types.len() as u32;
        self.decl.types.push(Type {
            def,
            name: arc(name),
            module: self.module,
            generics: generics(node, self.source),
            defaults: defaults(node, self.source),
            shape,
        });
        if kind == "trait" {
            self.impls.insert(node.start_byte(), at);
            self.members(body, Home::Trait(at), Some(arc(name)));
        }
    }
}
