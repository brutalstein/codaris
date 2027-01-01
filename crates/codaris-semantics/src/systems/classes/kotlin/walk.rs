//! Binds the calls inside a Kotlin file.

use super::super::super::{
    arc, field, kids, line, text, Bound, Id, Names, Site, Ty, Use, Written, MAX_DEPTH,
};
use super::super::{is_outside, library as jvm, missing, outside, At, Classes, Methods, Named};
use super::read::{
    bare, child, has_token, is_type, number, operator, params, same_on_jvm, written, Reader,
};
use super::{library, LAMBDA, LAST};
use std::collections::HashMap;
use tree_sitter::Node;

/// What `this` can be: a class around, the receiver of an extension, that of a block.
struct Receiver<'a> {
    ty: Ty,
    /// `this@Order`
    label: &'a str,
}

pub(super) struct Walk<'a, const SHARP: bool> {
    all: &'a Classes<SHARP>,
    file: u32,
    source: &'a str,
    reader: &'a Reader<'a>,
    pub sites: Vec<Site>,
    from: Option<u32>,
    inside: Option<Id>,
    names: Names,
    scopes: Vec<HashMap<&'a str, Ty>>,
    /// What a check has shown of a name or a property: `order.item is Book`.
    shown: HashMap<&'a str, Ty>,
    receivers: Vec<Receiver<'a>>,
    /// Functions written inside others, innermost last.
    near: Vec<(&'a str, u32)>,
    /// Within `object : Shelf() { … }`, whose values are worked out where it stands.
    in_place: bool,
    depth: u32,
}

struct Given<'t> {
    nodes: Vec<Node<'t>>,
    types: Vec<Ty>,
    /// The same, with numbers that are written out told apart.
    marked: Vec<Ty>,
    names: Vec<Option<&'t str>>,
}

fn basic(name: &str) -> Ty {
    Ty::ext(name, Vec::new())
}

/// The function written in place that an argument is, without what stands around it.
fn lambda_of(node: Node) -> Option<Node> {
    match node.kind() {
        "lambda_literal" => Some(node),
        "annotated_lambda" => child(node, "lambda_literal"),
        "labeled_expression" | "parenthesized_expression" => {
            lambda_of(kids(node).into_iter().next_back()?)
        }
        _ => None,
    }
}

/// `find<Order>(id)`, which reads like `find < Order > (id)`: what is called, and the type.
pub(super) fn compared_call<'t>(node: Node<'t>, source: &str) -> Option<(Node<'t>, Written)> {
    let (left, right) = (field(node, "left")?, field(node, "right")?);
    if operator(node, source) != ">"
        || !matches!(
            right.kind(),
            "parenthesized_expression" | "lambda_literal" | "annotated_lambda"
        )
        || left.kind() != "binary_expression"
    {
        return None;
    }
    let (called, of) = (field(left, "left")?, field(left, "right")?);
    // `a<B>(c)` and `a<B> { … }`, all in one piece.
    let gap = usize::from(right.kind() != "parenthesized_expression");
    let close = operator(left, source) == "<"
        && called.end_byte() + 1 == of.start_byte()
        && (1..=1 + gap).contains(&right.start_byte().saturating_sub(of.end_byte()));
    let named = matches!(called.kind(), "identifier" | "navigation_expression")
        && matches!(of.kind(), "identifier" | "navigation_expression");
    let of = || match of.kind() {
        "identifier" => same_on_jvm(bare(text(of, source)), Vec::new()),
        _ => Written::Path(text(of, source).split('.').map(arc).collect(), Vec::new()),
    };
    (close && named).then(|| (called, of()))
}

/// Does a branch leave, so that what follows it holds only for the others?
fn leaves(node: Node, source: &str) -> bool {
    match node.kind() {
        "return_expression"
        | "throw_expression"
        | "jump_expression"
        | "break_expression"
        | "continue_expression" => true,
        "labeled_expression" => {
            let words = text(node, source);
            words.starts_with("break@") || words.starts_with("continue@")
        }
        "identifier" => matches!(text(node, source), "break" | "continue"),
        "call_expression" => {
            let name = kids(node).into_iter().next();
            name.is_some_and(|n| matches!(text(n, source), "error" | "TODO"))
        }
        "block" => kids(node)
            .into_iter()
            .next_back()
            .is_some_and(|n| leaves(n, source)),
        "if_expression" => {
            let parts = kids(node);
            parts.len() == 3 && parts[1..].iter().all(|n| leaves(*n, source))
        }
        _ => false,
    }
}

impl<'a, const SHARP: bool> Walk<'a, SHARP> {
    pub fn new(
        all: &'a Classes<SHARP>,
        file: u32,
        source: &'a str,
        reader: &'a Reader<'a>,
    ) -> Self {
        Walk {
            all,
            file,
            source,
            reader,
            sites: Vec::new(),
            from: None,
            inside: None,
            names: Names::new(),
            scopes: vec![HashMap::new()],
            shown: HashMap::new(),
            receivers: Vec::new(),
            near: Vec::new(),
            in_place: false,
            depth: 0,
        }
    }

    fn text(&self, node: Node) -> &'a str {
        bare(text(node, self.source))
    }

    fn at(&self) -> At {
        At {
            file: self.file,
            inside: self.inside,
        }
    }

    fn resolve(&self, written: &Written) -> Ty {
        self.all.resolve(written, self.at(), &self.names, 0)
    }

    fn type_of(&self, node: Node) -> Ty {
        self.resolve(&written(node, self.source))
    }

    fn bind(&mut self, name: &'a str, ty: Ty) {
        self.shown.remove(name);
        if name != "_" {
            if let Some(scope) = self.scopes.last_mut() {
                scope.insert(name, ty);
            }
        }
    }

    fn local(&self, name: &str) -> Option<&Ty> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn scoped<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(HashMap::new());
        let near = self.near.len();
        let out = run(self);
        self.near.truncate(near);
        self.scopes.pop();
        out
    }

    fn site(&mut self, node: Node, mut to: Vec<Id>, mut bound: Bound, kind: Use) {
        // Among more than a few nothing is known but the name.
        if to.len() > super::super::choose::MAX_LEFT {
            to.clear();
            bound = Bound::Unknown;
        }
        self.sites.push(Site {
            line: line(node),
            from: self.from,
            name: arc(self.text(node)),
            to,
            bound,
            kind,
        });
    }

    pub fn file(&mut self, root: Node<'a>) {
        if let Some(at) = self.reader.facade {
            let def = self.reader.decl.types[at as usize].def;
            self.inside = Some((self.file, def));
        }
        for node in kids(root) {
            self.go(node);
        }
    }

    // ---- declarations

    fn within_type(&mut self, node: Node<'a>, label: &'a str, run: impl FnOnce(&mut Self)) {
        let Some(def) = self.reader.types.get(&node.start_byte()).copied() else {
            return;
        };
        let id = (self.file, def);
        let (this, names) = self.all.this(id);
        let before = (
            self.inside.replace(id),
            std::mem::replace(&mut self.names, names),
            self.from.replace(def),
        );
        self.receivers.push(Receiver { ty: this, label });
        self.scoped(run);
        self.receivers.pop();
        (self.inside, self.names, self.from) = before;
    }

    fn class(&mut self, node: Node<'a>) {
        let before = std::mem::replace(&mut self.in_place, false);
        self.class_inner(node);
        self.in_place = before;
    }

    fn class_inner(&mut self, node: Node<'a>) {
        let label = field(node, "name").map_or("", |n| self.text(n));
        // One written in a function is known only from there on; another function may have its own.
        let of_type = node
            .parent()
            .is_none_or(|p| matches!(p.kind(), "class_body" | "enum_class_body" | "source_file"));
        let def = self.reader.types.get(&node.start_byte()).copied();
        if let (false, Some(def)) = (of_type, def) {
            let own = Ty::Own(self.all.first((self.file, def)), Vec::new());
            self.names.insert(arc(label), own);
        }
        self.within_type(node, label, |walk| {
            let head =
                child(node, "primary_constructor").and_then(|n| child(n, "class_parameters"));
            if let Some(head) = head {
                walk.parameters(head);
            }
            walk.members(node);
        });
    }

    fn members(&mut self, node: Node<'a>) {
        for part in kids(node) {
            match part.kind() {
                "delegation_specifiers" => {
                    for one in kids(part).into_iter().flat_map(kids) {
                        match one.kind() {
                            "constructor_invocation" => self.invocation(one),
                            "explicit_delegation" => {
                                for value in kids(one).into_iter().filter(|n| !is_type(*n)) {
                                    self.go(value);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "class_body" | "enum_class_body" => {
                    for member in kids(part) {
                        self.go(member);
                    }
                }
                _ => {}
            }
        }
    }

    /// `: Base(1)`
    fn invocation(&mut self, node: Node<'a>) {
        let (Some(name), list) = (
            kids(node).into_iter().find(|n| is_type(*n)),
            child(node, "value_arguments"),
        ) else {
            return;
        };
        let given = self.given(list, None);
        let ty = self.type_of(name);
        let Some(word) = kids(name).into_iter().rfind(|n| n.kind() == "identifier") else {
            return;
        };
        match ty {
            Ty::Own(id, args) => _ = self.construct(word, id, &args, given),
            ty => {
                self.lambdas(&given, &[], &[], 0);
                let bound = if ty.is_known() {
                    Bound::External
                } else {
                    Bound::Unknown
                };
                self.site(word, Vec::new(), bound, Use::Call);
            }
        }
    }

    fn parameters(&mut self, list: Node<'a>) {
        for part in kids(list) {
            // Default values, inside a parameter of a class and beside one of a function.
            match part.kind() {
                "parameter" => {}
                "class_parameter" => {
                    for value in kids(part).into_iter().skip(1) {
                        if !is_type(value)
                            && value.kind() != "modifiers"
                            && value.kind() != "identifier"
                        {
                            self.go(value);
                        }
                    }
                }
                "parameter_modifiers" => {}
                _ => _ = self.go(part),
            }
        }
        for one in params(list, self.source) {
            let ty = self.resolve(&one.ty);
            self.bind(one.name, ty);
        }
    }

    fn function(&mut self, node: Node<'a>) {
        let def = self.reader.starts.get(&node.start_byte()).copied();
        let from = def.or(self.from);
        let all = self.all;
        let func = def.and_then(|d| all.func((self.file, d)));
        if let (Some(func), Some(def)) = (func, def) {
            if func.marks.near {
                let name = field(node, "name").map_or("", |n| self.text(n));
                self.near.push((name, def));
            }
        }
        let before = (
            std::mem::replace(&mut self.from, from),
            self.names.clone(),
            self.shown.clone(),
        );
        if let Some(func) = func {
            all.open(&func.generics, self.at(), &mut self.names);
        }
        let on = func
            .filter(|f| f.marks.extends)
            .and_then(|f| f.params.first());
        let count = self.receivers.len();
        if let Some(on) = on {
            let label = field(node, "name").map_or("", |n| self.text(n));
            let ty = self.resolve(on);
            self.receivers.push(Receiver { ty, label });
        }
        self.scoped(|walk| {
            for part in kids(node) {
                match part.kind() {
                    "function_value_parameters" => walk.parameters(part),
                    "function_body" | "block" => walk.body(part),
                    // `: this(1)`, `: super(1)`
                    "constructor_delegation_call" => {
                        let list = child(part, "value_arguments");
                        let given = walk.given(list, None);
                        walk.lambdas(&given, &[], &[], 0);
                    }
                    _ => {}
                }
            }
        });
        self.receivers.truncate(count);
        (self.from, self.names, self.shown) = before;
    }

    fn body(&mut self, node: Node<'a>) {
        for part in kids(node) {
            self.go(part);
        }
    }

    fn property(&mut self, node: Node<'a>) {
        let def = self.reader.starts.get(&node.start_byte()).copied();
        let member = def.is_some();
        let from = match self.in_place {
            true => self.from,
            false => def.or(self.from),
        };
        let before = std::mem::replace(&mut self.from, from);
        let declared = kids(node).into_iter().find(|n| {
            matches!(
                n.kind(),
                "variable_declaration" | "multi_variable_declaration"
            )
        });
        let after = declared.map_or(0, |n| n.start_byte());
        let count = self.receivers.len();
        if member {
            // `val Order.total get() = …`
            let on = kids(node)
                .into_iter()
                .find(|n| is_type(*n) && n.start_byte() < after);
            if let Some(on) = on {
                let ty = self.type_of(on);
                self.receivers.push(Receiver { ty, label: "" });
            }
        }
        let told = declared.and_then(|d| kids(d).into_iter().find(|n| is_type(*n)));
        let told = told.map_or(Ty::Unknown, |n| self.type_of(n));
        let mut ty = told.clone();
        for part in kids(node).into_iter().filter(|n| n.start_byte() > after) {
            match part.kind() {
                "getter" | "setter" => self.scoped(|walk| {
                    if let (Some(name), "setter") = (child(part, "identifier"), part.kind()) {
                        let name = walk.text(name);
                        walk.bind(name, told.clone());
                    }
                    walk.bind("field", told.clone());
                    walk.body(part);
                }),
                "function_body" => self.body(part),
                "property_delegate" => {
                    let given = kids(part)
                        .into_iter()
                        .next()
                        .map_or(Ty::Unknown, |n| self.go(n));
                    ty = ty.or(|| match &given {
                        Ty::Ext(name, args) if &**name == "Lazy" => {
                            args.first().cloned().unwrap_or(Ty::Unknown)
                        }
                        _ => Ty::Unknown,
                    });
                }
                "modifiers" | "type_constraints" => {}
                _ => {
                    let given = self.go_for(part, &told);
                    ty = ty.or(|| given);
                }
            }
        }
        self.receivers.truncate(count);
        self.from = before;
        if !member {
            if let Some(declared) = declared {
                self.declare(declared, ty);
            }
        }
    }

    /// `val a` or `val (a, b)`.
    fn declare(&mut self, node: Node<'a>, ty: Ty) -> Ty {
        if node.kind() == "multi_variable_declaration" {
            for (at, one) in kids(node).into_iter().enumerate() {
                let part = self.component(&ty, at);
                self.declare(one, part);
            }
            return ty;
        }
        let parts = kids(node);
        let told = parts
            .iter()
            .find(|n| is_type(**n))
            .map(|n| self.type_of(*n));
        let ty = told.unwrap_or(ty);
        if let Some(name) = parts.iter().find(|n| n.kind() == "identifier") {
            let name = self.text(*name);
            self.bind(name, ty.clone());
        }
        ty
    }

    /// What `component1()` and its like give.
    fn component(&self, on: &Ty, at: usize) -> Ty {
        let name = format!("component{}", at + 1);
        if let Ty::Own(id, args) = on {
            let own = self.all.member(on, &name, true);
            if own.is_known() {
                return own;
            }
            // A data class: the parameters of its constructor in line.
            let made = self
                .makers(*id)
                .into_iter()
                .find(|m| self.all.func(*m).is_some_and(|f| f.def == id.1));
            let names = self.all.given(*id, args);
            return made.map_or(Ty::Unknown, |m| {
                match self.all.func(m).is_some_and(|f| at < f.params.len()) {
                    true => self.all.whole(m, at, &names),
                    false => Ty::Unknown,
                }
            });
        }
        library::call(on, &name, &[], None)
    }

    /// Constructors of a type that can be called here.
    fn open_makers(&self, id: Id) -> Vec<Id> {
        let own = self.makers(id);
        let mut around = self.inside;
        while let Some(at) = around {
            if at == id {
                return own;
            }
            around = self.all.outer.get(&at).copied();
        }
        let hidden = |m: &Id| self.all.func(*m).is_some_and(|f| f.marks.private);
        let open: Vec<Id> = own.iter().copied().filter(|m| !hidden(m)).collect();
        if open.is_empty() {
            own
        } else {
            open
        }
    }

    fn takes_of(&self, func: Option<Id>) -> Vec<Ty> {
        let count = func.and_then(|f| Some((f, self.all.func(f)?.params.len())));
        let Some((func, count)) = count else {
            return Vec::new();
        };
        let none = Names::new();
        (0..count).map(|n| self.all.whole(func, n, &none)).collect()
    }

    fn makers(&self, id: Id) -> Vec<Id> {
        let all = self.all;
        let name = all.ty(id).map(|t| t.name.clone());
        let own = name.and_then(|n| all.methods.get(&id)?.get(&n));
        let own = own.into_iter().flatten().copied();
        own.filter(|m| all.func(*m).is_some_and(|f| f.marks.makes))
            .collect()
    }

    // ---- arguments

    fn given(&mut self, list: Option<Node<'a>>, behind: Option<Node<'a>>) -> Given<'a> {
        let mut out = Given {
            nodes: Vec::new(),
            types: Vec::new(),
            marked: Vec::new(),
            names: Vec::new(),
        };
        let within = list.map(kids).unwrap_or_default().into_iter();
        for one in within.filter(|n| n.kind() == "value_argument") {
            let parts = kids(one);
            let named = has_token(one, "=")
                .then(|| parts.first().map(|n| self.text(*n)))
                .flatten();
            let Some(value) = parts.last().copied() else {
                continue;
            };
            out.names.push(named);
            out.push(self, value);
        }
        if let Some(behind) = behind {
            out.names.push(Some(LAST));
            out.push(self, behind);
        }
        out
    }

    /// What a function among the arguments is handed, now that it is known what it is for.
    fn lambdas(
        &mut self,
        given: &Given<'a>,
        picked: &[(Id, Names)],
        on: &[Ty],
        skip: usize,
    ) -> Vec<Ty> {
        let mut types = given.types.clone();
        let all = self.all;
        for (index, node) in given.nodes.iter().enumerate() {
            let Some(lambda) = lambda_of(*node) else {
                continue;
            };
            let mut wanted = Ty::Unknown;
            if let Some((func, own)) = picked.first() {
                if let Some(info) = all.func(*func) {
                    // What the other arguments say about the type parameters holds here too.
                    let mut open = own.clone();
                    open.extend(all.unset(*func));
                    let mut found = Names::new();
                    if let (1.., Some(on)) = (skip, on.first()) {
                        all.learn(&all.param(*func, 0, &open), on, &mut found);
                    }
                    for (at, ty) in types.iter().enumerate() {
                        let waits = matches!(ty, Ty::Ext(name, _) if &**name == LAMBDA);
                        if let Some(place) =
                            Classes::<SHARP>::place(info, given.names[at], at, skip)
                                .filter(|_| !waits)
                        {
                            all.learn(
                                &self.wanted(*func, place, given.names[at], &open),
                                ty,
                                &mut found,
                            );
                        }
                    }
                    let mut names = own.clone();
                    for (name, _) in &info.generics {
                        names.insert(name.clone(), found.remove(name).unwrap_or(Ty::Unknown));
                    }
                    if let Some(place) =
                        Classes::<SHARP>::place(info, given.names[index], index, skip)
                    {
                        wanted = self.wanted(*func, place, given.names[index], &names);
                    }
                }
            }
            types[index] = self.lambda_for(lambda, &wanted);
        }
        types
    }

    fn wanted(&self, func: Id, place: usize, called: Option<&str>, names: &Names) -> Ty {
        let behind = self.all.func(func).map_or(0, |f| f.behind);
        match called.is_some() && behind > 0 {
            true => self.all.whole(func, place, names),
            false => self.all.param(func, place, names),
        }
    }

    /// Goes into a function written in place, by the type it has to be of.
    fn lambda_for(&mut self, node: Node<'a>, wanted: &Ty) -> Ty {
        match wanted {
            Ty::Ext(name, args) if name.starts_with("fun@") && args.len() > 1 => self.lambda(
                node,
                args[1..args.len() - 1].to_vec(),
                Some(args[0].clone()),
            ),
            Ty::Ext(name, args) => {
                let takes = jvm::handed(name, args).unwrap_or_default();
                self.lambda(node, takes, None)
            }
            Ty::Own(id, args) => {
                let names = self.all.given(*id, args);
                let method = self.all.only_method(*id);
                let count = method
                    .and_then(|m| self.all.func(m))
                    .map_or(0, |f| f.params.len());
                let takes = (0..count)
                    .map(|n| self.all.param(method.unwrap_or(*id), n, &names))
                    .collect();
                self.lambda(node, takes, None)
            }
            _ => self.lambda(node, Vec::new(), None),
        }
    }

    fn lambda(&mut self, node: Node<'a>, takes: Vec<Ty>, this: Option<Ty>) -> Ty {
        let list = child(node, "lambda_parameters")
            .map(kids)
            .unwrap_or_default();
        let shown = self.shown.clone();
        let count = self.receivers.len();
        if let Some(ty) = this {
            self.receivers.push(Receiver { ty, label: "" });
        }
        let result = self.scoped(|walk| {
            if list.is_empty() {
                let it = takes.first().cloned().unwrap_or(Ty::Unknown);
                walk.bind("it", it);
            }
            let mut own = takes.clone();
            for (at, one) in list.iter().enumerate() {
                let ty = walk.declare(*one, takes.get(at).cloned().unwrap_or(Ty::Unknown));
                match own.get_mut(at) {
                    Some(slot) => *slot = ty,
                    None => own.push(ty),
                }
            }
            let mut last = basic("void");
            for part in kids(node)
                .into_iter()
                .filter(|n| n.kind() != "lambda_parameters")
            {
                last = walk.go(part);
            }
            Ty::Fn(own, Box::new(last))
        });
        self.receivers.truncate(count);
        self.shown = shown;
        result
    }

    // ---- expressions

    fn go(&mut self, node: Node<'a>) -> Ty {
        self.go_for(node, &Ty::Unknown)
    }

    /// An expression where a type is asked for: `val done: (Order) -> Unit = { … }`.
    fn go_for(&mut self, node: Node<'a>, wanted: &Ty) -> Ty {
        self.depth += 1;
        let ty = match lambda_of(node) {
            _ if self.depth > MAX_DEPTH => Ty::Unknown,
            Some(lambda) => self.lambda_for(lambda, wanted),
            None => self.expression(node),
        };
        self.depth -= 1;
        ty
    }

    fn all_of(&mut self, node: Node<'a>) -> Ty {
        let mut last = Ty::Unknown;
        for part in kids(node) {
            last = self.go(part);
        }
        last
    }

    fn expression(&mut self, node: Node<'a>) -> Ty {
        match node.kind() {
            "class_declaration" | "object_declaration" | "companion_object" => {
                match node.kind() {
                    "class_declaration" => self.class(node),
                    _ => {
                        let label = field(node, "name").map_or("Companion", |n| self.text(n));
                        self.within_type(node, label, |walk| walk.members(node));
                    }
                }
                Ty::Unknown
            }
            "function_declaration" | "secondary_constructor" => {
                self.function(node);
                basic("void")
            }
            "property_declaration" => {
                self.property(node);
                basic("void")
            }
            "enum_entry" => {
                for part in kids(node) {
                    match part.kind() {
                        "class_body" => self.within_type(part, "", |walk| {
                            for member in kids(part) {
                                walk.go(member);
                            }
                        }),
                        "value_arguments" => {
                            let given = self.given(Some(part), None);
                            if let Some(id) = self.inside {
                                let count = self.sites.len();
                                self.construct(node, id, &[], given);
                                let name = self.all.ty(id).map(|t| t.name.clone());
                                if let (Some(site), Some(name)) = (
                                    self.sites.get_mut(count..).and_then(<[Site]>::last_mut),
                                    name,
                                ) {
                                    site.name = name;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ty::Unknown
            }
            "object_literal" => {
                // Its parents are built, and its values worked out, by what is around it.
                let around = self.from;
                let before = std::mem::replace(&mut self.in_place, true);
                self.within_type(node, "", |walk| {
                    walk.from = around.or(walk.from);
                    walk.members(node);
                });
                self.in_place = before;
                match self.reader.types.get(&node.start_byte()) {
                    Some(def) => Ty::Own((self.file, *def), Vec::new()),
                    None => Ty::Unknown,
                }
            }
            "import" | "package_header" | "file_annotation" | "type_alias" | "modifiers"
            | "comment" | "line_comment" | "block_comment" | "annotation" | "label" => Ty::Unknown,
            "identifier" => self.name(node),
            "number_literal" => basic(number(self.text(node))),
            "character_literal" => basic("char"),
            "string_literal" | "multiline_string_literal" => {
                self.all_of(node);
                basic("string")
            }
            "this_expression" => {
                let label = kids(node).into_iter().next().map(|n| self.text(n));
                let label = label.or(self.text(node).split_once('@').map(|p| p.1));
                let mut all = self.receivers.iter().rev();
                let found = match label {
                    Some(label) => all.find(|r| r.label == label),
                    None => all.next(),
                };
                found.map_or(Ty::Unknown, |r| r.ty.clone())
            }
            "super_expression" => self.above(node),
            "parenthesized_expression" | "annotated_expression" | "labeled_expression" => {
                let last = kids(node).into_iter().next_back();
                last.map_or(Ty::Unknown, |n| self.go(n))
            }
            "block" => self.scoped(|walk| walk.all_of(node)),
            "navigation_expression" => self.navigation(node),
            "callable_reference" => self.reference(node, None),
            "call_expression" => self.call(node),
            "index_expression" => {
                let mut parts = kids(node).into_iter();
                let on = parts.next().map_or(Ty::Unknown, |n| self.go(n));
                let keys: Vec<Ty> = parts.map(|n| self.go(n)).collect();
                match &on {
                    Ty::Own(..) => {
                        let found = self.all.methods(&on, "get").found;
                        let picked = self.all.pick(found, &keys, &[], 0);
                        let first = picked.first();
                        first.map_or(Ty::Unknown, |(id, names)| {
                            self.all.returned(*id, names, &[], &keys, 0)
                        })
                    }
                    _ => jvm::index(&on),
                }
            }
            "infix_expression" => self.infix(node),
            "binary_expression" => self.binary(node),
            "unary_expression" => {
                let words = self.text(node);
                let on = kids(node)
                    .into_iter()
                    .next()
                    .map_or(Ty::Unknown, |n| self.go(n));
                match words.starts_with('!') {
                    true => basic("bool"),
                    false => on,
                }
            }
            "range_expression" => {
                let first = kids(node).into_iter().map(|n| self.go(n)).next();
                Ty::ext("List", vec![first.unwrap_or(Ty::Unknown)])
            }
            "is_expression" | "in_expression" => {
                for part in kids(node).into_iter().filter(|n| !is_type(*n)) {
                    self.go(part);
                }
                basic("bool")
            }
            "as_expression" => {
                let parts = kids(node);
                if let Some(value) = parts.first() {
                    self.go(*value);
                }
                let ty = parts
                    .last()
                    .filter(|n| is_type(**n))
                    .map_or(Ty::Unknown, |n| self.type_of(*n));
                if let (Some(key), false) = (
                    parts.first().and_then(|n| self.key(*n)),
                    has_token(node, "as?"),
                ) {
                    self.show(key, ty.clone());
                }
                ty
            }
            "if_expression" => self.if_expression(node),
            "when_expression" => self.when(node),
            "try_expression" => {
                let mut out = Ty::Unknown;
                for part in kids(node) {
                    let shown = self.shown.clone();
                    match part.kind() {
                        "catch_block" => self.scoped(|walk| {
                            let parts = kids(part);
                            let ty = parts
                                .iter()
                                .find(|n| is_type(**n))
                                .map_or(Ty::Unknown, |n| walk.type_of(*n));
                            if let Some(name) = parts.iter().find(|n| n.kind() == "identifier") {
                                let name = walk.text(*name);
                                walk.bind(name, ty);
                            }
                            if let Some(body) = parts.last().filter(|n| n.kind() == "block") {
                                walk.go(*body);
                            }
                        }),
                        "finally_block" => _ = self.all_of(part),
                        _ => {
                            let ty = self.go(part);
                            out = std::mem::replace(&mut out, Ty::Unknown).or(|| ty);
                        }
                    }
                    self.shown = shown;
                }
                out
            }
            "for_statement" => {
                let parts: Vec<Node> = kids(node)
                    .into_iter()
                    .filter(|n| n.kind() != "label")
                    .collect();
                let shown = self.shown.clone();
                self.scoped(|walk| {
                    let mut item = Ty::Unknown;
                    if let Some(list) = parts.get(1) {
                        let list = walk.go(*list);
                        item = walk.items(&list);
                    }
                    if let Some(name) = parts.first() {
                        walk.declare(*name, item);
                    }
                    for body in parts.iter().skip(2) {
                        walk.go(*body);
                    }
                });
                self.shown = shown;
                Ty::Unknown
            }
            "while_statement" => {
                let shown = self.shown.clone();
                let condition = field(node, "condition");
                if let Some(condition) = condition {
                    self.go(condition);
                    self.assume(condition, true);
                }
                for part in kids(node).into_iter().filter(|n| Some(*n) != condition) {
                    self.go(part);
                }
                self.shown = shown;
                if let Some(condition) = condition {
                    self.assume(condition, false);
                }
                Ty::Unknown
            }
            "assignment" => {
                let (left, right) = (field(node, "left"), field(node, "right"));
                let ty = right.map_or(Ty::Unknown, |n| self.go(n));
                if let Some(left) = left {
                    if left.kind() != "identifier" {
                        self.go(left);
                    }
                    if operator(node, self.source) == "=" {
                        if let Some(key) = self.key(left) {
                            let held = self.shown.remove(key).is_some();
                            // `var shape: Shape? = null`, then `shape = Circle()`.
                            let open = self.local(key).is_some_and(|own| !own.is_known());
                            if (held || open) && ty.is_known() {
                                self.show(key, ty);
                            }
                        }
                    }
                }
                basic("void")
            }
            "anonymous_function" => {
                let shown = self.shown.clone();
                let result = self.scoped(|walk| {
                    let mut told = None;
                    for part in kids(node) {
                        match part.kind() {
                            "function_value_parameters" => walk.parameters(part),
                            "function_body" => walk.body(part),
                            _ if is_type(part) => told = Some(walk.type_of(part)),
                            _ => {}
                        }
                    }
                    told
                });
                self.shown = shown;
                let list = child(node, "function_value_parameters");
                let list = list.map(|l| params(l, self.source)).unwrap_or_default();
                let takes = list.iter().map(|p| self.resolve(&p.ty)).collect();
                Ty::Fn(takes, Box::new(result.unwrap_or(Ty::Unknown)))
            }
            "return_expression" | "throw_expression" => {
                let label = field(node, "label");
                for part in kids(node).into_iter().filter(|n| Some(*n) != label) {
                    self.go(part);
                }
                Ty::Unknown
            }
            _ => self.all_of(node),
        }
    }

    /// What going over a value gives, one by one.
    fn items(&self, on: &Ty) -> Ty {
        let own = matches!(on, Ty::Own(..) | Ty::Param(..));
        if !own {
            return jvm::items(on);
        }
        for one in self.all.line(on) {
            if let Ty::Ext(..) = &one {
                let item = jvm::items(&one);
                if item.is_known() && !is_outside(&item) {
                    return item;
                }
            }
        }
        jvm::items(&self.all.member(on, "iterator", true))
    }

    fn above(&self, node: Node<'a>) -> Ty {
        if let Some(ty) = kids(node).into_iter().find(|n| is_type(*n)) {
            return self.type_of(ty);
        }
        let Some(id) = self.inside else {
            return Ty::Unknown;
        };
        let parents = self.all.parents(&self.all.this(id).0);
        match &parents[..] {
            [] => basic("object"),
            [one] => one.clone(),
            // Whichever it is of: that is what a bound says.
            _ => Ty::Param(arc("super"), parents),
        }
    }

    /// How a value is written whose type a check can narrow.
    fn key(&self, node: Node<'a>) -> Option<&'a str> {
        match node.kind() {
            "identifier" => Some(self.text(node)),
            "parenthesized_expression" => self.key(kids(node).into_iter().next()?),
            "navigation_expression" => {
                let whole = self.text(node);
                let plain = whole.len() < 80 && !whole.contains(['(', '[', '{', '\n', ' ', '!']);
                plain.then_some(whole)
            }
            _ => None,
        }
    }

    fn show(&mut self, key: &'a str, ty: Ty) {
        if !ty.is_known() {
            return;
        }
        // A check for less than is known says nothing new.
        let known = self.shown.get(key).or_else(|| self.local(key));
        let narrower = known.is_some_and(|k| {
            matches!((k, &ty), (Ty::Own(a, _), Ty::Own(b, _)) if a != b)
                && self.all.fits(k, &ty) == Some(3)
        });
        let from_outside = matches!((known, &ty), (Some(Ty::Own(..)), Ty::Ext(..)));
        if !narrower && !from_outside {
            self.shown.insert(key, ty);
        }
    }

    /// What a condition shows where it holds, or where it does not.
    fn assume(&mut self, node: Node<'a>, holds: bool) {
        match node.kind() {
            "parenthesized_expression" => {
                if let Some(inner) = kids(node).into_iter().next() {
                    self.assume(inner, holds);
                }
            }
            "unary_expression" if self.text(node).starts_with('!') => {
                if let Some(inner) = kids(node).into_iter().next() {
                    self.assume(inner, !holds);
                }
            }
            "is_expression" => {
                let parts = kids(node);
                if let ([left, .., right], true) = (&parts[..], has_token(node, "!is") != holds) {
                    if let (Some(key), true) = (self.key(*left), is_type(*right)) {
                        let ty = self.type_of(*right);
                        self.show(key, ty);
                    }
                }
            }
            "binary_expression" => {
                let word = operator(node, self.source);
                if (word, holds) == ("&&", true) || (word, holds) == ("||", false) {
                    for part in kids(node) {
                        self.assume(part, holds);
                    }
                }
            }
            _ => {}
        }
    }

    fn if_expression(&mut self, node: Node<'a>) -> Ty {
        let condition = field(node, "condition");
        if let Some(condition) = condition {
            self.go(condition);
        }
        let branches: Vec<Node> = kids(node)
            .into_iter()
            .filter(|n| Some(*n) != condition)
            .collect();
        // `if (a) else b` has only the second.
        let empty = has_token(node, "else") && branches.len() == 1;
        let before = self.shown.clone();
        let mut out = Ty::Unknown;
        let mut left = [false; 2];
        for (at, branch) in branches.iter().enumerate() {
            let holds = at == 0 && !empty;
            if let Some(condition) = condition {
                self.assume(condition, holds);
            }
            let ty = self.go(*branch);
            out = out.or(|| ty);
            left[usize::from(!holds)] = leaves(*branch, self.source);
            self.shown = before.clone();
        }
        if let (Some(condition), true) = (condition, left[0] != left[1]) {
            self.assume(condition, left[1]);
        }
        out
    }

    fn when(&mut self, node: Node<'a>) -> Ty {
        self.scoped(|walk| {
            let mut subject = None;
            let mut out = Ty::Unknown;
            for part in kids(node) {
                if part.kind() == "when_subject" {
                    let parts = kids(part);
                    let value = parts.last().copied();
                    let on = value.map_or(Ty::Unknown, |n| walk.go(n));
                    subject = value.and_then(|n| walk.key(n));
                    if let [declared, _] = &parts[..] {
                        walk.declare(*declared, on);
                        subject = kids(*declared).into_iter().next().map(|n| walk.text(n));
                    }
                    continue;
                }
                let shown = walk.shown.clone();
                let mut conditions = part.walk();
                let conditions: Vec<Node> = part
                    .children_by_field_name("condition", &mut conditions)
                    .collect();
                for condition in &conditions {
                    match condition.kind() {
                        "type_test" => {
                            let ty = kids(*condition).into_iter().find(|n| is_type(*n));
                            let not = has_token(*condition, "!is");
                            if let (Some(ty), Some(key), false, 1) =
                                (ty, subject, not, conditions.len())
                            {
                                let ty = walk.type_of(ty);
                                walk.show(key, ty);
                            }
                        }
                        "range_test" => _ = walk.all_of(*condition),
                        // `EnumEntry ->` of what is asked about needs no more than its name.
                        _ => {
                            walk.go(*condition);
                            if subject.is_none() && conditions.len() == 1 {
                                walk.assume(*condition, true);
                            }
                        }
                    }
                }
                for body in kids(part).into_iter().filter(|n| !conditions.contains(n)) {
                    let ty = walk.go(body);
                    out = std::mem::replace(&mut out, Ty::Unknown).or(|| ty);
                }
                walk.shown = shown;
            }
            out
        })
    }

    fn binary(&mut self, node: Node<'a>) -> Ty {
        let (Some(left), Some(right)) = (field(node, "left"), field(node, "right")) else {
            return self.all_of(node);
        };
        // The grammar reads `find<Order>(id)` as two comparisons.
        if let Some((called, of)) = compared_call(node, self.source) {
            let explicit = vec![self.resolve(&of)];
            let mut given = Given {
                nodes: Vec::new(),
                types: Vec::new(),
                marked: Vec::new(),
                names: Vec::new(),
            };
            match right.kind() {
                "parenthesized_expression" => {
                    for value in kids(right) {
                        given.names.push(None);
                        given.push(self, value);
                    }
                }
                _ => {
                    given.names.push(Some(LAST));
                    given.push(self, right);
                }
            }
            return self.call_to(called, given, explicit);
        }
        let word = operator(node, self.source);
        let on = self.go(left);
        let shown = self.shown.clone();
        if matches!(word, "&&" | "||") {
            self.assume(left, word == "&&");
        }
        let other = self.go(right);
        self.shown = shown;
        let name = match word {
            "?:" => {
                if leaves(right, self.source) {
                    return on;
                }
                return on.or(|| other);
            }
            "+" => "plus",
            "-" => "minus",
            "*" => "times",
            "/" => "div",
            "%" => "rem",
            _ => return basic("bool"),
        };
        if let Ty::Own(..) = &on {
            let found = self.all.methods(&on, name).found;
            let args = [other];
            let picked = self.all.pick(found, &args, &[], 0);
            return match picked.first() {
                Some((id, names)) => self.all.returned(*id, names, &[], &args, 0),
                None => Ty::Unknown,
            };
        }
        match (&on, &other) {
            (Ty::Ext(a, _), Ty::Ext(b, _)) if &**a == "int" && jvm::is_basic(b) => other,
            _ => on,
        }
    }

    // ---- names

    fn visible_type(&self, name: &str) -> Option<Ty> {
        if let Some(near @ Ty::Own(..)) = self.names.get(name) {
            return Some(near.clone());
        }
        match self.all.find(&[arc(name)], self.at(), 0) {
            Named::Own(id) => Some(Ty::Own(id, Vec::new())),
            found => {
                let other = self.all.other_name(&[arc(name)], Vec::new(), self.at(), 0);
                other.or_else(|| {
                    let named = matches!(found, Named::Outside)
                        && name.starts_with(|c: char| c.is_uppercase());
                    named.then(|| self.resolve(&same_on_jvm(name, Vec::new())))
                })
            }
        }
    }

    fn name(&mut self, node: Node<'a>) -> Ty {
        let name = self.text(node);
        match name {
            "true" | "false" => return basic("bool"),
            "null" => return Ty::Unknown,
            _ => {}
        }
        if let Some(ty) = self.shown.get(name).or_else(|| self.local(name)) {
            return ty.clone();
        }
        self.value(name)
            .or_else(|| self.visible_type(name))
            .unwrap_or(Ty::Unknown)
    }

    /// A property of something around, or of a file.
    fn value(&self, name: &str) -> Option<Ty> {
        for on in self.receivers.iter().rev() {
            if let Some(ty) = self.all.field(&on.ty, name) {
                return Some(ty);
            }
            let ty = self.extension_value(&on.ty, name);
            if ty.is_known() {
                return Some(ty);
            }
        }
        if let Some(ty) = self.all.free_value(self.file, name) {
            return Some(ty);
        }
        let getters = self.receivers.iter().rev().map(|on| {
            self.all
                .same_result(self.all.getter(&on.ty, name).into_iter())
        });
        getters.into_iter().find(Ty::is_known)
    }

    fn extension_value(&self, on: &Ty, name: &str) -> Ty {
        if !on.is_known() || is_outside(on) {
            return Ty::Unknown;
        }
        let name = format!("={name}");
        let picked = self.extensions(on, &name, &[], &[]);
        let first = picked.first();
        first.map_or(Ty::Unknown, |(id, names)| {
            self.all
                .returned(*id, names, &[], std::slice::from_ref(on), 0)
        })
    }

    fn navigation(&mut self, node: Node<'a>) -> Ty {
        let parts = kids(node);
        let ([on, .., name], false) = (&parts[..], parts.len() < 2) else {
            return self.all_of(node);
        };
        if has_token(node, "::") {
            let on = self.go(*on);
            if self.text(*name) == "class" {
                return Ty::ext("KClass", vec![on]);
            }
            return self.reference(*name, Some(on));
        }
        // A whole name: `java.io.File`.
        if let Some(ty) = self.whole_name(node) {
            return ty;
        }
        let ty = self.go(*on);
        if let Some(shown) = self.key(node).and_then(|k| self.shown.get(k)) {
            return shown.clone();
        }
        if name.kind() != "identifier" {
            return self.go(*name);
        }
        self.member(&ty, self.text(*name))
    }

    fn whole_name(&self, node: Node<'a>) -> Option<Ty> {
        let mut names = Vec::new();
        let mut at = node;
        while at.kind() == "navigation_expression" {
            let parts = kids(at);
            let (first, last) = (parts.first()?, parts.last()?);
            if last.kind() != "identifier" || names.len() > 12 {
                return None;
            }
            names.push(arc(self.text(*last)));
            at = *first;
        }
        if at.kind() != "identifier" || names.len() < 2 {
            return None;
        }
        let first = self.text(at);
        if first.starts_with(|c: char| c.is_uppercase()) || self.local(first).is_some() {
            return None;
        }
        names.push(arc(first));
        names.reverse();
        match self.all.qualified(&names, 0) {
            Some(Named::Own(id)) => Some(Ty::Own(id, Vec::new())),
            _ => None,
        }
    }

    fn member(&self, on: &Ty, name: &str) -> Ty {
        let ty = match on {
            Ty::Own(..) | Ty::Param(..) => {
                let own = self.all.field(on, name);
                own.unwrap_or_else(|| self.all.same_result(self.all.getter(on, name).into_iter()))
            }
            _ => Ty::Unknown,
        };
        if ty.is_known() {
            return ty;
        }
        // `Outer.Inner`, `Suit.Red`
        if let Ty::Own(id, _) = on {
            if let Some(inner) = self.all.nested(*id, name, 0) {
                return Ty::Own(inner, Vec::new());
            }
        }
        let ty = self.extension_value(on, name);
        if ty.is_known() {
            return ty;
        }
        self.inherited(on, name, &[], None)
    }

    /// What a library's type gives, or one above a type of the project.
    fn inherited(&self, on: &Ty, name: &str, given: &[Ty], back: Option<&Ty>) -> Ty {
        let ty = library::call(on, name, given, back);
        if ty.is_known() || !matches!(on, Ty::Own(..) | Ty::Param(..)) {
            return ty;
        }
        let line = self.all.line(on);
        let above = line.iter().filter(|t| matches!(t, Ty::Ext(..)));
        let found = above.map(|t| library::call(t, name, given, back));
        found.into_iter().find(Ty::is_known).unwrap_or(Ty::Unknown)
    }

    /// `::print`, `Order::total`
    fn reference(&mut self, node: Node<'a>, on: Option<Ty>) -> Ty {
        let place = match node.kind() {
            "callable_reference" => kids(node).into_iter().next_back().unwrap_or(node),
            _ => node,
        };
        let name = self.text(place);
        let mut found: Vec<(Id, Names)> = Vec::new();
        match &on {
            Some(on) => {
                found = self.all.methods(on, name).found;
                if found.is_empty() {
                    let tiers = self
                        .all
                        .free_functions(self.file, name)
                        .into_iter()
                        .flatten();
                    let fits = tiers.filter(|id| self.all.extends(*id, on));
                    found = fits.map(|id| (id, Names::new())).collect();
                }
            }
            None => {
                if let Some((_, def)) = self.near.iter().rfind(|(n, _)| *n == name) {
                    found = vec![((self.file, *def), Names::new())];
                }
                for on in self
                    .receivers
                    .iter()
                    .rev()
                    .filter(|_| node.kind() == "callable_reference")
                {
                    if found.is_empty() {
                        found = self.all.methods(&on.ty, name).found;
                    }
                }
                if found.is_empty() {
                    let tiers = self.all.free_functions(self.file, name).into_iter();
                    let first = tiers
                        .into_iter()
                        .find(|t| !t.is_empty())
                        .unwrap_or_default();
                    found = first.into_iter().map(|id| (id, Names::new())).collect();
                }
            }
        }
        if found.is_empty() {
            // `::Order` makes one.
            if let (None, Some(Ty::Own(id, args))) = (&on, self.visible_type(name)) {
                let makers = self.makers(id);
                self.site(
                    place,
                    if makers.is_empty() { vec![id] } else { makers },
                    Bound::Known,
                    Use::Value,
                );
                let takes = self.takes_of(self.makers(id).first().copied());
                return Ty::Fn(takes, Box::new(Ty::Own(id, args)));
            }
            let ty = on.map_or(Ty::Unknown, |on| self.member(&on, name));
            return Ty::Fn(vec![Ty::Unknown], Box::new(ty));
        }
        let (first, names) = found[0].clone();
        let ids = found.into_iter().map(|f| f.0).collect();
        self.site(place, ids, Bound::Known, Use::Value);
        let count = self.all.func(first).map_or(0, |f| f.params.len());
        let takes = (0..count)
            .map(|n| self.all.param(first, n, &names))
            .collect();
        Ty::Fn(
            takes,
            Box::new(self.all.returned(first, &names, &[], &[], 0)),
        )
    }

    // ---- calls

    fn infix(&mut self, node: Node<'a>) -> Ty {
        let parts = kids(node);
        let [left, name, right] = parts[..] else {
            return self.all_of(node);
        };
        let on = self.go(left);
        let mut given = Given {
            nodes: Vec::new(),
            types: Vec::new(),
            marked: Vec::new(),
            names: vec![None],
        };
        given.push(self, right);
        self.call_on(name, &on, given, Vec::new())
    }

    fn call(&mut self, node: Node<'a>) -> Ty {
        let mut parts = kids(node);
        let mut behind = parts
            .iter()
            .find(|n| n.kind() == "annotated_lambda")
            .copied();
        let mut list = parts
            .iter()
            .find(|n| n.kind() == "value_arguments")
            .copied();
        // `each(3) { … }` is written as a call within a call.
        if let (Some(_), None, Some(inner)) = (behind, list, parts.first()) {
            let within = kids(*inner);
            let whole = inner.kind() == "call_expression"
                && !within.iter().any(|n| n.kind() == "annotated_lambda")
                && within.iter().any(|n| n.kind() == "value_arguments");
            if whole {
                list = within
                    .iter()
                    .find(|n| n.kind() == "value_arguments")
                    .copied();
                parts = within;
            }
        }
        let explicit = parts.iter().find(|n| n.kind() == "type_arguments");
        let explicit = explicit.map(|n| kids(*n)).unwrap_or_default().into_iter();
        let explicit: Vec<Ty> = explicit.map(|n| self.type_of(n)).collect();
        let Some(called) = parts.first().copied() else {
            return Ty::Unknown;
        };
        if behind.is_some_and(|b| lambda_of(b).is_none()) {
            behind = None;
        }
        let given = self.given(list, behind);
        self.call_to(called, given, explicit)
    }

    fn call_to(&mut self, called: Node<'a>, given: Given<'a>, explicit: Vec<Ty>) -> Ty {
        match called.kind() {
            "identifier" => self.call_name(called, given, explicit),
            // `!done(order)` is read as a call of `!done`.
            "unary_expression" => {
                let negates = self.text(called).starts_with('!');
                let inner = kids(called).into_iter().next();
                let ty = inner.map_or(Ty::Unknown, |inner| self.call_to(inner, given, explicit));
                match negates {
                    true => basic("bool"),
                    false => ty,
                }
            }
            "navigation_expression" if !has_token(called, "::") => {
                let inner = kids(called);
                let (Some(on), Some(name)) = (inner.first(), inner.last()) else {
                    return Ty::Unknown;
                };
                if name.kind() != "identifier" {
                    self.go(called);
                    self.lambdas(&given, &[], &[], 0);
                    return Ty::Unknown;
                }
                // `a.b.Order()` and `a.b.check()` with the whole name of their package.
                if let Some(Ty::Own(id, args)) = self.whole_name(called) {
                    return self.construct(*name, id, &args, given);
                }
                let on = self.go(*on);
                self.call_on(*name, &on, given, explicit)
            }
            _ => {
                let on = self.go(called);
                self.lambdas(&given, &[], &[], 0);
                self.invoked(called, &on, &given)
            }
        }
    }

    /// `value(1)`: a function in a variable, or an object with `invoke`.
    fn invoked(&mut self, place: Node<'a>, on: &Ty, given: &Given<'a>) -> Ty {
        match on {
            Ty::Fn(_, result) => (**result).clone(),
            Ty::Ext(name, args) if jvm::is_fun(name) => args.last().cloned().unwrap_or(Ty::Unknown),
            Ty::Own(..) => {
                let found = self.all.methods(on, "invoke").found;
                let picked = self.all.pick(found, &given.marked, &given.names, 0);
                let Some((id, names)) = picked.first().cloned() else {
                    return Ty::Unknown;
                };
                if place.kind() == "identifier" {
                    self.site(
                        place,
                        picked.iter().map(|p| p.0).collect(),
                        Bound::Known,
                        Use::Call,
                    );
                }
                self.all.returned(id, &names, &[], &given.types, 0)
            }
            _ => Ty::Unknown,
        }
    }

    fn construct(&mut self, node: Node<'a>, id: Id, args: &[Ty], given: Given<'a>) -> Ty {
        let all = self.all;
        let names = all.given(id, args);
        let own = self.open_makers(id);
        let found: Vec<(Id, Names)> = own.iter().map(|m| (*m, names.clone())).collect();
        let picked = all.pick(found, &given.marked, &given.names, 0);
        // `Listener { … }` of an interface with one function.
        if picked.is_empty() && all.is_interface(id) {
            for lambda in given.nodes.iter().filter_map(|n| lambda_of(*n)) {
                self.lambda_for(lambda, &Ty::Own(id, args.to_vec()));
            }
        } else {
            self.lambdas(&given, &picked, &[], 0);
        }
        let mut to: Vec<Id> = picked.iter().map(|p| p.0).collect();
        if to.is_empty() {
            to = if own.is_empty() { vec![id] } else { own };
        }
        let mut args = args.to_vec();
        if let (true, Some((func, _))) = (args.is_empty(), picked.first()) {
            let (_, open) = all.this(id);
            let mut learned = Names::new();
            if let Some(info) = all.func(*func) {
                for (at, ty) in given.types.iter().enumerate() {
                    if let Some(place) = Classes::<SHARP>::place(info, given.names[at], at, 0) {
                        all.learn(
                            &self.wanted(*func, place, given.names[at], &open),
                            ty,
                            &mut learned,
                        );
                    }
                }
            }
            let own = all.ty(id).map(|t| &t.generics[..]).unwrap_or_default();
            args = own
                .iter()
                .map(|g| learned.remove(&g.0).unwrap_or(Ty::Unknown))
                .collect();
        }
        self.site(node, to, Bound::Known, Use::Call);
        Ty::Own(id, args)
    }

    /// Extensions of a name that can be called on a value, the nearest that fit.
    fn extensions(
        &self,
        on: &Ty,
        name: &str,
        types: &[Ty],
        names: &[Option<&str>],
    ) -> Vec<(Id, Names)> {
        let all = self.all;
        if !all.extending.contains(name) {
            return Vec::new();
        }
        let members = self.receivers.iter().rev().flat_map(|r| {
            let found = all.methods(&r.ty, name).found.into_iter();
            found
                .filter(|(id, _)| all.func(*id).is_some_and(|f| f.marks.extends))
                .collect::<Vec<_>>()
        });
        let mut tiers = vec![members.collect::<Vec<_>>()];
        for tier in all.free_functions(self.file, name) {
            tiers.push(tier.into_iter().map(|id| (id, Names::new())).collect());
        }
        for tier in tiers {
            let tier: Vec<(Id, Names)> = tier
                .into_iter()
                .filter(|(id, _)| all.extends(*id, on))
                .collect();
            if tier.is_empty() {
                continue;
            }
            let picked = all.pick(tier, types, names, 1);
            if picked.len() > 1 {
                // The one whose receiver is nearest to the value.
                let score = |(id, own): &(Id, Names)| {
                    let mut open = own.clone();
                    open.extend(all.unset(*id));
                    all.fits(on, &all.param(*id, 0, &open)).unwrap_or(0)
                };
                let most = picked.iter().map(score).max().unwrap_or(0);
                return picked.into_iter().filter(|p| score(p) == most).collect();
            }
            if !picked.is_empty() {
                return picked;
            }
        }
        Vec::new()
    }

    /// The extension meant by its name alone, where nothing is known of the value: one that is imported for just that,
    /// or one of the same package whose name no class has a method of.
    fn imported_extension(&self, name: &str, given: &Given<'a>) -> Vec<(Id, Names)> {
        let all = self.all;
        let [imported, beside, _] = all.free_functions(self.file, name);
        let extension = |id: &Id| all.func(*id).is_some_and(|f| f.marks.extends);
        for (tier, sure) in [(imported, true), (beside, !all.has_method(name))] {
            let tier: Vec<(Id, Names)> = tier
                .into_iter()
                .filter(extension)
                .map(|id| (id, Names::new()))
                .collect();
            if sure && !tier.is_empty() {
                return all.pick(tier, &given.marked, &given.names, 1);
            }
        }
        Vec::new()
    }

    /// Does `name(…)` run what a variable holds? One that is no function leaves the name to a function.
    fn is_called(&self, held: &Ty, name: &str) -> bool {
        match held {
            Ty::Fn(..) => true,
            Ty::Ext(kind, _) => {
                jvm::is_fun(kind) || !jvm::is_basic(kind) && jvm::handed(kind, &[]).is_some()
            }
            Ty::Own(..) => !self.all.methods(held, "invoke").found.is_empty(),
            _ => {
                let free = self.all.free_functions(self.file, name);
                let around = || {
                    self.receivers
                        .iter()
                        .any(|r| !self.all.methods(&r.ty, name).found.is_empty())
                };
                free.iter().all(Vec::is_empty) && !around()
            }
        }
    }

    /// Notes a call that has been worked out, and says what it gives.
    fn finish(
        &mut self,
        name: Node<'a>,
        picked: Vec<(Id, Names)>,
        on: Option<&Ty>,
        given: Given<'a>,
        explicit: &[Ty],
    ) -> Ty {
        let skip = usize::from(on.is_some());
        let before: Vec<Ty> = on.into_iter().cloned().collect();
        let types = self.lambdas(&given, &picked, &before, skip);
        self.site(
            name,
            picked.iter().map(|p| p.0).collect(),
            Bound::Known,
            Use::Call,
        );
        let (id, names) = &picked[0];
        let Some(info) = self.all.func(*id) else {
            return Ty::Unknown;
        };
        // Every argument at the place it is for.
        let mut placed = vec![Ty::Unknown; info.params.len()];
        if let (Some(first), Some(on)) = (placed.first_mut(), on) {
            *first = on.clone();
        }
        for (at, ty) in types.into_iter().enumerate() {
            if let Some(place) = Classes::<SHARP>::place(info, given.names[at], at, skip) {
                if let Some(slot) = placed.get_mut(place).filter(|slot| !slot.is_known()) {
                    *slot = ty;
                }
            }
        }
        self.all.returned(*id, names, explicit, &placed, 0)
    }

    fn call_name(&mut self, name: Node<'a>, given: Given<'a>, explicit: Vec<Ty>) -> Ty {
        let word = self.text(name);
        let all = self.all;
        if let Some((_, def)) = self.near.iter().rfind(|(n, _)| *n == word) {
            return self.finish(
                name,
                vec![((self.file, *def), Names::new())],
                None,
                given,
                &explicit,
            );
        }
        let held = self.shown.get(word).or_else(|| self.local(word)).cloned();
        if let Some(on) = held.filter(|on| self.is_called(on, word)) {
            self.lambdas(&given, &[], &[], 0);
            return self.invoked(name, &on, &given);
        }
        let mut last = Methods::default();
        let mut close: Vec<(Id, Names)> = Vec::new();
        for at in (0..self.receivers.len()).rev() {
            let on = self.receivers[at].ty.clone();
            let mut methods = all.methods(&on, word);
            methods.found.retain(|(id, _)| {
                all.func(*id)
                    .is_some_and(|f| !f.marks.extends && !f.marks.makes)
            });
            let picked = all.pick(methods.found.clone(), &given.marked, &given.names, 0);
            if !picked.is_empty() {
                return self.finish(name, picked, None, given, &explicit);
            }
            if close.is_empty() {
                close = methods.found;
            }
            last.outside |= methods.outside;
            last.unknown |= methods.unknown;
            // A property that holds a function.
            if let Some(ty) = all.field(&on, word).filter(|ty| self.is_called(ty, word)) {
                self.lambdas(&given, &[], &[], 0);
                return self.invoked(name, &ty, &given);
            }
            if on.is_known() && !is_outside(&on) {
                let picked = self.extensions(&on, word, &given.marked, &given.names);
                if !picked.is_empty() {
                    return self.finish(name, picked, Some(&on), given, &explicit);
                }
            }
        }
        let constructed = self.visible_type(word);
        for tier in all.free_functions(self.file, word) {
            let own = |id: &Id| all.func(*id).is_some_and(|f| !f.marks.extends);
            let tier: Vec<(Id, Names)> = tier
                .into_iter()
                .filter(own)
                .map(|id| (id, Names::new()))
                .collect();
            let picked = all.pick(tier.clone(), &given.marked, &given.names, 0);
            // A constructor goes before a function that is meant only where nothing else is.
            let late = |(id, _): &(Id, Names)| all.func(*id).is_some_and(|f| f.marks.late);
            let made = matches!(&constructed, Some(Ty::Own(id, _)) if {
                let makers = self.makers(*id).iter().map(|m| (*m, Names::new())).collect();
                !all.pick(makers, &given.marked, &given.names, 0).is_empty()
            });
            if !picked.is_empty() && !(made && picked.iter().all(late)) {
                return self.finish(name, picked, None, given, &explicit);
            }
            if close.is_empty() {
                close = tier;
            }
        }
        if let Some(Ty::Own(id, args)) = &constructed {
            // `Order(…)` of a companion's or an object's `invoke`.
            if self.makers(*id).is_empty() || all.is_interface(*id) {
                let on = Ty::Own(*id, Vec::new());
                let found = all.methods(&on, "invoke").found;
                let single = all.companions.contains_key(id) || !all.is_interface(*id);
                let picked = all.pick(found, &given.marked, &given.names, 0);
                if single && !picked.is_empty() {
                    return self.finish(name, picked, None, given, &explicit);
                }
            }
            let args = if explicit.is_empty() {
                args.clone()
            } else {
                explicit
            };
            return self.construct(name, *id, &args, given);
        }
        if let [one] = &close[..] {
            // The name is right, though what is given was not understood.
            if !last.outside && !library::runs_block(word) {
                return self.finish(name, vec![one.clone()], None, given, &explicit);
            }
        }
        let (takes, this) = library::sees(word, &given.types);
        let types = self.library_lambdas(&given, takes, this);
        let back = types.iter().find_map(|t| match t {
            Ty::Fn(_, result) => Some((**result).clone()),
            _ => None,
        });
        let known = all.outside_names.contains(word);
        let bound = match (known || !close.is_empty()) && !library::is_known(word) {
            true => Bound::Unknown,
            false => {
                last.outside = true;
                missing(&last)
            }
        };
        self.site(name, Vec::new(), bound, Use::Call);
        let made = library::made(word, &types, back.as_ref());
        if made.is_known() {
            return match (made, &explicit[..]) {
                (Ty::Ext(kind, args), [_, ..]) if args.iter().all(|a| !a.is_known()) => {
                    Ty::Ext(kind, explicit)
                }
                (made, _) => made,
            };
        }
        // `toInt()` within `fun Byte.low()`.
        let near = self.receivers.iter().rev().filter(|r| r.ty.is_known());
        let near = near
            .take(1)
            .map(|r| library::call(&r.ty, word, &types, back.as_ref()));
        if let Some(ty) = near.into_iter().find(Ty::is_known) {
            return ty;
        }
        if let Some(ty @ Ty::Ext(..)) = constructed {
            return match ty {
                Ty::Ext(kind, _) if !explicit.is_empty() => Ty::Ext(kind, explicit),
                ty => ty,
            };
        }
        match bound {
            Bound::External => outside(),
            _ => Ty::Unknown,
        }
    }

    /// `Int.and(Int)`, and not `Int.and(Long)` or anything of the kind on a `Byte`.
    fn is_built_in(&self, on: &str, word: &str, given: &Given<'a>) -> bool {
        let [value] = &given.marked[..] else {
            return true;
        };
        if !matches!(
            on,
            "int" | "long" | "uint" | "ulong" | "ubyte" | "ushort" | "bool"
        ) {
            return false;
        }
        let asked = match word {
            "shl" | "shr" | "ushr" => "int",
            _ => on,
        };
        match value {
            Ty::Ext(name, _) => &**name == asked || &**name == jvm::WHOLE || !jvm::is_basic(name),
            _ => true,
        }
    }

    fn library_lambdas(&mut self, given: &Given<'a>, takes: Vec<Ty>, this: Option<Ty>) -> Vec<Ty> {
        let mut types = given.types.clone();
        for (at, node) in given.nodes.iter().enumerate() {
            if let Some(lambda) = lambda_of(*node) {
                types[at] = self.lambda(lambda, takes.clone(), this.clone());
            }
        }
        types
    }

    fn call_on(&mut self, name: Node<'a>, on: &Ty, given: Given<'a>, explicit: Vec<Ty>) -> Ty {
        let word = self.text(name);
        let all = self.all;
        let mut methods = all.methods(on, word);
        methods.found.retain(|(id, _)| {
            all.func(*id)
                .is_some_and(|f| !f.marks.extends && !f.marks.makes)
        });
        let picked = all.pick(methods.found.clone(), &given.marked, &given.names, 0);
        if !picked.is_empty() {
            return self.finish(name, picked, None, given, &explicit);
        }
        if let Ty::Own(id, _) = on {
            if let Some(inner) = all.nested(*id, word, 0) {
                return self.construct(name, inner, &explicit, given);
            }
            if let Some(ty) = all.field(on, word).filter(|ty| self.is_called(ty, word)) {
                self.lambdas(&given, &[], &[], 0);
                return self.invoked(name, &ty, &given);
            }
        }
        // What every value or number has of its own goes before an extension.
        let has = matches!((on, word), (_, "toString" | "hashCode" | "equals"))
            || matches!(on, Ty::Ext(kind, _) if jvm::is_basic(kind) && library::of_numbers(word)
                && self.is_built_in(kind, word, &given));
        let picked = match on.is_known() && !is_outside(on) {
            _ if has => Vec::new(),
            true => self.extensions(on, word, &given.marked, &given.names),
            false => self.imported_extension(word, &given),
        };
        if !picked.is_empty() {
            return self.finish(name, picked, Some(on), given, &explicit);
        }
        // `block.invoke(1)`, `order.callback(1)`
        if let (Ty::Fn(..), "invoke") | (Ty::Fn(..), "call") = (on, word) {
            self.lambdas(&given, &[], &[], 0);
            return self.invoked(name, on, &given);
        }
        if let ([one], false) = (&methods.found[..], methods.outside) {
            return self.finish(name, vec![one.clone()], None, given, &explicit);
        }
        let mut first = given.types.clone();
        if word == "filterIsInstance" {
            first = explicit.clone();
        }
        let (takes, this) = match on {
            Ty::Own(..) | Ty::Param(..) => {
                let seen = library::receives(on, word, &first);
                match seen {
                    // An item of a collection of the project's own.
                    (takes, None) if !takes.iter().any(Ty::is_known) => {
                        (vec![self.items(on)], None)
                    }
                    seen => seen,
                }
            }
            _ => library::receives(on, word, &first),
        };
        let types = self.library_lambdas(&given, takes, this);
        let back = types.iter().find_map(|t| match t {
            Ty::Fn(_, result) => Some((**result).clone()),
            _ => None,
        });
        let scope = has || word == "to" || library::runs_block(word);
        let data = matches!(word, "copy") || word.starts_with("component");
        // An extension that is there under this name, though not for certain on this value.
        let known = all.outside_names.contains(word);
        let bound = match on {
            _ if scope && methods.found.is_empty() => Bound::External,
            Ty::Unknown => Bound::Unknown,
            Ty::Own(..) if data => Bound::External,
            Ty::Own(..) | Ty::Param(..) if !methods.unknown && !known => Bound::External,
            Ty::Own(..) | Ty::Param(..) => missing(&methods),
            _ if known && !library::is_known(word) => Bound::Unknown,
            _ => Bound::External,
        };
        self.site(name, Vec::new(), bound, Use::Call);
        if let (Ty::Own(..), "copy") = (on, word) {
            return on.clone();
        }
        let given = if word == "filterIsInstance" {
            &explicit
        } else {
            &types
        };
        self.inherited(on, word, given, back.as_ref())
    }
}

impl<'a> Given<'a> {
    fn push<const SHARP: bool>(&mut self, walk: &mut Walk<'a, SHARP>, node: Node<'a>) {
        let ty = match lambda_of(node) {
            Some(lambda) => {
                let count = child(lambda, "lambda_parameters").map_or(0, |n| kids(n).len());
                Ty::ext(LAMBDA, vec![Ty::Unknown; count])
            }
            None => walk.go(node),
        };
        let number = match node.kind() {
            "unary_expression" => kids(node).into_iter().next(),
            _ => Some(node),
        };
        let whole = number.is_some_and(|n| n.kind() == "number_literal") && ty == basic("int");
        self.marked.push(match whole {
            true => basic(jvm::WHOLE),
            false => ty.clone(),
        });
        self.nodes.push(node);
        self.types.push(ty);
    }
}
