//! Go: packages from folders and `go.mod`, types of locals, fields, results and embedded types.

use super::{
    arc, field, kids, line, parse, span, text, unify, Bound, DefInfo, Id, Index, Names, Site, Span,
    Ty, Use, Written, MAX_DEPTH,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tree_sitter::Node;

thread_local! {
    static PARSER: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
}

/// Embedded types followed for one name.
const MAX_EMBEDDED: usize = 64;

#[derive(Clone, Debug, PartialEq)]
struct Func {
    def: u32,
    name: Arc<str>,
    /// Receiver type and the names of its type parameters.
    receiver: Option<(Arc<str>, Vec<Arc<str>>)>,
    generics: Vec<(Arc<str>, Written)>,
    params: Vec<Written>,
    result: Written,
}

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Struct {
        fields: Vec<(Arc<str>, Written)>,
        embeds: Vec<Written>,
    },
    Interface {
        /// Positions among the functions of the file.
        methods: Vec<u32>,
        embeds: Vec<Written>,
    },
    Named(Written),
    Alias(Written),
}

#[derive(Clone, Debug, PartialEq)]
struct Type {
    def: u32,
    name: Arc<str>,
    generics: Vec<(Arc<str>, Written)>,
    shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
struct Var {
    name: Arc<str>,
    ty: Written,
    /// Which of several results it takes.
    part: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Decl {
    package: Option<Arc<str>>,
    imports: Vec<(Option<Arc<str>>, Arc<str>)>,
    funcs: Vec<Func>,
    types: Vec<Type>,
    vars: Vec<Var>,
}

#[derive(Default)]
struct Reader<'a> {
    source: &'a str,
    decl: Decl,
    infos: Vec<DefInfo>,
    spans: Vec<Span>,
    /// Where each function with a body starts, to find it again.
    starts: HashMap<usize, u32>,
}

fn results(node: Option<Node>, source: &str) -> Written {
    let Some(node) = node else {
        return Written::Tuple(Vec::new());
    };
    if node.kind() != "parameter_list" {
        return written(node, source);
    }
    let mut all: Vec<Written> = params(node, source).into_iter().map(|(_, t)| t).collect();
    match all.len() {
        1 => all.remove(0),
        _ => Written::Tuple(all),
    }
}

/// Names and types; one entry per name, or one without a name.
fn params<'a>(list: Node, source: &'a str) -> Vec<(Option<&'a str>, Written)> {
    let mut out = Vec::new();
    for one in kids(list) {
        let Some(ty) = field(one, "type") else {
            continue;
        };
        let mut ty = written(ty, source);
        if one.kind() == "variadic_parameter_declaration" {
            ty = Written::Path(vec![arc("[]")], vec![ty]);
        }
        let mut cursor = one.walk();
        let names: Vec<Node> = one
            .children_by_field_name("name", &mut cursor)
            .filter(|n| n.kind() == "identifier")
            .collect();
        if names.is_empty() {
            out.push((None, ty));
        } else {
            for name in names {
                out.push((Some(text(name, source)), ty.clone()));
            }
        }
    }
    out
}

fn written(node: Node, source: &str) -> Written {
    let path = |name: &str, args| Written::Path(vec![arc(name)], args);
    let of = |name: &str| field(node, name).map_or(Written::Unknown, |n| written(n, source));
    match node.kind() {
        "type_identifier" | "identifier" => path(text(node, source), Vec::new()),
        "qualified_type" => {
            let part = |f| field(node, f).map(|n| arc(text(n, source)));
            match (part("package"), part("name")) {
                (Some(package), Some(name)) => Written::Path(vec![package, name], Vec::new()),
                _ => Written::Unknown,
            }
        }
        "generic_type" => {
            let args = field(node, "type_arguments").map(kids).unwrap_or_default();
            let args = args.into_iter().map(|a| written(a, source)).collect();
            match of("type") {
                Written::Path(name, _) => Written::Path(name, args),
                other => other,
            }
        }
        "pointer_type" | "parenthesized_type" | "negated_type" => node
            .named_child(0)
            .map_or(Written::Unknown, |n| written(n, source)),
        "type_elem" | "type_constraint" => match kids(node)[..] {
            [one] => written(one, source),
            _ => Written::Unknown,
        },
        "slice_type" | "array_type" | "implicit_length_array_type" => {
            path("[]", vec![of("element")])
        }
        "map_type" => path("map", vec![of("key"), of("value")]),
        "channel_type" => path("chan", vec![of("value")]),
        "function_type" => {
            let list = field(node, "parameters").map(|p| params(p, source));
            let list = list.unwrap_or_default().into_iter().map(|(_, t)| t);
            Written::Fn(
                list.collect(),
                Box::new(results(field(node, "result"), source)),
            )
        }
        "struct_type" => {
            let (fields, embeds) = members(node, source);
            Written::Record(fields, embeds)
        }
        _ => Written::Unknown,
    }
}

/// Fields of a struct, embedded types under their names among them, and the embedded types.
fn members(body: Node, source: &str) -> (Vec<(Arc<str>, Written)>, Vec<Written>) {
    let (mut fields, mut embeds) = (Vec::new(), Vec::new());
    let list = body.named_child(0).map(kids).unwrap_or_default();
    for one in list.iter().filter(|c| c.kind() == "field_declaration") {
        let ty = field(*one, "type").map_or(Written::Unknown, |t| written(t, source));
        let mut cursor = one.walk();
        let names: Vec<Node> = one
            .children_by_field_name("name", &mut cursor)
            .filter(|n| n.kind() == "field_identifier")
            .collect();
        if names.is_empty() {
            if let Written::Path(path, _) = &ty {
                if let Some(last) = path.last() {
                    fields.push((last.clone(), ty.clone()));
                }
            }
            embeds.push(ty);
        } else {
            for name in names {
                fields.push((arc(text(name, source)), ty.clone()));
            }
        }
    }
    (fields, embeds)
}

/// The type of an initial value, where its form alone names one.
/// Below `Start Event = iota` a name alone has the type and the value of the line before it.
fn spelled(node: Node) -> Node {
    let mut at = node;
    loop {
        let own = field(at, "type").or_else(|| field(at, "value"));
        if own.is_some() || node.kind() != "const_spec" {
            return at;
        }
        match at.prev_named_sibling() {
            Some(before) if matches!(before.kind(), "const_spec" | "comment") => at = before,
            _ => return node,
        }
    }
}

fn initial(node: Node, source: &str) -> Written {
    match node.kind() {
        "composite_literal" | "type_conversion_expression" => {
            field(node, "type").map_or(Written::Unknown, |t| written(t, source))
        }
        "unary_expression" | "parenthesized_expression" => {
            let inner = field(node, "operand").or_else(|| node.named_child(0));
            inner.map_or(Written::Unknown, |n| initial(n, source))
        }
        "func_literal" => {
            let list = field(node, "parameters").map(|p| params(p, source));
            let list = list.unwrap_or_default().into_iter().map(|(_, t)| t);
            let result = results(field(node, "result"), source);
            Written::Fn(list.collect(), Box::new(result))
        }
        "call_expression" => {
            let Some(callee) = field(node, "function") else {
                return Written::Unknown;
            };
            let parts: Vec<Arc<str>> = match callee.kind() {
                "identifier" => vec![arc(text(callee, source))],
                "selector_expression" => {
                    let operand = field(callee, "operand");
                    let operand = operand.filter(|o| o.kind() == "identifier");
                    match (operand, field(callee, "field")) {
                        (Some(o), Some(f)) => vec![arc(text(o, source)), arc(text(f, source))],
                        _ => return Written::Unknown,
                    }
                }
                _ => return Written::Unknown,
            };
            if parts.len() == 1 && matches!(&*parts[0], "new" | "make") {
                let first = field(node, "arguments").and_then(|a| a.named_child(0));
                return first.map_or(Written::Unknown, |t| written(t, source));
            }
            // `sync.OnceValue(func() *Engine { … })` is called like what it was given.
            if matches!(&parts[..], [of, name] if &**of == "sync" && &**name == "OnceValue") {
                let first = field(node, "arguments").and_then(|a| a.named_child(0));
                return first.map_or(Written::Unknown, |f| initial(f, source));
            }
            Written::Assoc(Box::new(Written::Path(parts, Vec::new())), None, arc("()"))
        }
        // `var Make = make[int]`: the function itself, held under another name.
        "identifier"
        | "selector_expression"
        | "index_expression"
        | "type_instantiation_expression" => {
            let all = kids(node);
            let (callee, args) = match (node.kind(), all.split_first()) {
                ("index_expression" | "type_instantiation_expression", Some((first, rest))) => {
                    (*first, rest.iter().map(|a| written(*a, source)).collect())
                }
                _ => (node, Vec::new()),
            };
            let parts: Vec<Arc<str>> = match (callee.kind(), &kids(callee)[..]) {
                ("identifier" | "type_identifier", _) => vec![arc(text(callee, source))],
                ("selector_expression" | "qualified_type", [package, name]) => {
                    vec![arc(text(*package, source)), arc(text(*name, source))]
                }
                _ => return Written::Unknown,
            };
            Written::Assoc(Box::new(Written::Path(parts, args)), None, arc("fn"))
        }
        _ => Written::Unknown,
    }
}

impl<'a> Reader<'a> {
    fn define(&mut self, name: &str, owner: Option<&str>, kind: &'static str, node: Node) -> u32 {
        self.infos.push(DefInfo {
            name: arc(name),
            owner: owner.map(arc),
            kind,
        });
        self.spans.push(span(node));
        self.infos.len() as u32 - 1
    }

    fn generics(&self, node: Node) -> Vec<(Arc<str>, Written)> {
        let mut out = Vec::new();
        for one in field(node, "type_parameters").map(kids).unwrap_or_default() {
            let bound = field(one, "type").map_or(Written::Unknown, |t| written(t, self.source));
            let mut cursor = one.walk();
            for name in one.children_by_field_name("name", &mut cursor) {
                if name.kind() == "identifier" {
                    out.push((arc(text(name, self.source)), bound.clone()));
                }
            }
        }
        out
    }

    fn func(
        &mut self,
        node: Node,
        name: &str,
        receiver: Option<(Arc<str>, Vec<Arc<str>>)>,
    ) -> Func {
        let owner = receiver.as_ref().map(|r| r.0.clone());
        let kind = if owner.is_some() {
            "method"
        } else {
            "function"
        };
        let def = self.define(name, owner.as_deref(), kind, node);
        let list = field(node, "parameters").map(|p| params(p, self.source));
        Func {
            def,
            name: arc(name),
            receiver,
            generics: self.generics(node),
            params: list.unwrap_or_default().into_iter().map(|p| p.1).collect(),
            result: results(field(node, "result"), self.source),
        }
    }

    fn receiver(&self, node: Node) -> Option<(Arc<str>, Vec<Arc<str>>)> {
        let list = field(node, "receiver")?;
        let (_, ty) = params(list, self.source).into_iter().next()?;
        let Written::Path(name, args) = ty else {
            return None;
        };
        let args = args.into_iter().filter_map(|a| match a {
            Written::Path(p, _) => p.last().cloned(),
            _ => None,
        });
        Some((name.last()?.clone(), args.collect()))
    }

    fn type_spec(&mut self, node: Node) {
        let (Some(name), Some(body)) = (field(node, "name"), field(node, "type")) else {
            return;
        };
        let name = text(name, self.source);
        let alias = node.kind() == "type_alias";
        let kind = match body.kind() {
            "interface_type" => "interface",
            "struct_type" => "struct",
            _ => "type",
        };
        let def = self.define(name, None, kind, node);
        let generics = self.generics(node);
        let shape = match body.kind() {
            "struct_type" => {
                let (fields, embeds) = members(body, self.source);
                Shape::Struct { fields, embeds }
            }
            "interface_type" => {
                let (mut methods, mut embeds) = (Vec::new(), Vec::new());
                for one in kids(body) {
                    if one.kind() == "method_elem" {
                        let Some(own) = field(one, "name") else {
                            continue;
                        };
                        let own = text(own, self.source);
                        let func = self.func(one, own, Some((arc(name), Vec::new())));
                        methods.push(self.decl.funcs.len() as u32);
                        self.decl.funcs.push(func);
                    } else {
                        embeds.push(written(one, self.source));
                    }
                }
                Shape::Interface { methods, embeds }
            }
            _ if alias => Shape::Alias(written(body, self.source)),
            _ => Shape::Named(written(body, self.source)),
        };
        self.decl.types.push(Type {
            def,
            name: arc(name),
            generics,
            shape,
        });
    }

    fn var_spec(&mut self, node: Node) {
        let said = spelled(node);
        let ty = field(said, "type").map(|t| written(t, self.source));
        let values = field(said, "value").map(kids).unwrap_or_default();
        let mut cursor = node.walk();
        let names: Vec<Node> = node
            .children_by_field_name("name", &mut cursor)
            .filter(|n| n.kind() == "identifier")
            .collect();
        for (at, name) in names.iter().enumerate() {
            let one = values.len() == 1 && names.len() > 1;
            let value = values.get(if one { 0 } else { at });
            let found = value.map_or(Written::Unknown, |v| initial(*v, self.source));
            self.decl.vars.push(Var {
                name: arc(text(*name, self.source)),
                ty: ty.clone().unwrap_or(found),
                part: (one && ty.is_none()).then_some(at),
            });
        }
    }

    fn file(&mut self, root: Node) {
        for node in kids(root) {
            match node.kind() {
                "package_clause" => {
                    let name = node.named_child(0);
                    self.decl.package = name.map(|n| arc(text(n, self.source)));
                }
                "import_declaration" => {
                    let mut specs = kids(node);
                    if let [list] = specs[..] {
                        if list.kind() == "import_spec_list" {
                            specs = kids(list);
                        }
                    }
                    for spec in specs {
                        let Some(path) = field(spec, "path") else {
                            continue;
                        };
                        let path = arc(text(path, self.source).trim_matches(['"', '`']));
                        let name = field(spec, "name").map(|n| arc(text(n, self.source)));
                        self.decl.imports.push((name, path));
                    }
                }
                "function_declaration" | "method_declaration" => {
                    let Some(name) = field(node, "name") else {
                        continue;
                    };
                    let receiver = self.receiver(node);
                    let func = self.func(node, text(name, self.source), receiver);
                    self.starts.insert(node.start_byte(), func.def);
                    self.decl.funcs.push(func);
                }
                "type_declaration" => {
                    for spec in kids(node) {
                        self.type_spec(spec);
                    }
                }
                "var_declaration" | "const_declaration" => {
                    let mut specs = Vec::new();
                    for one in kids(node) {
                        match one.kind() {
                            "var_spec_list" => specs.extend(kids(one)),
                            _ => specs.push(one),
                        }
                    }
                    for spec in specs {
                        self.var_spec(spec);
                    }
                }
                _ => {}
            }
        }
    }
}

#[derive(Clone, Default)]
struct Package {
    funcs: HashMap<Arc<str>, Vec<Id>>,
    types: HashMap<Arc<str>, Id>,
    vars: HashMap<Arc<str>, (u32, u32)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Import {
    Own(usize),
    Outside,
}

#[derive(Default)]
pub(super) struct Go {
    files: Vec<Arc<Decl>>,
    packages: Vec<Package>,
    package_of: Vec<usize>,
    imports: Vec<HashMap<Arc<str>, Import>>,
    /// Position of a function or type among those of its file, by definition.
    funcs: HashMap<Id, u32>,
    types: HashMap<Id, u32>,
    /// Methods declared on a type.
    declared: HashMap<Id, HashMap<Arc<str>, Vec<Id>>>,
    /// Methods of a type with those of embedded types.
    all: HashMap<Id, HashMap<Arc<str>, Vec<Id>>>,
    /// Interfaces by the name of each method they ask for.
    asking: HashMap<Arc<str>, Vec<Id>>,
    /// Types by the name of each method they have.
    having: HashMap<Arc<str>, Vec<Id>>,
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// What a name on a value is.
enum Member {
    Method(Vec<Id>, HashMap<Arc<str>, Ty>),
    Field(Ty),
    Outside,
    Unknown,
}

const BASIC: &[&str] = &[
    "bool",
    "string",
    "int",
    "int8",
    "int16",
    "int32",
    "int64",
    "uint",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "uintptr",
    "byte",
    "rune",
    "float32",
    "float64",
    "complex64",
    "complex128",
    "error",
    "any",
    "comparable",
];

const BUILT_IN: &[&str] = &[
    "append", "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "make", "max",
    "min", "new", "panic", "print", "println", "real", "recover",
];

impl Go {
    fn func(&self, id: Id) -> Option<&Func> {
        let at = *self.funcs.get(&id)?;
        self.files.get(id.0 as usize)?.funcs.get(at as usize)
    }

    fn ty(&self, id: Id) -> Option<&Type> {
        let at = *self.types.get(&id)?;
        self.files.get(id.0 as usize)?.types.get(at as usize)
    }

    fn package(&self, file: u32) -> Option<&Package> {
        self.packages.get(*self.package_of.get(file as usize)?)
    }

    /// `names` says what type parameters stand for.
    fn resolve(&self, written: &Written, file: u32, names: &Names, depth: u32) -> Ty {
        if depth > 24 {
            return Ty::Unknown;
        }
        let all = |list: &[Written]| -> Vec<Ty> {
            list.iter()
                .map(|w| self.resolve(w, file, names, depth + 1))
                .collect()
        };
        match written {
            Written::Path(path, args) => {
                let found = match &path[..] {
                    [name] => {
                        if let Some(known) = names.get(name) {
                            return known.clone();
                        }
                        if matches!(&**name, "[]" | "map" | "chan") {
                            return Ty::Ext(name.clone(), all(args));
                        }
                        let own = self.package(file).and_then(|p| p.types.get(name));
                        match own {
                            Some(id) => *id,
                            None if BASIC.contains(&&**name) => {
                                return Ty::Ext(name.clone(), Vec::new())
                            }
                            None => return Ty::Unknown,
                        }
                    }
                    [package, name] => {
                        let import = self.imports.get(file as usize).and_then(|i| i.get(package));
                        match import {
                            Some(Import::Own(at)) => match self.packages[*at].types.get(name) {
                                Some(id) => *id,
                                None => return Ty::Unknown,
                            },
                            _ => return Ty::Ext(name.clone(), all(args)),
                        }
                    }
                    _ => return Ty::Unknown,
                };
                let Some(ty) = self.ty(found) else {
                    return Ty::Unknown;
                };
                let args = all(args);
                if let Shape::Alias(real) = &ty.shape {
                    let names = Self::bind(&ty.generics, &args);
                    return self.resolve(real, found.0, &names, depth + 1);
                }
                Ty::Own(found, args)
            }
            Written::Tuple(list) => Ty::Tuple(all(list)),
            Written::Record(fields, embeds) => {
                let types = fields
                    .iter()
                    .map(|f| self.resolve(&f.1, file, names, depth + 1));
                let names = fields.iter().map(|f| f.0.clone());
                Ty::Record(names.zip(types).collect(), all(embeds))
            }
            Written::Fn(params, result) => Ty::Fn(
                all(params),
                Box::new(self.resolve(result, file, names, depth + 1)),
            ),
            // The result of a call that starts a package variable.
            Written::Assoc(callee, None, how) => {
                let Written::Path(path, given) = &**callee else {
                    return Ty::Unknown;
                };
                let (package, name) = match &path[..] {
                    [name] => (self.package(file), name),
                    [package, name] => {
                        match self.imports.get(file as usize).and_then(|i| i.get(package)) {
                            Some(Import::Own(at)) => (self.packages.get(*at), name),
                            Some(Import::Outside) => return outside(),
                            None => return Ty::Unknown,
                        }
                    }
                    _ => return Ty::Unknown,
                };
                let Some(package) = package else {
                    return Ty::Unknown;
                };
                if let Some(func) = package.funcs.get(name).and_then(|f| f.first()) {
                    let Some(generics) = self.func(*func).map(|f| &f.generics) else {
                        return Ty::Unknown;
                    };
                    let names = match given.is_empty() {
                        true => Self::open(generics),
                        false => Self::bind(generics, &all(given)),
                    };
                    let result = self.result(*func, &names);
                    return match &**how {
                        "fn" => Ty::Fn(Vec::new(), Box::new(result)),
                        _ => result,
                    };
                }
                if &**how == "fn" {
                    return Ty::Unknown;
                }
                match package.types.get(name) {
                    Some(id) => Ty::Own(*id, Vec::new()),
                    None => Ty::Unknown,
                }
            }
            _ => Ty::Unknown,
        }
    }

    fn bind(generics: &[(Arc<str>, Written)], args: &[Ty]) -> Names {
        let names = generics.iter().map(|g| g.0.clone());
        names
            .zip(args.iter().cloned().chain(std::iter::repeat(Ty::Unknown)))
            .collect()
    }

    /// Type parameters that nothing is known about yet.
    fn open(generics: &[(Arc<str>, Written)]) -> Names {
        let open = |g: &(Arc<str>, Written)| (g.0.clone(), Ty::Param(g.0.clone(), Vec::new()));
        generics.iter().map(open).collect()
    }

    fn result(&self, func: Id, names: &Names) -> Ty {
        self.func(func)
            .map_or(Ty::Unknown, |f| self.resolve(&f.result, func.0, names, 0))
    }

    /// What a named type is made of.
    fn under(&self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        for _ in 0..16 {
            let Ty::Own(id, args) = &ty else { break };
            let Some(Type {
                shape: Shape::Named(real),
                generics,
                ..
            }) = self.ty(*id)
            else {
                break;
            };
            ty = self.resolve(real, id.0, &Self::bind(generics, args), 0);
        }
        ty
    }

    /// Finds a name on a type and on what it embeds, the nearest first.
    fn member(&self, ty: &Ty, name: &str) -> Member {
        let mut queue = VecDeque::from([ty.clone()]);
        let mut seen = 0;
        let mut outside = false;
        while let Some(ty) = queue.pop_front() {
            seen += 1;
            if seen > MAX_EMBEDDED {
                break;
            }
            match &ty {
                Ty::Ext(..) => outside = true,
                Ty::Param(_, bounds) => queue.extend(bounds.iter().cloned()),
                Ty::Record(fields, embeds) => {
                    if let Some((_, ty)) = fields.iter().find(|f| &*f.0 == name) {
                        return Member::Field(ty.clone());
                    }
                    queue.extend(embeds.iter().cloned());
                }
                Ty::Own(id, args) => {
                    let Some(own) = self.ty(*id) else { continue };
                    let names = Self::bind(&own.generics, args);
                    if let Some(found) = self.declared.get(id).and_then(|m| m.get(name)) {
                        // The method has its own names for the type's parameters.
                        let receiver = found.first().and_then(|f| self.func(*f));
                        let receiver = receiver.and_then(|f| f.receiver.as_ref());
                        let renamed =
                            receiver.map(|r| r.1.iter().cloned().zip(args.iter().cloned()));
                        let mut names = names;
                        names.extend(renamed.into_iter().flatten());
                        return Member::Method(found.clone(), names);
                    }
                    let at = |w: &Written| self.resolve(w, id.0, &names, 0);
                    match &own.shape {
                        Shape::Struct { fields, embeds } => {
                            if let Some((_, ty)) = fields.iter().find(|f| &*f.0 == name) {
                                return Member::Field(at(ty));
                            }
                            queue.extend(embeds.iter().map(at));
                        }
                        Shape::Interface { embeds, .. } => queue.extend(embeds.iter().map(at)),
                        // A type made from a struct has its fields, one made from an interface its methods.
                        Shape::Named(real) | Shape::Alias(real) => match at(real) {
                            made @ Ty::Own(..) => {
                                if let Member::Field(ty) = self.member(&made, name) {
                                    return Member::Field(ty);
                                }
                                let Ty::Own(id, _) = &made else { continue };
                                let shape = self.ty(*id).map(|t| &t.shape);
                                if matches!(shape, Some(Shape::Interface { .. })) {
                                    queue.push_back(made);
                                }
                            }
                            Ty::Ext(..) => outside = true,
                            _ => {}
                        },
                    }
                }
                _ => {}
            }
        }
        if outside {
            Member::Outside
        } else {
            Member::Unknown
        }
    }

    fn collect(&self, id: Id) -> HashMap<Arc<str>, Vec<Id>> {
        let mut out: HashMap<Arc<str>, Vec<Id>> = HashMap::new();
        let mut queue = VecDeque::from([id]);
        let mut seen = HashSet::from([id]);
        while let Some(id) = queue.pop_front() {
            if let Some(own) = self.declared.get(&id) {
                for (name, ids) in own {
                    out.entry(name.clone()).or_insert_with(|| ids.clone());
                }
            }
            let empty = Names::new();
            let embeds = match self.ty(id).map(|t| &t.shape) {
                Some(Shape::Struct { embeds, .. } | Shape::Interface { embeds, .. }) => {
                    embeds.clone()
                }
                _ => continue,
            };
            for one in embeds {
                if let Ty::Own(next, _) = self.resolve(&one, id.0, &empty, 0) {
                    if seen.len() < MAX_EMBEDDED && seen.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
        }
        out
    }

    fn is_interface(&self, id: Id) -> bool {
        matches!(self.ty(id).map(|t| &t.shape), Some(Shape::Interface { .. }))
    }

    /// Has a type every method of an interface, with as many parameters and results?
    fn satisfies(&self, ty: Id, interface: Id) -> bool {
        let (Some(has), Some(asks)) = (self.all.get(&ty), self.all.get(&interface)) else {
            return false;
        };
        let count = |w: &Written| match w {
            Written::Tuple(all) => all.len(),
            _ => 1,
        };
        !asks.is_empty()
            && asks.iter().all(|(name, asked)| {
                let one = has.get(name).and_then(|m| m.first());
                let pair = one.and_then(|m| self.func(*m)).zip(self.func(asked[0]));
                pair.is_some_and(|(own, asked)| {
                    own.params.len() == asked.params.len()
                        && count(&own.result) == count(&asked.result)
                })
            })
    }

    /// The type a method is declared on.
    fn owner(&self, method: Id) -> Option<Id> {
        let func = self.func(method)?;
        let (name, _) = func.receiver.as_ref()?;
        self.package(method.0)?.types.get(name).copied()
    }
}

/// Something of a library. In Go it cannot be a type of this project unless one is handed in.
fn outside() -> Ty {
    Ty::ext("?", Vec::new())
}

impl Index for Go {
    type Decl = Decl;

    fn read(_path: &str, source: &str) -> (Decl, Vec<DefInfo>, Vec<Span>) {
        let mut reader = Reader {
            source,
            ..Reader::default()
        };
        if let Some(tree) = parse(&PARSER, tree_sitter_go::LANGUAGE.into(), source) {
            reader.file(tree.root_node());
        }
        (reader.decl, reader.infos, reader.spans)
    }

    fn link(files: &[Arc<Decl>], paths: &[String], manifests: &BTreeMap<String, String>) -> Self {
        let mut go = Go {
            files: files.to_vec(),
            ..Go::default()
        };
        let mut numbers: HashMap<(&str, &str), usize> = HashMap::new();
        // The package a folder is imported as: not its outside tests.
        let mut folders: HashMap<&str, usize> = HashMap::new();
        for (file, decl) in files.iter().enumerate() {
            let dir = folder(&paths[file]);
            let name = decl.package.as_deref().unwrap_or_default();
            let number = *numbers.entry((dir, name)).or_insert_with(|| {
                go.packages.push(Package::default());
                go.packages.len() - 1
            });
            if !name.ends_with("_test") {
                folders.entry(dir).or_insert(number);
            }
            go.package_of.push(number);
            let package = &mut go.packages[number];
            for (at, func) in decl.funcs.iter().enumerate() {
                let id = (file as u32, func.def);
                go.funcs.insert(id, at as u32);
                if func.receiver.is_none() {
                    package.funcs.entry(func.name.clone()).or_default().push(id);
                }
            }
            for (at, ty) in decl.types.iter().enumerate() {
                let id = (file as u32, ty.def);
                go.types.insert(id, at as u32);
                package.types.entry(ty.name.clone()).or_insert(id);
            }
            for (at, var) in decl.vars.iter().enumerate() {
                let place = (file as u32, at as u32);
                package.vars.entry(var.name.clone()).or_insert(place);
            }
        }
        let mut modules: Vec<(&str, &str)> = Vec::new();
        for (path, body) in manifests.iter().filter(|(p, _)| p.ends_with("go.mod")) {
            let name = body.lines().find_map(|l| l.trim().strip_prefix("module "));
            if let Some(name) = name {
                let name = name.split("//").next().unwrap_or(name);
                modules.push((name.trim().trim_matches('"'), folder(path)));
            }
        }
        modules.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        for decl in files {
            let mut names = HashMap::new();
            for (alias, path) in &decl.imports {
                let own = modules.iter().find_map(|(name, dir)| {
                    let rest = path.strip_prefix(name)?;
                    let rest = match rest {
                        "" => "",
                        _ => rest.strip_prefix('/')?,
                    };
                    let dir = match (dir.is_empty(), rest.is_empty()) {
                        (true, _) => rest.to_owned(),
                        (_, true) => (*dir).to_owned(),
                        _ => format!("{dir}/{rest}"),
                    };
                    folders.get(dir.as_str()).copied()
                });
                let written = own.and_then(|n| {
                    let first = go.package_of.iter().position(|p| *p == n)?;
                    files[first].package.clone()
                });
                let last = || {
                    let mut parts = path.rsplit('/');
                    let mut last = parts.next().unwrap_or(path);
                    let version = last
                        .strip_prefix('v')
                        .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
                    if version {
                        last = parts.next().unwrap_or(last);
                    }
                    arc(last.split('.').next().unwrap_or(last))
                };
                let name = alias.clone().or(written).unwrap_or_else(last);
                names.insert(name, own.map_or(Import::Outside, Import::Own));
            }
            go.imports.push(names);
        }
        // `import . "x"`, as tests from outside write it: the names of `x` stand without it.
        for file in 0..files.len() {
            let own = go.package_of[file];
            let Some(Import::Own(from)) = go.imports[file].get(".").copied() else {
                continue;
            };
            if from == own {
                continue;
            }
            let other = go.packages[from].clone();
            let package = &mut go.packages[own];
            for (name, ids) in other.funcs {
                package.funcs.entry(name).or_insert(ids);
            }
            for (name, id) in other.types {
                package.types.entry(name).or_insert(id);
            }
            for (name, place) in other.vars {
                package.vars.entry(name).or_insert(place);
            }
        }
        for (file, decl) in files.iter().enumerate() {
            for func in &decl.funcs {
                let id = (file as u32, func.def);
                if let Some(owner) = go.owner(id) {
                    let methods = go.declared.entry(owner).or_default();
                    methods.entry(func.name.clone()).or_default().push(id);
                }
            }
        }
        let mut ids: Vec<Id> = go.types.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let all = go.collect(id);
            let list = if go.is_interface(id) {
                &mut go.asking
            } else {
                &mut go.having
            };
            for name in all.keys() {
                list.entry(name.clone()).or_default().push(id);
            }
            go.all.insert(id, all);
        }
        go
    }

    fn sites(&self, file: u32, source: &str) -> Vec<Site> {
        let Some(tree) = parse(&PARSER, tree_sitter_go::LANGUAGE.into(), source) else {
            return Vec::new();
        };
        let mut reader = Reader {
            source,
            ..Reader::default()
        };
        reader.file(tree.root_node());
        let mut walk = Walk {
            go: self,
            file,
            source,
            scopes: vec![HashMap::new()],
            sites: Vec::new(),
            from: None,
            names: Names::new(),
            depth: 0,
        };
        for node in kids(tree.root_node()) {
            match node.kind() {
                "function_declaration" | "method_declaration" => {
                    let def = reader.starts.get(&node.start_byte()).copied();
                    walk.function(node, def);
                }
                "var_declaration" | "const_declaration" => {
                    walk.scopes.push(HashMap::new());
                    walk.children(node);
                    walk.scopes.pop();
                }
                _ => {}
            }
        }
        walk.sites
    }

    fn leads(&self, file: u32, name: &[&str]) -> Vec<Id> {
        let [alias, name] = name else {
            return Vec::new();
        };
        let imports = self.imports.get(file as usize);
        let Some(Import::Own(at)) = imports.and_then(|i| i.get(*alias)) else {
            return Vec::new();
        };
        let package = &self.packages[*at];
        let ty = package.types.get(*name).copied();
        let var = package.vars.get(*name).map(|v| (v.0, 0));
        match package.funcs.get(*name) {
            Some(all) => all.clone(),
            None => ty.or(var).into_iter().collect(),
        }
    }

    fn replaces(&self, id: Id) -> Vec<Id> {
        let (Some(func), Some(owner)) = (self.func(id), self.owner(id)) else {
            return Vec::new();
        };
        if self.is_interface(owner) {
            return Vec::new();
        }
        // The method can also stand in for one through a type that embeds its owner.
        let types = self.having.get(&func.name).into_iter().flatten();
        let types: Vec<Id> = types
            .filter(|t| {
                let method = self.all.get(t).and_then(|m| m.get(&func.name));
                method.is_some_and(|m| m.contains(&id))
            })
            .copied()
            .collect();
        let mut out = BTreeSet::new();
        for interface in self.asking.get(&func.name).into_iter().flatten() {
            if types.iter().any(|t| self.satisfies(*t, *interface)) {
                let asked = self.all.get(interface).and_then(|m| m.get(&func.name));
                out.extend(asked.into_iter().flatten().copied());
            }
        }
        out.into_iter().collect()
    }

    fn replaced_by(&self, id: Id) -> Vec<Id> {
        let (Some(func), Some(owner)) = (self.func(id), self.owner(id)) else {
            return Vec::new();
        };
        if !self.is_interface(owner) {
            return Vec::new();
        }
        let mut out = BTreeSet::new();
        for ty in self.having.get(&func.name).into_iter().flatten() {
            if self.satisfies(*ty, owner) {
                let method = self.all.get(ty).and_then(|m| m.get(&func.name));
                out.extend(method.into_iter().flatten().copied());
            }
        }
        out.remove(&id);
        out.into_iter().collect()
    }

    fn implementors(&self, id: Id) -> Vec<Id> {
        if !self.is_interface(id) {
            return Vec::new();
        }
        let first = self.all.get(&id).and_then(|m| m.keys().min());
        let types = first.and_then(|name| self.having.get(name));
        let types = types.into_iter().flatten().copied();
        types.filter(|t| self.satisfies(*t, id)).collect()
    }

    fn aliases(&self, _name: &str) -> Vec<Arc<str>> {
        Vec::new()
    }
}

struct Walk<'a> {
    go: &'a Go,
    file: u32,
    source: &'a str,
    scopes: Vec<HashMap<&'a str, Ty>>,
    sites: Vec<Site>,
    from: Option<u32>,
    /// Type parameters in scope.
    names: Names,
    depth: u32,
}

impl<'a> Walk<'a> {
    fn text(&self, node: Node) -> &'a str {
        text(node, self.source)
    }

    fn resolve(&self, written: &Written) -> Ty {
        self.go.resolve(written, self.file, &self.names, 0)
    }

    fn type_at(&self, node: Option<Node>) -> Ty {
        node.map_or(Ty::Unknown, |n| self.resolve(&written(n, self.source)))
    }

    fn bind(&mut self, name: &'a str, ty: Ty) {
        if name != "_" {
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(name, ty);
            }
        }
    }

    fn local(&self, name: &str) -> Option<&Ty> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn children(&mut self, node: Node) {
        for child in kids(node) {
            self.go(child);
        }
    }

    fn parameters(&mut self, node: Node) {
        for part in ["receiver", "parameters", "result"] {
            let Some(list) = field(node, part).filter(|l| l.kind() == "parameter_list") else {
                continue;
            };
            for (name, ty) in params(list, self.source) {
                if let Some(name) = name {
                    let ty = self.resolve(&ty);
                    self.bind(name, ty);
                }
            }
        }
    }

    fn function(&mut self, node: Node, def: Option<u32>) {
        self.from = def;
        self.names.clear();
        let go = self.go;
        if let Some(func) = def.and_then(|d| go.func((self.file, d))) {
            let mut names: Vec<(Arc<str>, Vec<Ty>)> = Vec::new();
            for (name, bound) in &func.generics {
                let bound = go.resolve(bound, self.file, &Names::new(), 0);
                names.push((name.clone(), vec![bound]));
            }
            if let Some((owner, given)) = &func.receiver {
                let owner = go.package(self.file).and_then(|p| p.types.get(owner));
                if let Some((id, ty)) = owner.and_then(|id| Some((id, go.ty(*id)?))) {
                    for (name, (_, bound)) in given.iter().zip(&ty.generics) {
                        let bound = go.resolve(bound, id.0, &Names::new(), 0);
                        names.push((name.clone(), vec![bound]));
                    }
                }
            }
            for (name, bounds) in names {
                self.names.insert(name.clone(), Ty::Param(name, bounds));
            }
        }
        self.scopes.push(HashMap::new());
        self.parameters(node);
        if let Some(body) = field(node, "body") {
            self.go(body);
        }
        self.scopes.pop();
        self.from = None;
    }

    fn site(&mut self, node: Node, name: &str, to: Vec<Id>, bound: Bound, kind: Use) {
        self.sites.push(Site {
            line: line(node),
            from: self.from,
            name: arc(name),
            to,
            bound,
            kind,
        });
    }

    fn go(&mut self, node: Node) -> Ty {
        if self.depth > MAX_DEPTH {
            return Ty::Unknown;
        }
        self.depth += 1;
        let ty = self.go_inner(node);
        self.depth -= 1;
        ty
    }

    fn scoped(&mut self, node: Node) {
        self.scopes.push(HashMap::new());
        self.children(node);
        self.scopes.pop();
    }

    /// Types of the values on the right, one for each name on the left.
    fn values(&mut self, right: Option<Node>, count: usize) -> Vec<Ty> {
        let values = right.map(kids).unwrap_or_default();
        let mut types: Vec<Ty> = values.iter().map(|v| self.go(*v)).collect();
        if types.len() == 1 && count > 1 {
            types = match types.remove(0) {
                Ty::Tuple(all) => all,
                // `v, ok := m[k]`, and a library function, whose results are all of the library.
                Ty::Ext(name, _) if &*name == "?" => vec![outside(); count],
                one => vec![one, Ty::ext("bool", Vec::new())],
            };
        }
        types.resize(count, Ty::Unknown);
        types
    }

    fn assign(&mut self, left: &[Node], types: Vec<Ty>) {
        for (name, ty) in left.iter().zip(types) {
            if name.kind() == "identifier" {
                self.bind(self.text(*name), ty);
            }
        }
    }

    /// What ranging over a value yields.
    fn items(&self, ty: &Ty) -> Vec<Ty> {
        let int = || Ty::ext("int", Vec::new());
        match self.go.under(ty) {
            Ty::Ext(name, args) => match (&*name, &args[..]) {
                ("[]", [item]) => vec![int(), item.clone()],
                ("map", [key, value]) => vec![key.clone(), value.clone()],
                ("chan", [item]) => vec![item.clone()],
                ("string", _) => vec![int(), Ty::ext("rune", Vec::new())],
                ("?", _) => vec![outside(), outside()],
                _ => vec![int()],
            },
            // `iter.Seq`: a function that is handed the loop's body.
            Ty::Fn(params, _) => match params.first() {
                Some(Ty::Fn(items, _)) => items.clone(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn go_inner(&mut self, node: Node) -> Ty {
        let basic = |name: &str| Ty::ext(name, Vec::new());
        match node.kind() {
            "comment" => Ty::Unknown,
            "interpreted_string_literal" | "raw_string_literal" => basic("string"),
            "int_literal" => basic("int"),
            "float_literal" => basic("float64"),
            "rune_literal" => basic("rune"),
            "true" | "false" => basic("bool"),
            "nil" => Ty::Unknown,
            "identifier" => self.name(node, true),
            "selector_expression" => self.selector(node, true),
            "call_expression" => self.call(node),
            "parenthesized_expression" => {
                let inner = kids(node).first().copied();
                inner.map_or(Ty::Unknown, |n| self.go(n))
            }
            "unary_expression" => {
                let operand = field(node, "operand");
                let ty = operand.map_or(Ty::Unknown, |n| self.go(n));
                let operator = field(node, "operator").map(|o| self.text(o));
                match operator {
                    Some("<-") => self.go.under(&ty).arg(0),
                    Some("!") => basic("bool"),
                    _ => ty,
                }
            }
            "binary_expression" => {
                let left = field(node, "left").map_or(Ty::Unknown, |n| self.go(n));
                let right = field(node, "right").map_or(Ty::Unknown, |n| self.go(n));
                match field(node, "operator").map(|o| self.text(o)) {
                    Some("==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||") => basic("bool"),
                    _ => left.or(|| right),
                }
            }
            "index_expression" => {
                let operand = field(node, "operand").map_or(Ty::Unknown, |n| self.go(n));
                if let Some(index) = field(node, "index") {
                    self.go(index);
                }
                match self.go.under(&operand) {
                    Ty::Ext(name, args) => match (&*name, &args[..]) {
                        ("[]", [item]) | ("map", [_, item]) => item.clone(),
                        ("string", _) => basic("byte"),
                        ("?", _) => outside(),
                        _ => Ty::Unknown,
                    },
                    // `f[int]`
                    function @ Ty::Fn(..) => function,
                    _ => Ty::Unknown,
                }
            }
            "slice_expression" => {
                let operand = field(node, "operand");
                let ty = operand.map_or(Ty::Unknown, |n| self.go(n));
                for part in ["start", "end", "capacity"] {
                    if let Some(part) = field(node, part) {
                        self.go(part);
                    }
                }
                ty
            }
            "type_conversion_expression" if self.generic_function(node).is_some() => {
                // `f[int](x)` reads like a conversion.
                let (Some((name, ids)), Some(ty)) =
                    (self.generic_function(node), field(node, "type"))
                else {
                    return Ty::Unknown;
                };
                let explicit = field(ty, "type_arguments").map(kids).unwrap_or_default();
                let explicit: Vec<Ty> = explicit
                    .into_iter()
                    .map(|a| self.type_at(Some(a)))
                    .collect();
                let first = ids[0];
                self.site(name, self.text(name), ids, Bound::Known, Use::Call);
                let given = field(node, "operand").map_or(Ty::Unknown, |n| self.go(n));
                self.returned(first, Names::new(), &explicit, &[given])
            }
            "type_assertion_expression" | "type_conversion_expression" => {
                if let Some(operand) = field(node, "operand") {
                    self.go(operand);
                }
                self.type_at(field(node, "type"))
            }
            "composite_literal" => {
                let ty = self.type_at(field(node, "type"));
                if let Some(body) = field(node, "body") {
                    self.literal(body, &ty);
                }
                ty
            }
            "func_literal" => {
                self.scopes.push(HashMap::new());
                self.parameters(node);
                if let Some(body) = field(node, "body") {
                    self.go(body);
                }
                self.scopes.pop();
                self.resolve(&initial(node, self.source))
            }
            "short_var_declaration" => {
                let left = field(node, "left").map(kids).unwrap_or_default();
                let types = self.values(field(node, "right"), left.len());
                self.assign(&left, types);
                Ty::Unknown
            }
            "assignment_statement" => {
                let left = field(node, "left").map(kids).unwrap_or_default();
                let types = self.values(field(node, "right"), left.len());
                for (one, ty) in left.iter().zip(types) {
                    if one.kind() != "identifier" {
                        self.go(*one);
                        continue;
                    }
                    // `var x any` keeps its type; one that was not known takes the first value's.
                    let name = self.text(*one);
                    let scope = self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name));
                    if let Some(known) = scope.filter(|known| !known.is_known()) {
                        *known = ty;
                    }
                }
                Ty::Unknown
            }
            "var_spec" | "const_spec" => {
                let mut cursor = node.walk();
                let names: Vec<Node> = node
                    .children_by_field_name("name", &mut cursor)
                    .filter(|n| n.kind() == "identifier")
                    .collect();
                let types = self.values(field(node, "value"), names.len());
                let own = field(spelled(node), "type").map(|t| self.type_at(Some(t)));
                let types = match own {
                    Some(own) => vec![own; names.len()],
                    None => types,
                };
                // At the top of a file the package's names hold.
                if self.from.is_some() {
                    self.assign(&names, types);
                }
                Ty::Unknown
            }
            "range_clause" => {
                let right = field(node, "right").map_or(Ty::Unknown, |n| self.go(n));
                let left = field(node, "left").map(kids).unwrap_or_default();
                let mut types = self.items(&right);
                types.resize(left.len(), Ty::Unknown);
                self.assign(&left, types);
                Ty::Unknown
            }
            "receive_statement" => {
                let left = field(node, "left").map(kids).unwrap_or_default();
                let ty = field(node, "right").map_or(Ty::Unknown, |n| self.go(n));
                let mut types = vec![ty, basic("bool")];
                types.resize(left.len(), Ty::Unknown);
                self.assign(&left, types);
                Ty::Unknown
            }
            "type_switch_statement" => {
                self.scopes.push(HashMap::new());
                if let Some(start) = field(node, "initializer") {
                    self.go(start);
                }
                let value = field(node, "value").map_or(Ty::Unknown, |n| self.go(n));
                let alias = field(node, "alias").and_then(|a| a.named_child(0));
                let alias = alias.map(|a| self.text(a));
                for case in kids(node) {
                    if !matches!(case.kind(), "type_case" | "default_case") {
                        continue;
                    }
                    self.scopes.push(HashMap::new());
                    let mut cursor = case.walk();
                    let types: Vec<Node> = case
                        .children_by_field_name("type", &mut cursor)
                        .filter(Node::is_named)
                        .collect();
                    if let Some(alias) = alias {
                        let ty = match types[..] {
                            [one] => self.type_at(Some(one)),
                            _ => value.clone(),
                        };
                        self.bind(alias, ty);
                    }
                    for child in kids(case) {
                        if !types.contains(&child) {
                            self.go(child);
                        }
                    }
                    self.scopes.pop();
                }
                self.scopes.pop();
                Ty::Unknown
            }
            "block"
            | "if_statement"
            | "for_statement"
            | "expression_switch_statement"
            | "expression_case"
            | "default_case"
            | "communication_case"
            | "select_statement" => {
                self.scoped(node);
                Ty::Unknown
            }
            "labeled_statement" => {
                for child in kids(node) {
                    if child.kind() != "label_name" {
                        self.go(child);
                    }
                }
                Ty::Unknown
            }
            "type_instantiation_expression" => {
                let first = kids(node).first().copied();
                let Some((name, ids)) = first.and_then(|f| self.function_as_type(f)) else {
                    return Ty::Unknown;
                };
                let word = self.text(name);
                self.site(name, word, ids, Bound::Known, Use::Value);
                self.resolve(&initial(node, self.source))
            }
            // A type of this function alone. It has no methods but those it embeds.
            "type_declaration" => {
                for spec in kids(node) {
                    let (Some(name), Some(body)) = (field(spec, "name"), field(spec, "type"))
                    else {
                        continue;
                    };
                    let same = spec.kind() == "type_alias" || body.kind() == "struct_type";
                    let ty = match self.type_at(Some(body)) {
                        Ty::Own(..) if !same => Ty::Unknown,
                        ty => ty,
                    };
                    self.names.insert(arc(self.text(name)), ty);
                }
                Ty::Unknown
            }
            // Types hold no calls worth following.
            kind if kind.ends_with("_type") => Ty::Unknown,
            _ => {
                self.children(node);
                Ty::Unknown
            }
        }
    }

    fn literal(&mut self, body: Node, ty: &Ty) {
        let under = self.go.under(ty);
        let is_map = matches!(&under, Ty::Ext(name, _) if &**name == "map");
        let item = match &under {
            Ty::Ext(name, args) => match (&**name, &args[..]) {
                ("[]", [item]) | ("map", [_, item]) => item.clone(),
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        };
        for element in kids(body) {
            let mut value = Some(element);
            if element.kind() == "keyed_element" {
                let key = field(element, "key").and_then(|k| k.named_child(0));
                // The key of a struct literal is a field, not a name in scope.
                if let Some(key) = key.filter(|k| is_map || k.kind() != "identifier") {
                    if key.kind() != "literal_value" {
                        self.go(key);
                    }
                }
                value = field(element, "value");
            }
            let Some(inner) = value.and_then(|v| v.named_child(0)) else {
                continue;
            };
            if inner.kind() == "literal_value" {
                self.literal(inner, &item);
            } else {
                self.go(inner);
            }
        }
    }

    fn function_type(&self, id: Id) -> Ty {
        let Some(func) = self.go.func(id) else {
            return Ty::Unknown;
        };
        let names = Go::open(&func.generics);
        let params = func.params.iter();
        Ty::Fn(
            params
                .map(|p| self.go.resolve(p, id.0, &names, 0))
                .collect(),
            Box::new(self.go.result(id, &names)),
        )
    }

    fn variable(&self, place: (u32, u32)) -> Ty {
        let var = &self.go.files[place.0 as usize].vars[place.1 as usize];
        let ty = self.go.resolve(&var.ty, place.0, &Names::new(), 0);
        match (var.part, ty) {
            (Some(part), ty @ Ty::Tuple(_)) => ty.arg(part),
            (Some(0) | None, ty) => ty,
            _ => Ty::Unknown,
        }
    }

    /// A name that stands for a value. With `used`, a function that is handed over is noted.
    fn name(&mut self, node: Node, used: bool) -> Ty {
        let name = self.text(node);
        if let Some(ty) = self.local(name) {
            return ty.clone();
        }
        let go = self.go;
        let Some(package) = go.package(self.file) else {
            return Ty::Unknown;
        };
        if let Some(ids) = package.funcs.get(name) {
            if used {
                self.site(node, name, ids.clone(), Bound::Known, Use::Value);
            }
            return self.function_type(ids[0]);
        }
        package
            .vars
            .get(name)
            .map_or(Ty::Unknown, |v| self.variable(*v))
    }

    /// The package a name stands for, unless something local hides it.
    fn import(&self, node: Node) -> Option<Import> {
        let name = (node.kind() == "identifier").then(|| self.text(node))?;
        if self.local(name).is_some() {
            return None;
        }
        self.go.imports.get(self.file as usize)?.get(name).copied()
    }

    /// The type a name stands for: `T` in `T.Method` or `T(x)`.
    fn named_type(&self, node: Node) -> Option<Ty> {
        match node.kind() {
            "identifier" | "type_identifier" => {
                let name = self.text(node);
                if self.local(name).is_some() {
                    return None;
                }
                let ty = self.resolve(&Written::Path(vec![arc(name)], Vec::new()));
                ty.is_known().then_some(ty)
            }
            "selector_expression" => {
                let Some(Import::Own(_)) = field(node, "operand").and_then(|o| self.import(o))
                else {
                    return None;
                };
                let parts = [field(node, "operand")?, field(node, "field")?];
                let parts = parts.map(|p| arc(self.text(p)));
                let ty = self.resolve(&Written::Path(parts.to_vec(), Vec::new()));
                ty.is_known().then_some(ty)
            }
            "parenthesized_expression" | "index_expression" => {
                let inner = field(node, "operand").or_else(|| kids(node).first().copied())?;
                self.named_type(inner)
            }
            "unary_expression" => self.named_type(field(node, "operand")?),
            _ => None,
        }
    }

    fn selector(&mut self, node: Node, used: bool) -> Ty {
        let (Some(operand), Some(name)) = (field(node, "operand"), field(node, "field")) else {
            return Ty::Unknown;
        };
        let word = self.text(name);
        match self.import(operand) {
            Some(Import::Outside) => return outside(),
            Some(Import::Own(at)) => {
                let go = self.go;
                let package = &go.packages[at];
                if let Some(ids) = package.funcs.get(word) {
                    if used {
                        self.site(name, word, ids.clone(), Bound::Known, Use::Value);
                    }
                    return self.function_type(ids[0]);
                }
                let var = package.vars.get(word);
                return var.map_or(Ty::Unknown, |v| self.variable(*v));
            }
            None => {}
        }
        let ty = match self.named_type(operand) {
            Some(ty) => ty,
            None => self.go(operand),
        };
        match self.go.member(&ty, word) {
            Member::Field(ty) => ty,
            Member::Method(ids, names) => {
                if used {
                    self.site(name, word, ids.clone(), Bound::Known, Use::Value);
                }
                Ty::Fn(Vec::new(), Box::new(self.go.result(ids[0], &names)))
            }
            Member::Outside => outside(),
            Member::Unknown => Ty::Unknown,
        }
    }

    /// The function that `f[int](x)` calls, and where its name stands.
    fn generic_function<'t>(&self, node: Node<'t>) -> Option<(Node<'t>, Vec<Id>)> {
        let ty = field(node, "type").filter(|t| t.kind() == "generic_type")?;
        self.function_as_type(field(ty, "type")?)
    }

    /// A function whose name was read as that of a type.
    fn function_as_type<'t>(&self, base: Node<'t>) -> Option<(Node<'t>, Vec<Id>)> {
        let (name, package) = match base.kind() {
            "qualified_type" => {
                let package = arc(self.text(field(base, "package")?));
                let import = self.go.imports.get(self.file as usize)?.get(&package)?;
                let Import::Own(at) = import else { return None };
                (field(base, "name")?, self.go.packages.get(*at)?)
            }
            _ => (base, self.go.package(self.file)?),
        };
        let ids = package.funcs.get(self.text(name))?;
        Some((name, ids.clone()))
    }

    fn returned(&self, id: Id, mut names: Names, explicit: &[Ty], args: &[Ty]) -> Ty {
        let Some(func) = self.go.func(id) else {
            return Ty::Unknown;
        };
        if !func.generics.is_empty() {
            let open = Go::open(&func.generics);
            let mut found = Go::bind(
                &func.generics[..explicit.len().min(func.generics.len())],
                explicit,
            );
            for (wanted, given) in func.params.iter().zip(args) {
                let wanted = self.go.resolve(wanted, id.0, &open, 0);
                unify(&wanted, given, &mut found);
            }
            for (name, _) in &func.generics {
                let ty = found.remove(name).unwrap_or(Ty::Unknown);
                names.insert(name.clone(), ty);
            }
        }
        self.go.result(id, &names)
    }

    fn call(&mut self, node: Node) -> Ty {
        let Some(mut callee) = field(node, "function") else {
            return Ty::Unknown;
        };
        let mut explicit: Vec<Ty> = field(node, "type_arguments")
            .map(kids)
            .unwrap_or_default()
            .into_iter()
            .map(|a| self.type_at(Some(a)))
            .collect();
        loop {
            match callee.kind() {
                "parenthesized_expression" => match kids(callee).first() {
                    Some(inner) => callee = *inner,
                    None => return Ty::Unknown,
                },
                // `f[int](x)`: a list of types only where the operand names a function or type.
                "index_expression" => {
                    let operand = field(callee, "operand");
                    let names = |n: &Node| {
                        n.kind() == "identifier" && self.local(self.text(*n)).is_none()
                            || n.kind() == "selector_expression"
                                && field(*n, "operand").is_some_and(|o| self.import(o).is_some())
                    };
                    let Some(operand) = operand.filter(names) else {
                        break;
                    };
                    if !matches!(self.quiet(operand), Ty::Fn(..))
                        && self.named_type(operand).is_none()
                    {
                        break;
                    }
                    if let Some(index) = field(callee, "index") {
                        explicit = vec![self.type_at(Some(index))];
                    }
                    callee = operand;
                }
                _ => break,
            }
        }
        let list = field(node, "arguments").map(kids).unwrap_or_default();
        if callee.kind() == "identifier" {
            let name = self.text(callee);
            let hidden = self.local(name).is_some()
                || self
                    .go
                    .package(self.file)
                    .is_some_and(|p| p.funcs.contains_key(name));
            if !hidden && BUILT_IN.contains(&name) {
                if matches!(name, "new" | "make") {
                    let ty = self.type_at(list.first().copied());
                    for arg in list.iter().skip(1) {
                        self.go(*arg);
                    }
                    return ty;
                }
                let types: Vec<Ty> = list.iter().map(|a| self.go(*a)).collect();
                return match name {
                    "append" | "min" | "max" => types.into_iter().next().unwrap_or(Ty::Unknown),
                    "len" | "cap" | "copy" => Ty::ext("int", Vec::new()),
                    _ => Ty::Unknown,
                };
            }
        }
        // The type of the callee first: its calls stand before the arguments' in the text.
        let go = self.go;
        if callee.kind() == "identifier" {
            let name = self.text(callee);
            if self.local(name).is_none() {
                if let Some(ids) = go.package(self.file).and_then(|p| p.funcs.get(name)) {
                    self.site(callee, name, ids.clone(), Bound::Known, Use::Call);
                    let args: Vec<Ty> = list.iter().map(|a| self.go(*a)).collect();
                    return self.returned(ids[0], Names::new(), &explicit, &args);
                }
            }
        }
        if let Some(ty) = self.named_type(callee) {
            // A conversion.
            for arg in &list {
                self.go(*arg);
            }
            return match ty {
                Ty::Own(id, _) if !explicit.is_empty() => Ty::Own(id, explicit),
                ty => ty,
            };
        }
        if callee.kind() == "selector_expression" {
            let (Some(operand), Some(field_name)) =
                (field(callee, "operand"), field(callee, "field"))
            else {
                return Ty::Unknown;
            };
            let word = self.text(field_name);
            match self.import(operand) {
                Some(Import::Own(at)) if go.packages[at].funcs.contains_key(word) => {
                    let ids = go.packages[at].funcs[word].clone();
                    let first = ids[0];
                    self.site(field_name, word, ids, Bound::Known, Use::Call);
                    let args: Vec<Ty> = list.iter().map(|a| self.go(*a)).collect();
                    return self.returned(first, Names::new(), &explicit, &args);
                }
                Some(import) => {
                    let ty = self.selector(callee, false);
                    let bound = match import {
                        Import::Outside => Bound::External,
                        Import::Own(_) => Bound::Unknown,
                    };
                    let bound = if ty.is_known() {
                        Bound::External
                    } else {
                        bound
                    };
                    self.site(field_name, word, Vec::new(), bound, Use::Call);
                    for arg in &list {
                        self.go(*arg);
                    }
                    return match ty {
                        Ty::Fn(_, result) => *result,
                        _ if import == Import::Outside => outside(),
                        _ => Ty::Unknown,
                    };
                }
                None => {}
            }
            let ty = match self.named_type(operand) {
                Some(ty) => ty,
                None => self.go(operand),
            };
            let member = go.member(&ty, word);
            return match member {
                Member::Method(ids, names) => {
                    let first = ids[0];
                    self.site(field_name, word, ids, Bound::Known, Use::Call);
                    let args: Vec<Ty> = list.iter().map(|a| self.go(*a)).collect();
                    self.returned(first, names, &explicit, &args)
                }
                other => {
                    let bound = match &other {
                        Member::Unknown => Bound::Unknown,
                        _ => Bound::External,
                    };
                    self.site(field_name, word, Vec::new(), bound, Use::Call);
                    for arg in &list {
                        self.go(*arg);
                    }
                    match other {
                        Member::Field(ty) => match go.under(&ty) {
                            Ty::Fn(_, result) => *result,
                            _ => Ty::Unknown,
                        },
                        Member::Outside => outside(),
                        _ => Ty::Unknown,
                    }
                }
            };
        }
        let ty = self.go(callee);
        for arg in &list {
            self.go(*arg);
        }
        match go.under(&ty) {
            Ty::Fn(_, result) => *result,
            _ => Ty::Unknown,
        }
    }

    /// A type without noting anything.
    fn quiet(&mut self, node: Node) -> Ty {
        let before = self.sites.len();
        let ty = self.go(node);
        self.sites.truncate(before);
        ty
    }
}
