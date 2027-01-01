//! Walks the functions of one file with the types of their locals, and notes what each call reaches.

use super::super::{field, kids, unify, Bound, Id, Names, Site, Ty, Use, Written, MAX_DEPTH};
use super::library::{ext, fill, is_holder, is_list, is_map, number, Asked};
use super::names::{site, word, Around, Found, Method, Rust, Space};
use super::{expand, macros, tree, written, By, Fields, Form, List, Reader, Shape};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tree_sitter::Node;

/// Macros written out for one file, those inside others counted.
const MAX_EXPANDED: u32 = 3000;
/// Macros in macros go no deeper.
const MAX_NESTED: u32 = MAX_DEPTH - 60;

/// A local name: its type, or the function written inside this one.
#[derive(Clone)]
struct Local {
    ty: Ty,
    func: Option<u32>,
    form: Option<Form>,
}

pub(super) struct Walk<'a> {
    pub rust: &'a Rust,
    file: u32,
    source: &'a str,
    /// The text before macros were opened; every place is the same.
    plain: &'a str,
    /// Macros that may still be written out.
    left: u32,
    /// Where names of macros start that are read as calls.
    macros: HashSet<usize>,
    funcs: HashMap<usize, u32>,
    modules: HashMap<usize, u32>,
    impls: HashMap<usize, u32>,
    scopes: Vec<HashMap<&'a str, Local>>,
    sites: Vec<Site>,
    from: Option<u32>,
    around: Around,
    /// What the function around returns.
    returns: Ty,
    depth: u32,
}

/// What a path in front of `(`, or alone, stands for.
enum Callee {
    /// The functions, and the type they were found on.
    Funcs(Vec<Id>, Option<Ty>),
    /// A tuple struct or variant. The flag marks one without fields.
    Makes(Ty, bool),
    Value(Ty),
    Outside(Option<Ty>, Arc<str>),
    /// Impls of one trait that only the form of the argument tells apart.
    Several(Vec<Id>, Ty),
    Unknown,
}

/// The type of `a..b`, `..=b` and the others.
fn range(text: &str, node: Node, source: &str) -> &'static str {
    let sides = kids(node);
    let ends = |n: &Node| source.get(n.byte_range()).unwrap_or_default();
    let left = sides.first().is_some_and(|n| text.starts_with(ends(n)));
    let right = sides.last().is_some_and(|n| text.ends_with(ends(n)));
    let mut cursor = node.walk();
    let closed = node.children(&mut cursor).any(|n| n.kind() == "..=");
    match (left, right, closed) {
        (true, true, false) => "Range",
        (true, true, true) => "RangeInclusive",
        (true, false, _) => "RangeFrom",
        (false, true, true) => "RangeToInclusive",
        (false, true, false) => "RangeTo",
        (false, false, _) => "RangeFull",
    }
}

/// Of two branches, the one that says more.
fn better(one: Ty, other: Ty) -> Ty {
    match &one {
        Ty::Unknown => other,
        Ty::Tuple(all) if all.is_empty() && other.is_known() => other,
        _ => fill(one, &other),
    }
}

/// The function type among what a parameter has to be.
fn function_of(ty: &Ty) -> Option<&Ty> {
    match ty {
        Ty::Fn(..) => Some(ty),
        Ty::Param(_, bounds) => bounds.iter().find(|b| matches!(b, Ty::Fn(..))),
        _ => None,
    }
}

impl<'a> Walk<'a> {
    pub fn new(
        rust: &'a Rust,
        file: u32,
        (plain, source): (&'a str, &'a str),
        macros: HashSet<usize>,
        reader: Reader,
    ) -> Self {
        Walk {
            rust,
            file,
            source,
            plain,
            left: MAX_EXPANDED,
            macros,
            funcs: reader.funcs,
            modules: reader.modules,
            impls: reader.impls,
            scopes: vec![HashMap::new()],
            sites: Vec::new(),
            from: None,
            around: Around {
                module: rust.module(file, 0),
                ..Around::default()
            },
            returns: Ty::Unknown,
            depth: 0,
        }
    }

    pub fn run(mut self, root: Node) -> Vec<Site> {
        self.children(root);
        self.sites
    }

    fn text(&self, node: Node) -> &'a str {
        word(node, self.source)
    }

    fn resolve(&self, written: &Written) -> Ty {
        self.rust.resolve(written, &self.around, 0)
    }

    fn type_at(&self, node: Option<Node>) -> Ty {
        node.map_or(Ty::Unknown, |n| self.resolve(&written(n, self.source)))
    }

    fn bind(&mut self, name: &'a str, ty: Ty) {
        if let Some(scope) = self.scopes.last_mut() {
            let form = None;
            scope.insert(
                name,
                Local {
                    ty,
                    func: None,
                    form,
                },
            );
        }
    }

    /// Keeps what the type of a new name is written as.
    fn shape(&mut self, pattern: Node, form: Option<Form>) {
        let name = match pattern.kind() {
            "mut_pattern" => pattern.named_child(pattern.named_child_count().saturating_sub(1)),
            _ => Some(pattern),
        };
        let Some(name) = name.filter(|n| n.kind() == "identifier") else {
            return;
        };
        let name = self.text(name);
        if let Some(local) = self.scopes.last_mut().and_then(|s| s.get_mut(name)) {
            local.form = form;
        }
    }

    /// What the type of a value would be written as, where that is plain to see.
    fn form(&self, node: Node) -> Option<Form> {
        let named = |held| Form {
            held,
            ..Form::default()
        };
        match node.kind() {
            "identifier" => self.local(self.text(node))?.form,
            "parenthesized_expression" => self.form(node.named_child(0)?),
            "array_expression" => {
                // The name of `vec![…]` is written over with blanks for the parser.
                let before = self.plain.get(..node.start_byte()).unwrap_or("");
                let list = match before.trim_end().ends_with("vec!") {
                    true => List::Named,
                    false => List::Array,
                };
                Some(Form {
                    list,
                    ..Form::default()
                })
            }
            "reference_expression" => {
                let inner = self.form(field(node, "value")?)?;
                let changes = kids(node).iter().any(|n| n.kind() == "mutable_specifier");
                let held = if changes { By::Mut } else { By::Shared };
                (inner.held == By::Value).then_some(Form { held, ..inner })
            }
            "macro_invocation" => {
                let name = field(node, "macro").map(|m| self.text(m));
                matches!(name, Some("vec" | "format")).then(|| named(By::Value))
            }
            "struct_expression" => Some(named(By::Value)),
            "type_cast_expression" => Some(Form::of(field(node, "type"))),
            "string_literal" | "raw_string_literal" => {
                let bytes = self.text(node).starts_with('b');
                let list = if bytes { List::Array } else { List::Named };
                let held = By::Shared;
                Some(Form { held, list })
            }
            "call_expression" => {
                let called = field(node, "function")?;
                let method = field(called, "field").map(|f| self.text(f));
                if called.kind() == "identifier" && self.macros.contains(&called.start_byte()) {
                    let made = matches!(self.text(called), "vec" | "format");
                    return made.then(|| named(By::Value));
                }
                match (called.kind(), method) {
                    ("field_expression", Some("clone")) => {
                        let inner = self.form(field(called, "value")?)?;
                        Some(Form {
                            held: By::Value,
                            ..inner
                        })
                    }
                    ("field_expression", Some("as_bytes" | "as_slice")) => Some(Form {
                        held: By::Shared,
                        list: List::Slice,
                    }),
                    ("field_expression", Some("as_str")) => Some(named(By::Shared)),
                    ("field_expression", Some("to_vec" | "collect" | "to_owned" | "to_string")) => {
                        Some(named(By::Value))
                    }
                    // `Vec::new()`, `Tape::with_length(3)`
                    ("scoped_identifier", _) => {
                        let last = field(called, "name").map(|n| self.text(n))?;
                        (last == "new" || last.starts_with("with_") || last.starts_with("from"))
                            .then(|| named(By::Value))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn local(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    /// A local whose type was open takes that of what it is given.
    pub fn learn(&mut self, node: Node, ty: &Ty) {
        if node.kind() != "identifier" {
            return;
        }
        let name = self.text(node);
        let scope = self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name));
        if let Some(local) = scope.filter(|l| l.func.is_none()) {
            local.ty = fill(local.ty.clone(), ty);
        }
    }

    fn children(&mut self, node: Node) {
        for child in kids(node) {
            self.go(child);
        }
    }

    fn site(&mut self, node: Node, name: &str, to: Vec<Id>, bound: Bound, kind: Use) {
        self.sites
            .push(site(node, self.from, name, to, bound, kind));
    }

    pub fn go(&mut self, node: Node) -> Ty {
        self.wanted(node, &Ty::Unknown)
    }

    fn part(&mut self, node: Node, name: &str) -> Ty {
        field(node, name).map_or(Ty::Unknown, |n| self.go(n))
    }

    /// With the type the place asks for: what a closure is handed, what `collect` makes.
    fn wanted(&mut self, node: Node, wanted: &Ty) -> Ty {
        if self.depth > MAX_DEPTH {
            return Ty::Unknown;
        }
        self.depth += 1;
        let ty = self.expression(node, wanted);
        self.depth -= 1;
        ty
    }

    pub fn arguments(&mut self, list: &[Node], wanted: &[Ty]) -> Vec<Ty> {
        let mut out = Vec::with_capacity(list.len());
        for (at, one) in list.iter().enumerate() {
            let ty = match wanted.get(at) {
                Some(wanted) => self.wanted(*one, wanted),
                None => self.go(*one),
            };
            out.push(ty);
        }
        out
    }

    fn block(&mut self, node: Node, wanted: &Ty) -> Ty {
        let outer = self.around.module;
        if let Some(own) = self.modules.get(&node.start_byte()) {
            self.around.module = self.rust.module(self.file, *own);
        }
        self.scopes.push(HashMap::new());
        let all = kids(node);
        // Functions written in a block are known in all of it.
        for one in all.iter().filter(|n| n.kind() == "function_item") {
            let def = self.funcs.get(&one.start_byte()).copied();
            let name = field(*one, "name").map(|n| self.text(n));
            if let (Some(name), Some(_), Some(scope)) = (name, def, self.scopes.last_mut()) {
                let ty = Ty::Unknown;
                let form = None;
                scope.insert(
                    name,
                    Local {
                        ty,
                        func: def,
                        form,
                    },
                );
            }
        }
        let mut last = Ty::Tuple(Vec::new());
        for (at, one) in all.iter().enumerate() {
            last = if at + 1 == all.len() {
                let ty = self.wanted(*one, wanted);
                // `if … {}` at the end of a block is a value though it is read as a statement.
                if self.text(*one).ends_with(';') {
                    Ty::Tuple(Vec::new())
                } else {
                    ty
                }
            } else {
                self.go(*one)
            };
        }
        self.scopes.pop();
        self.around.module = outer;
        last
    }

    fn function(&mut self, node: Node) {
        let def = self.funcs.get(&node.start_byte()).copied();
        let outer = (
            self.from,
            self.around.clone(),
            self.returns.clone(),
            std::mem::take(&mut self.scopes),
        );
        // Functions beside this one stay in reach, values do not.
        let beside = outer.3.iter().flatten().filter(|(_, l)| l.func.is_some());
        self.scopes = vec![beside.map(|(n, l)| (*n, l.clone())).collect()];
        self.from = def.or(self.from);
        if let Some(def) = def {
            // Of the function's own type parameters only the bounds are known here.
            self.around = self.rust.around((self.file, def), None);
        }
        if let Some(this) = self.around.this.clone() {
            self.bind("self", this);
            let itself = def.and_then(|def| self.rust.form_of_self((self.file, def)));
            if let Some(local) = self.scopes.last_mut().and_then(|s| s.get_mut("self")) {
                local.form = itself.filter(|_| {
                    let all = field(node, "parameters").map(kids).unwrap_or_default();
                    let first = all
                        .first()
                        .map_or("", |n| self.plain.get(n.byte_range()).unwrap_or(""));
                    matches!(first.trim_start_matches("mut "), "self")
                });
            }
        }
        for one in field(node, "parameters").map(kids).unwrap_or_default() {
            // `self: Pin<&mut Self>`
            let named = field(one, "pattern").is_some_and(|p| p.kind() == "self");
            if let Some(ty) = field(one, "type").filter(|_| named) {
                let ty = self.type_at(Some(ty));
                self.bind("self", ty);
            }
            if let Some(pattern) = field(one, "pattern").filter(|p| p.kind() != "self") {
                let ty = self.type_at(field(one, "type"));
                self.pattern(pattern, &ty);
                self.shape(pattern, Some(Form::of(field(one, "type"))));
            }
        }
        self.returns = self.type_at(field(node, "return_type"));
        if let Some(body) = field(node, "body") {
            let returns = self.returns.clone();
            self.block(body, &returns);
        }
        (self.from, self.around, self.returns, self.scopes) = outer;
    }

    fn pattern(&mut self, node: Node, ty: &Ty) {
        if self.depth > MAX_DEPTH {
            return;
        }
        self.depth += 1;
        self.bind_pattern(node, ty);
        self.depth -= 1;
    }

    fn bind_pattern(&mut self, node: Node, ty: &Ty) {
        match node.kind() {
            "identifier" => {
                let name = self.text(node);
                // `None`, a constant or a unit variant binds nothing.
                if !name.starts_with(char::is_uppercase) {
                    self.bind(name, ty.clone());
                }
            }
            "match_pattern" => {
                if let Some(inner) = node.named_child(0) {
                    self.pattern(inner, ty);
                }
                self.part(node, "condition");
            }
            "mut_pattern" | "ref_pattern" | "reference_pattern" | "or_pattern"
            | "captured_pattern" => {
                for one in kids(node) {
                    self.pattern(one, ty);
                }
            }
            "tuple_pattern" => {
                let all = kids(node);
                let rest = |n: &Node| n.kind() == "remaining_field_pattern";
                let gap = all.iter().position(rest);
                let ty = self.through(ty);
                let count = if let Ty::Tuple(t) = &ty { t.len() } else { 0 };
                for (at, one) in all.iter().enumerate() {
                    // Those after `..` count from the end.
                    let index = match gap {
                        Some(gap) if at > gap => (count + at).checked_sub(all.len()),
                        _ => Some(at),
                    };
                    let part = index.map_or(Ty::Unknown, |i| ty.arg(i));
                    self.pattern(*one, &part);
                }
            }
            "slice_pattern" => {
                let item = self.rust.item(ty);
                for one in kids(node) {
                    self.pattern(one, &item);
                }
            }
            "tuple_struct_pattern" => {
                let Some(name) = field(node, "type") else {
                    return;
                };
                let inner = kids(node).into_iter().filter(|n| *n != name);
                for (at, one) in inner.enumerate() {
                    let part = self.field_of(name, &at.to_string(), ty);
                    self.pattern(one, &part);
                }
            }
            "struct_pattern" => {
                let Some(name) = field(node, "type") else {
                    return;
                };
                for one in kids(node) {
                    let Some(own) = field(one, "name").filter(|_| one.kind() == "field_pattern")
                    else {
                        continue;
                    };
                    let own = self.text(own);
                    let part = self.field_of(name, own, ty);
                    match field(one, "pattern") {
                        Some(inner) => self.pattern(inner, &part),
                        None => self.bind(own, part),
                    }
                }
            }
            _ => {}
        }
    }

    /// `Box<(A, B)>` → `(A, B)`
    fn through(&self, ty: &Ty) -> Ty {
        let mut ty = ty;
        while let Ty::Ext(name, args) = ty {
            match args.first() {
                Some(held) if is_holder(name) => ty = held,
                _ => break,
            }
        }
        ty.clone()
    }

    /// The type of one field of the struct or variant a pattern names.
    fn field_of(&self, name: Node, own: &str, ty: &Ty) -> Ty {
        let ty = self.through(ty);
        let Written::Path(path, _) = written(name, self.source) else {
            return Ty::Unknown;
        };
        let of = |fields: &Fields, id: Id| {
            let args = match &ty {
                Ty::Own(same, args) if *same == id => args.as_slice(),
                _ => &[],
            };
            let found = fields.iter().find(|f| &*f.0 == own);
            found.map_or(Ty::Unknown, |(_, w)| {
                self.rust.resolve(w, &self.rust.inside(id, args), 0)
            })
        };
        match self.named(&path) {
            Found::Variant(id, at) => match self.rust.ty(id).map(|t| &t.shape) {
                Some(Shape::Enum(all)) => of(&all[at].1, id),
                _ => Ty::Unknown,
            },
            Found::Type(id) => match self.rust.ty(id).map(|t| &t.shape) {
                Some(Shape::Struct(fields)) => of(fields, id),
                Some(Shape::Alias(_)) => {
                    let real = self.resolve(&Written::Path(path, Vec::new()));
                    self.rust.field(&real, own)
                }
                _ => Ty::Unknown,
            },
            Found::Outside(_, name) => match &*name {
                "Some" | "Ok" | "Ready" | "Borrowed" | "Owned" => ty.arg(0),
                "Err" => ty.arg(1),
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// What a path stands for as a value, with `Self` put in.
    fn named(&self, path: &[Arc<str>]) -> Found {
        if path.first().is_none_or(|first| &**first != "Self") {
            return self.rust.find(self.around.module, path, Space::Value);
        }
        let Some(Ty::Own(id, _)) = &self.around.this else {
            return Found::Nothing;
        };
        match &path[1..] {
            [] => Found::Type(*id),
            [name] => match self.rust.variant(*id, name) {
                Found::Nothing => Found::Member(*id, name.clone()),
                found => found,
            },
            _ => Found::Nothing,
        }
    }

    /// Parameters of a known function as they are when called on `this`.
    fn expects(&self, id: Id, this: Option<&Ty>, method: bool) -> Vec<Ty> {
        let Some(func) = self.rust.func(id) else {
            return Vec::new();
        };
        let around = self.rust.around(id, this);
        let mut out = Vec::new();
        // `Type::method(value)` hands over `self` as well.
        if func.has_self && !method {
            out.push(around.this.clone().unwrap_or(Ty::Unknown));
        }
        let params = func.params.iter();
        out.extend(params.map(|p| self.rust.resolve(p, &around, 0)));
        out
    }

    fn returned(
        &self,
        id: Id,
        this: Option<&Ty>,
        explicit: &[Ty],
        args: &[Ty],
        method: bool,
    ) -> Ty {
        let Some(func) = self.rust.func(id) else {
            return Ty::Unknown;
        };
        let mut around = self.rust.around(id, this);
        let mut found = Names::new();
        for ((name, _), ty) in func.generics.iter().zip(explicit) {
            found.insert(name.clone(), ty.clone());
        }
        for (wanted, given) in self.expects(id, this, method).iter().zip(args) {
            unify(wanted, given, &mut found);
        }
        // `T: Trait` handed something unknown still has its bounds.
        for (name, ty) in found.into_iter().filter(|(_, ty)| ty.is_known()) {
            if let Some(known) = around.names.get_mut(&name) {
                *known = ty;
            }
        }
        self.rust.resolve(&func.result, &around, 0)
    }

    /// A path that stands for a value; a function that is handed over is noted.
    fn value(&mut self, node: Node) -> Ty {
        let name_node = field(node, "name").unwrap_or(node);
        let name = self.text(name_node);
        let mut found = Callee::Unknown;
        if matches!(node.kind(), "identifier" | "self") {
            if let Some(local) = self.local(name) {
                match local.func {
                    Some(def) => found = Callee::Funcs(vec![(self.file, def)], None),
                    None => return local.ty.clone(),
                }
            }
        }
        if matches!(found, Callee::Unknown) {
            found = self.callee(node, &[]);
        }
        match found {
            Callee::Funcs(ids, this) => {
                let (id, this) = (ids[0], this.as_ref());
                let params = self.expects(id, this, false);
                let result = self.returned(id, this, &[], &[], false);
                self.site(name_node, name, ids, Bound::Known, Use::Value);
                Ty::Fn(params, Box::new(result))
            }
            Callee::Makes(ty, true) | Callee::Value(ty) => ty,
            Callee::Makes(ty, false) => Ty::Fn(Vec::new(), Box::new(ty)),
            Callee::Outside(..) | Callee::Several(..) | Callee::Unknown => Ty::Unknown,
        }
    }

    /// A function or constant of a type.
    fn of_type(&self, this: Ty, name: &Arc<str>, args: &[Ty], of: Option<Id>) -> Callee {
        if !this.is_known() {
            return Callee::Unknown;
        }
        // `f64::to_bits(self)` inside the project's own `to_bits` for `f64` is the library's, not a call of itself.
        let itself = |ids: &[Id]| {
            matches!((ids, self.from), ([one], Some(def)) if *one == (self.file, def))
                && matches!(this, Ty::Ext(..))
        };
        match self.rust.on_type(&this, name, args, of, Some(&self.around)) {
            Some(Method::Known(ids, _)) if itself(&ids) => {}
            Some(Method::Known(ids, this)) => return Callee::Funcs(ids, Some(this)),
            Some(Method::Several(ids, this)) => return Callee::Several(ids, this),
            Some(Method::Unknown) => return Callee::Unknown,
            _ => {}
        }
        let constant = self.rust.assoc(&this, None, &format!("{name}:"), 0);
        if constant.is_known() {
            return Callee::Value(constant);
        }
        Callee::Outside(Some(this), name.clone())
    }

    fn callee(&self, node: Node, args: &[Ty]) -> Callee {
        match written(node, self.source) {
            Written::Path(path, given) => self.path_callee(path, given, args),
            Written::Assoc(this, of, name) => {
                let this = self.resolve(&this);
                match of.map(|t| self.resolve(&t)) {
                    Some(Ty::Own(id, _)) => match self.of_type(this, &name, args, Some(id)) {
                        found @ Callee::Funcs(..) => found,
                        found => match self.rust.trait_method(id, &name, 0) {
                            Some(method) => Callee::Funcs(vec![method], None),
                            None => found,
                        },
                    },
                    Some(Ty::Ext(..)) => Callee::Outside(Some(this), name),
                    _ => {
                        if let Ty::Own(id, _) = &this {
                            if let Found::Variant(..) = self.rust.variant(*id, &name) {
                                return Callee::Makes(this, false);
                            }
                        }
                        self.of_type(this, &name, args, None)
                    }
                }
            }
            _ => Callee::Unknown,
        }
    }

    fn path_callee(&self, path: Vec<Arc<str>>, given: Vec<Written>, args: &[Ty]) -> Callee {
        let rust = self.rust;
        let Some((name, before)) = path.split_last() else {
            return Callee::Unknown;
        };
        let holder = || self.resolve(&Written::Path(before.to_vec(), Vec::new()));
        let open = &*path[0] == "Self" || self.around.names.contains_key(&path[0]);
        if open && before.len() == 1 {
            return match self.named(&path) {
                Found::Variant(id, at) => self.makes(id, Some(at)),
                _ => self.of_type(holder(), name, args, None),
            };
        }
        match self.named(&path) {
            Found::Funcs(ids) => Callee::Funcs(ids, None),
            Found::Variant(id, at) => self.makes(id, Some(at)),
            Found::Type(id) if &*path[0] == "Self" => self.makes(id, None),
            Found::Type(id) => match self.resolve(&Written::Path(path.clone(), given)) {
                ty @ Ty::Own(..) => Callee::Makes(ty, self.is_unit(id)),
                _ => Callee::Unknown,
            },
            Found::Const(file, at) => {
                let (module, _, ty) = &rust.files[file as usize].consts[at as usize];
                let around = Around {
                    module: rust.module(file, *module),
                    ..Around::default()
                };
                Callee::Value(rust.resolve(ty, &around, 0))
            }
            Found::Member(id, name) => {
                // `Alias::new()` where the alias names type arguments.
                let this = match holder() {
                    this @ Ty::Own(..) => this,
                    _ => Ty::Own(id, Vec::new()),
                };
                self.of_type(this, &name, args, None)
            }
            Found::Outside(Some(of), name) => match holder() {
                this @ Ty::Ext(..) => self.of_type(this, &name, args, None),
                _ => Callee::Outside(Some(Ty::Ext(of, Vec::new())), name),
            },
            Found::Outside(None, name) => Callee::Outside(None, name),
            Found::Module(_) | Found::Nothing => Callee::Unknown,
        }
    }

    fn is_unit(&self, id: Id) -> bool {
        let shape = self.rust.ty(id).map(|t| &t.shape);
        matches!(shape, Some(Shape::Struct(all)) if all.is_empty())
    }

    fn makes(&self, id: Id, variant: Option<usize>) -> Callee {
        let args = match &self.around.this {
            Some(Ty::Own(same, args)) if *same == id => args.clone(),
            _ => Vec::new(),
        };
        let unit = match (self.rust.ty(id).map(|t| &t.shape), variant) {
            (Some(Shape::Enum(all)), Some(at)) => all[at].1.is_empty(),
            _ => self.is_unit(id),
        };
        Callee::Makes(Ty::Own(id, args), unit)
    }

    fn closure(&mut self, node: Node, wanted: &Ty) -> Ty {
        let given = match function_of(wanted) {
            Some(Ty::Fn(params, _)) => params.clone(),
            _ => Vec::new(),
        };
        self.scopes.push(HashMap::new());
        let mut params = Vec::new();
        let list = field(node, "parameters").map(kids).unwrap_or_default();
        for (at, one) in list.into_iter().enumerate() {
            let mut ty = given.get(at).cloned().unwrap_or(Ty::Unknown);
            let mut pattern = one;
            if one.kind() == "parameter" {
                ty = self.type_at(field(one, "type"));
                pattern = field(one, "pattern").unwrap_or(one);
            }
            self.pattern(pattern, &ty);
            params.push(ty);
        }
        let outer = std::mem::replace(&mut self.returns, Ty::Unknown);
        let body = self.part(node, "body");
        self.returns = outer;
        self.scopes.pop();
        let own = self.type_at(field(node, "return_type"));
        Ty::Fn(params, Box::new(own.or(|| body)))
    }

    fn scoped<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(HashMap::new());
        let out = work(self);
        self.scopes.pop();
        out
    }

    fn item(&mut self, node: Node) {
        let outer = self.around.clone();
        let start = node.start_byte();
        match node.kind() {
            "mod_item" => {
                if let Some(local) = self.modules.get(&start) {
                    self.around = Around {
                        module: self.rust.module(self.file, *local),
                        ..Around::default()
                    };
                }
            }
            kind => {
                if let Some(at) = self.impls.get(&start).copied() {
                    self.around = if kind == "impl_item" {
                        self.rust.around_impl((self.file, at), None)
                    } else {
                        let ty = &self.rust.files[self.file as usize].types[at as usize];
                        self.rust.inside((self.file, ty.def), &[])
                    };
                }
            }
        }
        if let Some(body) = field(node, "body") {
            self.children(body);
        }
        self.around = outer;
    }

    fn expression(&mut self, node: Node, wanted: &Ty) -> Ty {
        match node.kind() {
            "function_item" => {
                self.function(node);
                Ty::Unknown
            }
            "mod_item" | "impl_item" | "trait_item" => {
                self.item(node);
                Ty::Unknown
            }
            "const_item" | "static_item" => {
                let ty = self.type_at(field(node, "type"));
                if let Some(value) = field(node, "value") {
                    self.wanted(value, &ty);
                }
                if let Some(name) = field(node, "name").filter(|_| self.from.is_some()) {
                    self.bind(self.text(name), ty);
                }
                Ty::Unknown
            }
            "string_literal" | "raw_string_literal" => ext("str"),
            "char_literal" => ext("char"),
            "boolean_literal" => ext("bool"),
            "integer_literal" => ext(number(self.text(node))),
            "float_literal" => ext("f64"),
            "unit_expression" => Ty::Tuple(Vec::new()),
            "scoped_identifier" => {
                let ty = self.value(node);
                let name = self.text(field(node, "name").unwrap_or(node));
                let same = matches!(
                    name,
                    "as_ref" | "as_mut" | "clone" | "to_owned" | "borrow" | "deref"
                );
                // `.map(AsRef::as_ref)`
                match function_of(wanted) {
                    Some(Ty::Fn(params, _)) if same && !ty.is_known() && params.len() == 1 => {
                        let held = match name {
                            "clone" | "to_owned" => params[0].clone(),
                            _ => self.through(&params[0]),
                        };
                        Ty::Fn(params.clone(), Box::new(held))
                    }
                    _ => ty,
                }
            }
            "identifier" | "self" => self.value(node),
            "generic_function" => {
                let inner = field(node, "function");
                if inner.is_some_and(|n| self.text(n) == "None") {
                    let of = field(node, "type_arguments").and_then(|a| a.named_child(0));
                    return Ty::ext("Option", vec![self.type_at(of)]);
                }
                inner.map_or(Ty::Unknown, |n| self.value(n))
            }
            "block" => self.block(node, wanted),
            // `name!(…);` The value is not used, so only what it is given counts.
            "expression_statement" if self.is_macro(node) => {
                let call = node.named_child(0);
                let list = call.and_then(|c| field(c, "arguments")).map(kids);
                self.arguments(&list.unwrap_or_default(), &[]);
                Ty::Unknown
            }
            "unsafe_block"
            | "async_block"
            | "const_block"
            | "gen_block"
            | "try_block"
            | "parenthesized_expression"
            | "expression_statement" => {
                let inner = kids(node).into_iter().rfind(|n| n.kind() != "label");
                inner.map_or(Ty::Unknown, |n| self.wanted(n, wanted))
            }
            "let_declaration" => {
                let own = self.type_at(field(node, "type"));
                let value = field(node, "value");
                let found = value.map_or(Ty::Unknown, |v| self.wanted(v, &own));
                self.part(node, "alternative");
                if let Some(pattern) = field(node, "pattern") {
                    // `Vec<_>` says less than what is on the right.
                    self.pattern(pattern, &fill(own, &found));
                    let form = match field(node, "type") {
                        Some(ty) => Some(Form::of(Some(ty))),
                        None => value.and_then(|v| self.form(v)),
                    };
                    self.shape(pattern, form);
                }
                Ty::Unknown
            }
            "let_condition" => {
                let ty = self.part(node, "value");
                if let Some(pattern) = field(node, "pattern") {
                    self.pattern(pattern, &ty);
                }
                ext("bool")
            }
            "if_expression" => {
                let yes = self.scoped(|walk| {
                    walk.part(node, "condition");
                    let yes = field(node, "consequence");
                    yes.map_or(Ty::Unknown, |n| walk.wanted(n, wanted))
                });
                let other = field(node, "alternative").and_then(|a| kids(a).first().copied());
                let no = other.map_or(Ty::Unknown, |n| self.wanted(n, wanted));
                better(yes, no)
            }
            "while_expression" => self.scoped(|walk| {
                walk.part(node, "condition");
                walk.part(node, "body");
                Ty::Tuple(Vec::new())
            }),
            "for_expression" => {
                let value = self.part(node, "value");
                let item = self.rust.item(&value);
                self.scoped(|walk| {
                    if let Some(pattern) = field(node, "pattern") {
                        walk.pattern(pattern, &item);
                    }
                    walk.part(node, "body");
                });
                Ty::Tuple(Vec::new())
            }
            "match_expression" => {
                let value = self.part(node, "value");
                let mut out = Ty::Unknown;
                for arm in field(node, "body").map(kids).unwrap_or_default() {
                    let ty = self.scoped(|walk| {
                        if let Some(pattern) = field(arm, "pattern") {
                            walk.pattern(pattern, &value);
                        }
                        let own = field(arm, "value");
                        own.map_or(Ty::Unknown, |v| walk.wanted(v, wanted))
                    });
                    out = better(out, ty);
                }
                out
            }
            "closure_expression" => self.closure(node, wanted),
            "call_expression" => self.call(node, wanted),
            "field_expression" => {
                let value = self.part(node, "value");
                let name = field(node, "field").map(|f| self.text(f));
                name.map_or(Ty::Unknown, |n| self.rust.field(&value, n))
            }
            "try_expression" => {
                let ty = node.named_child(0).map_or(Ty::Unknown, |n| self.go(n));
                match &ty {
                    // Also `io::Result<T>` and other aliases of libraries.
                    Ty::Ext(name, _) if name.ends_with("Result") || &**name == "Option" => {
                        ty.arg(0)
                    }
                    _ => Ty::Unknown,
                }
            }
            "await_expression" => {
                let ty = node.named_child(0).map_or(Ty::Unknown, |n| self.go(n));
                self.rust.awaited(ty)
            }
            "reference_expression" => {
                let value = field(node, "value");
                value.map_or(Ty::Unknown, |v| self.wanted(v, wanted))
            }
            "unary_expression" => {
                let ty = kids(node).first().map_or(Ty::Unknown, |n| self.go(*n));
                match self.text(node).starts_with('*') {
                    true => self.rust.deref(&ty).unwrap_or(ty),
                    false => ty,
                }
            }
            "binary_expression" => {
                let left = self.part(node, "left");
                self.part(node, "right");
                match field(node, "operator").map(|o| self.text(o)) {
                    Some("==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||") => ext("bool"),
                    // An own type's operator can make anything.
                    _ if matches!(left, Ty::Ext(..)) => left,
                    _ => Ty::Unknown,
                }
            }
            "type_cast_expression" => {
                self.part(node, "value");
                self.type_at(field(node, "type"))
            }
            "index_expression" => self.index(node),
            "tuple_expression" => {
                let all = kids(node).into_iter();
                Ty::Tuple(all.map(|n| self.go(n)).collect())
            }
            "array_expression" | "range_expression" => {
                let mut item = Ty::Unknown;
                let each = match wanted {
                    Ty::Ext(name, _) if is_list(name) => wanted.arg(0),
                    _ => Ty::Unknown,
                };
                for one in kids(node) {
                    let ty = self.wanted(one, &each);
                    item = item.or(|| ty);
                }
                let kind = match node.kind() {
                    "array_expression" => "Vec",
                    _ => range(self.text(node), node, self.source),
                };
                Ty::ext(kind, vec![item])
            }
            "struct_expression" => self.literal(node),
            "macro_invocation" => {
                let name = field(node, "macro").map(|n| self.text(n));
                let given = kids(node).into_iter().find(|n| n.kind() == "token_tree");
                match name.zip(given) {
                    Some((name, given)) => self.expanded(name, given, wanted),
                    None => Ty::Unknown,
                }
            }
            "assignment_expression" => {
                let left = field(node, "left");
                let ty = left.map_or(Ty::Unknown, |n| self.go(n));
                if let Some((left, right)) = left.zip(field(node, "right")) {
                    let given = self.wanted(right, &ty);
                    self.learn(left, &given);
                }
                Ty::Tuple(Vec::new())
            }
            "return_expression" => {
                let returns = self.returns.clone();
                if let Some(value) = kids(node).first() {
                    self.wanted(*value, &returns);
                }
                Ty::Unknown
            }
            // Nothing in these is a call that can be followed.
            "attribute_item"
            | "inner_attribute_item"
            | "use_declaration"
            | "macro_definition"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "token_tree"
            | "visibility_modifier"
            | "label"
            | "lifetime"
            | "type_arguments"
            | "extern_crate_declaration"
            | "field_identifier"
            | "type_identifier" => Ty::Unknown,
            kind if kind.ends_with("_type") => Ty::Unknown,
            _ => {
                self.children(node);
                Ty::Unknown
            }
        }
    }

    fn is_macro(&self, statement: Node) -> bool {
        self.text(statement).ends_with(';')
            && statement.named_child(0).is_some_and(|n| match n.kind() {
                "macro_invocation" => true,
                "call_expression" => field(n, "function").is_some_and(|f| {
                    f.kind() != "field_expression" && self.macros.contains(&f.start_byte())
                }),
                _ => false,
            })
    }

    fn index(&mut self, node: Node) -> Ty {
        let all = kids(node);
        let value = all.first().map_or(Ty::Unknown, |n| self.go(*n));
        if let Some(index) = all.get(1) {
            self.go(*index);
            if index.kind() == "range_expression" {
                return value;
            }
        }
        let held = self.through(&value);
        match &held {
            Ty::Ext(name, _) if is_map(name) => held.arg(1),
            Ty::Ext(name, _) if is_list(name) => held.arg(0),
            Ty::Own(..) => self.rust.assoc(&held, None, "Output", 0),
            _ => Ty::Unknown,
        }
    }

    fn literal(&mut self, node: Node) -> Ty {
        let name = field(node, "name").map(|n| written(n, self.source));
        let ty = match name {
            Some(Written::Path(path, args)) => match self.named(&path) {
                Found::Variant(id, _) => match self.makes(id, None) {
                    Callee::Makes(ty, _) => ty,
                    _ => Ty::Unknown,
                },
                _ => self.resolve(&Written::Path(path, args)),
            },
            _ => Ty::Unknown,
        };
        for one in field(node, "body").map(kids).unwrap_or_default() {
            match one.kind() {
                "field_initializer" => {
                    let own = field(one, "field").map(|f| self.text(f));
                    let wanted = own.map_or(Ty::Unknown, |f| self.rust.field(&ty, f));
                    if let Some(value) = field(one, "value") {
                        self.wanted(value, &wanted);
                    }
                }
                "shorthand_field_initializer" => {}
                _ => self.children(one),
            }
        }
        ty
    }

    fn call(&mut self, node: Node, wanted: &Ty) -> Ty {
        let Some(mut callee) = field(node, "function") else {
            return Ty::Unknown;
        };
        let mut list = field(node, "arguments").map(kids).unwrap_or_default();
        list.retain(|n| n.kind() != "attribute_item");
        // `name!(…).method()` starts where the name does.
        let named = callee.kind() != "field_expression";
        if named && self.macros.contains(&callee.start_byte()) {
            return self.called_macro(node, callee, &list, wanted);
        }
        let mut explicit = Vec::new();
        if callee.kind() == "generic_function" {
            for one in field(callee, "type_arguments")
                .map(kids)
                .unwrap_or_default()
            {
                if one.kind() != "lifetime" {
                    explicit.push(self.type_at(Some(one)));
                }
            }
            callee = field(callee, "function").unwrap_or(callee);
        }
        match callee.kind() {
            "field_expression" => self.method_call(callee, &list, &explicit, wanted),
            "identifier" | "scoped_identifier" | "self" => {
                self.path_call(callee, &list, &explicit, wanted)
            }
            _ => {
                let ty = self.go(callee);
                self.apply(&ty, &list)
            }
        }
    }

    /// Calls a value: a closure, or a field that holds a function.
    fn apply(&mut self, ty: &Ty, list: &[Node]) -> Ty {
        let held = self.through(ty);
        match function_of(&held) {
            Some(Ty::Fn(params, result)) => {
                self.arguments(list, params);
                (**result).clone()
            }
            _ => {
                self.arguments(list, &[]);
                Ty::Unknown
            }
        }
    }

    /// The type of a macro's value, from what the macro stands for. What it calls is written elsewhere and not noted.
    fn expanded(&mut self, name: &str, given: Node, wanted: &Ty) -> Ty {
        let name = name.rsplit("::").next().unwrap_or(name).trim();
        if self.left == 0 || self.depth > MAX_NESTED {
            return Ty::Unknown;
        }
        let Some((definition, home)) = self.rust.a_macro(self.around.module, name) else {
            return Ty::Unknown;
        };
        self.left -= 1;
        let given = self.plain.get(given.byte_range()).unwrap_or_default();
        let Some(text) = expand::expand(definition, given, &home) else {
            return Ty::Unknown;
        };
        let plain = format!("fn _of() {{{text}}}");
        let Some(first) = tree(&plain) else {
            return Ty::Unknown;
        };
        let opened = macros::open(&plain, first.root_node());
        let (source, names) = opened.unwrap_or_else(|| (plain.clone(), HashSet::new()));
        let Some(tree) = tree(&source) else {
            return Ty::Unknown;
        };
        let body = tree.root_node().named_child(0);
        let Some(body) = body.and_then(|f| field(f, "body")) else {
            return Ty::Unknown;
        };
        let mut inner = Walk {
            rust: self.rust,
            file: self.file,
            source: &source,
            plain: &plain,
            left: self.left,
            macros: names,
            funcs: HashMap::new(),
            modules: HashMap::new(),
            impls: HashMap::new(),
            scopes: self.scopes.clone(),
            sites: Vec::new(),
            from: self.from,
            around: self.around.clone(),
            returns: self.returns.clone(),
            depth: self.depth + 1,
        };
        let ty = inner.block(body, wanted);
        self.left = inner.left;
        ty
    }

    fn called_macro(&mut self, node: Node, callee: Node, list: &[Node], wanted: &Ty) -> Ty {
        let name = self.text(callee).rsplit("::").next().unwrap_or_default();
        let types = self.arguments(list, &[]);
        if let Some(given) = field(node, "arguments") {
            let ty = self.expanded(name, given, wanted);
            if ty.is_known() {
                return ty;
            }
        }
        match name {
            "format" => ext("String"),
            "matches" => ext("bool"),
            "dbg" => types.into_iter().next().unwrap_or(Ty::Unknown),
            "write" | "writeln" => Ty::ext("Result", vec![Ty::Tuple(Vec::new())]),
            _ => Ty::Unknown,
        }
    }

    /// Of impls of one trait for several types, the one whose first parameter is written like the argument.
    fn by_form(&self, ids: Vec<Id>, list: &[Node], method: bool) -> Option<Id> {
        let mut same = ids.into_iter().filter(|id| {
            let func = self.rust.func(*id);
            let at = usize::from(!method && func.is_some_and(|f| f.has_self));
            let Some((value, func)) = list.get(at).zip(func) else {
                return false;
            };
            match self.form(*value) {
                Some(form) => func.first == form,
                // `value.as_ref()` is a reference, to whatever it is.
                None => {
                    let called = field(*value, "function").and_then(|f| field(f, "field"));
                    called.is_some_and(|n| self.text(n) == "as_ref")
                        && func.first.held == By::Shared
                }
            }
        });
        same.next().filter(|_| same.next().is_none())
    }

    /// The method of a trait that belongs to the value it is handed: `Shape::area(&square)`.
    fn of_value(&self, list: &[Node], types: &[Ty], name: &str, of: Id) -> Option<(Vec<Id>, Ty)> {
        let (value, ty) = (list.first()?, types.first()?);
        let plain = match ty {
            Ty::Own(id, _) => !self.rust.is_trait(*id),
            ty => matches!(ty, Ty::Ext(..) | Ty::Tuple(_)),
        };
        if !plain {
            return None;
        }
        let found = self
            .rust
            .on_type(ty, name, types, Some(of), Some(&self.around))?;
        let Method::Known(mut ids, this) = found else {
            return None;
        };
        if ids.len() > 1 {
            // `&self` of the method takes up the `&` of the value.
            let form = self.form(*value).map(|form| match value.kind() {
                "reference_expression" | "type_cast_expression" => Form {
                    held: By::Value,
                    ..form
                },
                _ => form,
            });
            ids = self.rust.reached(ids, form?);
        }
        Some((ids, this))
    }

    fn path_call(&mut self, callee: Node, list: &[Node], explicit: &[Ty], wanted: &Ty) -> Ty {
        let name_node = field(callee, "name").unwrap_or(callee);
        let name = self.text(name_node);
        let local = self.local(name).filter(|_| callee.kind() == "identifier");
        let mut found = match local {
            Some(Local {
                func: Some(def), ..
            }) => Callee::Funcs(vec![(self.file, *def)], None),
            Some(Local { ty, .. }) => {
                let ty = ty.clone();
                return self.apply(&ty, list);
            }
            None => self.callee(callee, &[]),
        };
        // Arguments tell impls of `From` apart, so they come first where that is needed.
        let mut args = None;
        if matches!(found, Callee::Unknown | Callee::Several(..)) {
            let types = self.arguments(list, &[]);
            found = self.callee(callee, &types);
            args = Some(types);
        }
        if let Callee::Several(ids, this) = found {
            found = match self.by_form(ids, list, false) {
                Some(one) => Callee::Funcs(vec![one], Some(this)),
                None => Callee::Unknown,
            };
        }
        // `Trait::method(&value)`: the value says whose method it is.
        if let Callee::Funcs(ids, Some(Ty::Own(of, _))) = &found {
            let has_self = self.rust.func(ids[0]).is_some_and(|f| f.has_self);
            if has_self && self.rust.is_trait(*of) && self.around.names.is_empty() {
                let of = *of;
                let types = args.take().unwrap_or_else(|| self.arguments(list, &[]));
                if let Some((ids, this)) = self.of_value(list, &types, name, of) {
                    found = Callee::Funcs(ids, Some(this));
                }
                args = Some(types);
            }
        }
        match found {
            Callee::Funcs(mut ids, mut this) => {
                // `<&[T]>::read(tape)`
                let on = field(callee, "path").filter(|p| p.kind() == "bracketed_type");
                if let Some(on) = on.and_then(|p| p.named_child(0)).filter(|_| ids.len() > 1) {
                    ids = self.rust.reached(ids, Form::of(Some(on)));
                }
                let first = ids[0];
                self.site(name_node, name, ids, Bound::Known, Use::Call);
                let args = args.unwrap_or_else(|| {
                    let expects = self.expects(first, this.as_ref(), false);
                    self.arguments(list, &expects)
                });
                // `Trait::method(&value)`: the value says what `Self` is.
                let has_self = self.rust.func(first).is_some_and(|f| f.has_self);
                if let (Some(Ty::Own(id, _)), Some(given)) = (&this, args.first()) {
                    if has_self && self.rust.is_trait(*id) && given.is_known() {
                        this = Some(given.clone());
                    }
                }
                let ty = self.returned(first, this.as_ref(), explicit, &args, false);
                fill(ty, wanted)
            }
            Callee::Makes(ty, _) => {
                let args = args.unwrap_or_else(|| {
                    let expects = self.held(name, &ty);
                    self.arguments(list, &expects)
                });
                self.made(name, ty, &args)
            }
            Callee::Value(ty) => {
                if args.is_some() {
                    return Ty::Unknown;
                }
                self.apply(&ty, list)
            }
            Callee::Outside(holder, name) => {
                // `ser::SerializeSeq::end(self)`
                if let Some(Ty::Ext(of, _)) = holder.as_ref().filter(|_| !list.is_empty()) {
                    let types = args.take().unwrap_or_else(|| self.arguments(list, &[]));
                    let this = types.first().map_or(Ty::Unknown, |t| self.through(t));
                    if let Some(id) = self.rust.of_library(&this, of, &name) {
                        self.site(name_node, &name, vec![id], Bound::Known, Use::Call);
                        return self.returned(id, Some(&this), explicit, &types, false);
                    }
                    args = Some(types);
                }
                self.site(name_node, &name, Vec::new(), Bound::External, Use::Call);
                let expects = match (&holder, &*name) {
                    (None, "Some" | "Ok") => vec![wanted.arg(0)],
                    (None, "Err") => vec![wanted.arg(1)],
                    _ => Vec::new(),
                };
                let args = args.unwrap_or_else(|| self.arguments(list, &expects));
                self.rust.outside(holder.as_ref(), &name, &args, wanted)
            }
            Callee::Several(..) | Callee::Unknown => {
                self.site(name_node, name, Vec::new(), Bound::Unknown, Use::Call);
                // Whichever `impl From<…>` it is, `Type::from` makes a `Type`.
                match field(callee, "path").filter(|_| name == "from") {
                    Some(of) => self.type_at(Some(of)),
                    None => Ty::Unknown,
                }
            }
        }
    }

    /// The fields of a tuple struct or variant.
    fn fields_of(&self, name: &str, id: Id) -> Option<&'a Fields> {
        match &self.rust.ty(id)?.shape {
            Shape::Struct(fields) => Some(fields),
            Shape::Enum(all) => all.iter().find(|v| &*v.0 == name).map(|v| &v.1),
            _ => None,
        }
    }

    /// The types of the fields: what the arguments of `Wrapper(value)` have to be.
    fn held(&self, name: &str, ty: &Ty) -> Vec<Ty> {
        let Ty::Own(id, given) = ty else {
            return Vec::new();
        };
        let around = self.rust.inside(*id, given);
        let fields = self.fields_of(name, *id).into_iter().flatten();
        let types = fields.map(|(_, one)| self.rust.resolve(one, &around, 0));
        types.collect()
    }

    /// `Wrapper(value)`: the arguments say what the type parameters are.
    fn made(&self, name: &str, ty: Ty, args: &[Ty]) -> Ty {
        let Ty::Own(id, given) = &ty else {
            return ty;
        };
        let Some(own) = self.rust.ty(*id).filter(|t| !t.generics.is_empty()) else {
            return ty;
        };
        let fields = self.fields_of(name, *id);
        let Some(fields) = fields.filter(|_| !given.iter().any(Ty::is_known)) else {
            return ty;
        };
        let around = self.rust.inside(*id, &[]);
        let mut found = Names::new();
        for ((_, wanted), given) in fields.iter().zip(args) {
            unify(&self.rust.resolve(wanted, &around, 0), given, &mut found);
        }
        let all = own.generics.iter();
        let all = all.map(|(n, _)| found.get(n).cloned().unwrap_or(Ty::Unknown));
        Ty::Own(*id, all.collect())
    }

    fn written_behind(
        &self,
        found: &Method,
        ty: &Ty,
        name: &str,
        list: &[Node],
        explicit: &[Ty],
        wanted: &Ty,
    ) -> Option<(Vec<Id>, Ty)> {
        if !list.is_empty() || matches!(found, Method::Known(..)) {
            return None;
        }
        match (name, found) {
            ("to_string", Method::Outside(_)) => {
                let shown = |on: &Ty| self.rust.of_library(on, "Display", "fmt");
                let shown = self.rust.through(ty, shown)?;
                Some((vec![shown], ext("String")))
            }
            // `text.parse::<Kind>()`
            ("parse", Method::Outside(Ty::Ext(of, _))) if matches!(&**of, "str" | "String") => {
                let made = explicit.first().unwrap_or(&Ty::Unknown);
                let made = made.clone().or(|| wanted.arg(0));
                let read = self.rust.of_library(&made, "FromStr", "from_str")?;
                let bad = self.rust.assoc(&made, None, "Err", 0);
                Some((vec![read], Ty::ext("Result", vec![made, bad])))
            }
            ("into", _) if matches!(wanted, Ty::Own(..)) => {
                let given = [ty.clone()];
                let from = &self.around;
                match self
                    .rust
                    .on_type(wanted, "from", &given, None, Some(from))?
                {
                    Method::Known(ids, on) => Some((ids, on)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn method_call(&mut self, callee: Node, list: &[Node], explicit: &[Ty], wanted: &Ty) -> Ty {
        let (Some(value), Some(name_node)) = (field(callee, "value"), field(callee, "field"))
        else {
            return Ty::Unknown;
        };
        let ty = self.go(value);
        let name = self.text(name_node);
        let mut found = self.rust.method(&ty, name, &[], &self.around);
        let mut args = None;
        if matches!(found, Method::Unknown | Method::Several(..)) {
            let types = self.arguments(list, &[]);
            found = self.rust.method(&ty, name, &types, &self.around);
            args = Some(types);
        }
        if let Method::Several(ids, on) = found {
            found = match self.by_form(ids, list, true) {
                Some(one) => Method::Known(vec![one], on),
                None => Method::Unknown,
            };
        }
        // Methods that the standard library writes with one of the project: `into` calls `From::from`, `to_string` calls
        // `Display::fmt`.
        if let Some((ids, made)) = self.written_behind(&found, &ty, name, list, explicit, wanted) {
            self.site(name_node, name, ids, Bound::Known, Use::Call);
            return made;
        }
        match found {
            Method::Known(mut ids, on) => {
                if ids.len() > 1 {
                    if let Some(form) = self.form(value) {
                        ids = self.rust.reached(ids, form);
                    }
                }
                let first = ids[0];
                self.site(name_node, name, ids, Bound::Known, Use::Call);
                let args = args.unwrap_or_else(|| {
                    let expects = self.expects(first, Some(&on), true);
                    self.arguments(list, &expects)
                });
                let ty = self.returned(first, Some(&on), explicit, &args, true);
                fill(ty, wanted)
            }
            Method::Outside(on) => {
                // A `String` stays one, though the method was looked for on `str` as well.
                let on = if matches!(ty, Ty::Ext(..)) && self.through(&ty) == ty {
                    ty
                } else {
                    on
                };
                self.site(name_node, name, Vec::new(), Bound::External, Use::Call);
                self.library_method(&Asked {
                    value,
                    on: &on,
                    name,
                    list,
                    explicit,
                    wanted,
                })
            }
            Method::Several(..) | Method::Unknown => {
                self.site(name_node, name, Vec::new(), Bound::Unknown, Use::Call);
                Ty::Unknown
            }
        }
    }
}
