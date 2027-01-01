//! Binds the calls inside a Java or C# file: types of locals, fields and results, one expression after another.

use super::super::{
    arc, field, kids, line, text, Bound, Id, Names, Site, Ty, Use, Written, MAX_DEPTH,
};
use super::choose::Back;
use super::read::{dotted, params, plain, written, Reader, TYPES};
use super::{
    hinted, is_outside, keyed, library, missing, outside, At, Classes, Import, Methods, Named, NULL,
};
use std::collections::HashMap;
use tree_sitter::Node;

pub(super) struct Walk<'a, const SHARP: bool> {
    all: &'a Classes<SHARP>,
    file: u32,
    source: &'a str,
    reader: &'a Reader<'a>,
    scopes: Vec<HashMap<&'a str, Ty>>,
    pub sites: Vec<Site>,
    from: Option<u32>,
    /// Innermost type around, and what it is to its own methods.
    inside: Option<Id>,
    this: Ty,
    names: Names,
    /// C# functions written inside others, innermost last, by name and definition.
    near: Vec<(&'a str, u32)>,
    /// What a lambda handed over next receives.
    awaited: Vec<Ty>,
    /// What the function around has to return.
    owed: Option<Ty>,
    depth: u32,
    /// Lambdas that are gone through only to see what they hand back.
    trying: u32,
}

/// Arguments of a call: lambdas wait until it is known what they receive.
struct Given<'t> {
    nodes: Vec<Node<'t>>,
    types: Vec<Ty>,
    /// `size: 4` in C#.
    names: Vec<Option<&'t str>>,
}

impl Given<'_> {
    /// The arguments that stand in line; one called by name says nothing about its place.
    fn in_line(&self, types: Vec<Ty>) -> Vec<Ty> {
        let all = types.into_iter().zip(&self.names);
        all.map(|(ty, name)| if name.is_some() { Ty::Unknown } else { ty })
            .collect()
    }
}

/// Whether a block returns a value; `None` where all it does is throw.
fn gives(block: Node) -> Option<bool> {
    let mut open = kids(block);
    let only_throws = matches!(&open[..], [one] if one.kind() == "throw_statement");
    while let Some(node) = open.pop() {
        match node.kind() {
            "return_statement" => return Some(!kids(node).is_empty()),
            kind if LAMBDAS.contains(&kind)
                || kind == "local_function_statement"
                || kind == "class_body" => {}
            _ => open.extend(kids(node)),
        }
    }
    (!only_throws).then_some(false)
}

const LAMBDAS: &[&str] = &["lambda_expression", "anonymous_method_expression"];

fn basic(name: &str) -> Ty {
    Ty::ext(name, Vec::new())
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
            scopes: vec![HashMap::new()],
            sites: Vec::new(),
            from: None,
            inside: None,
            this: Ty::Unknown,
            names: Names::new(),
            near: Vec::new(),
            awaited: Vec::new(),
            owed: None,
            depth: 0,
            trying: 0,
        }
    }

    fn text(&self, node: Node) -> &'a str {
        text(node, self.source)
    }

    fn at(&self) -> At {
        At {
            file: self.file,
            inside: self.inside,
        }
    }

    fn type_of(&self, node: Node) -> Ty {
        self.resolve(&written(node, self.source))
    }

    fn resolve(&self, written: &Written) -> Ty {
        self.all.resolve(written, self.at(), &self.names, 0)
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

    fn site(&mut self, node: Node, to: Vec<Id>, bound: Bound, kind: Use) {
        self.sites.push(Site {
            line: line(node),
            from: self.from,
            name: arc(self.text(node)),
            to,
            bound,
            kind,
        });
    }

    fn scoped(&mut self, run: impl FnOnce(&mut Self)) {
        self.scopes.push(HashMap::new());
        run(self);
        self.scopes.pop();
    }

    fn children(&mut self, node: Node) {
        for child in kids(node) {
            self.go(child);
        }
    }

    pub fn top(&mut self, node: Node) {
        match node.kind() {
            "global_statement" => {
                for child in kids(node) {
                    self.go(child);
                }
            }
            "import_declaration" | "using_directive" | "package_declaration" => {}
            "namespace_declaration" => {
                for child in field(node, "body").map(kids).unwrap_or_default() {
                    self.top(child);
                }
            }
            "file_scoped_namespace_declaration" => {}
            "preproc_if" | "preproc_else" | "preproc_elif" | "preproc_region" => {
                for child in kids(node) {
                    self.top(child);
                }
            }
            _ => {
                self.go(node);
            }
        }
    }

    /// A local function can be called before it is written.
    pub fn announce(&mut self, node: Node) {
        if node.kind() != "local_function_statement" {
            return;
        }
        let Some(name) = field(node, "name").map(|n| self.text(n)) else {
            return;
        };
        let list = field(node, "parameters").map(|p| params(p, self.source));
        let list = list.unwrap_or_default();
        let list = list.iter().map(|p| self.resolve(&p.ty)).collect();
        let result = field(node, "type").map_or(Ty::Unknown, |t| self.type_of(t));
        self.bind(name, Ty::Fn(list, Box::new(result)));
        if let Some(def) = self.reader.starts.get(&node.start_byte()) {
            self.near.push((name, *def));
        }
    }

    /// Goes into a type with a state of its own.
    fn within(&mut self, def: Option<u32>, body: Option<Node>, node: Node) {
        let Some(def) = def else { return };
        let id = self.all.first((self.file, def));
        let (this, own) = self.all.this(id);
        let mut names = self.names.clone();
        names.extend(own);
        let before = (
            self.inside.replace(id),
            std::mem::replace(&mut self.this, this),
            std::mem::replace(&mut self.names, names),
            self.from.replace(def),
        );
        // Locals of the function around stay in reach of an anonymous class.
        self.scopes.push(HashMap::new());
        for part in kids(node) {
            // `class A(int x) : B(Parse(x))`
            if part.kind() == "base_list" {
                for list in kids(part) {
                    let list = match list.kind() {
                        "argument_list" => Some(list),
                        "primary_constructor_base_type" => {
                            kids(list).into_iter().find(|n| n.kind() == "argument_list")
                        }
                        _ => None,
                    };
                    if let Some(list) = list {
                        self.given(list);
                    }
                }
            }
        }
        for member in body.map(kids).unwrap_or_default() {
            self.member(member);
        }
        self.scopes.pop();
        (self.inside, self.this, self.names, self.from) = before;
    }

    fn member(&mut self, node: Node) {
        let def = self.reader.starts.get(&node.start_byte()).copied();
        match node.kind() {
            "method_declaration"
            | "constructor_declaration"
            | "compact_constructor_declaration"
            | "operator_declaration"
            | "conversion_operator_declaration"
            | "destructor_declaration" => {
                self.function(node, def);
            }
            "property_declaration" | "indexer_declaration" | "event_declaration" => {
                let from = def.or(self.from);
                let before = std::mem::replace(&mut self.from, from);
                let ty = field(node, "type").map_or(Ty::Unknown, |t| self.type_of(t));
                self.scoped(|walk| {
                    if let Some(list) = field(node, "parameters") {
                        walk.parameters(list);
                    }
                    walk.bind("value", ty);
                    for part in ["accessors", "value"] {
                        if let Some(part) = field(node, part) {
                            walk.go(part);
                        }
                    }
                });
                self.from = before;
            }
            "enum_body_declarations" | "preproc_if" | "preproc_elif" | "preproc_else" => {
                for child in kids(node) {
                    self.member(child);
                }
            }
            "enum_constant" => {
                if let Some(list) = field(node, "arguments") {
                    let given = self.given(list);
                    if let Ty::Own(id, args) = self.this.clone() {
                        if let Some(name) = field(node, "name") {
                            self.construct(name, id, &args, given);
                        }
                    }
                }
                if let Some(body) = field(node, "body") {
                    let def = self.reader.types.get(&body.start_byte()).copied();
                    self.within(def, Some(body), node);
                }
            }
            _ => self.scoped(|walk| {
                walk.go(node);
            }),
        }
    }

    fn parameters(&mut self, list: Node) {
        for one in params(list, self.source) {
            if let Some(name) = one.name {
                let ty = self.resolve(&one.ty);
                self.bind(name, ty);
            }
        }
    }

    fn function(&mut self, node: Node, def: Option<u32>) {
        let from = def.or(self.from);
        let before = (std::mem::replace(&mut self.from, from), self.names.clone());
        let all = self.all;
        if let Some(func) = def.and_then(|d| all.func((self.file, d))) {
            all.open(&func.generics, self.at(), &mut self.names);
        }
        self.scoped(|walk| {
            if let Some(list) = field(node, "parameters") {
                walk.parameters(list);
            }
            for part in kids(node) {
                if part.kind() == "constructor_initializer" {
                    let parent = part.child(1).is_some_and(|word| walk.text(word) == "base");
                    let list = kids(part).into_iter().find(|n| n.kind() == "argument_list");
                    if let (Some(word), Some(list)) = (part.child(1), list) {
                        walk.chained(word, parent, list);
                    }
                }
            }
            if let Some(body) = field(node, "body") {
                walk.owed = def.and_then(|d| {
                    let func = all.func((walk.file, d))?;
                    Some(walk.resolve(&func.result)).filter(Ty::is_known)
                });
                walk.go(body);
                walk.owed = None;
            }
        });
        (self.from, self.names) = before;
    }

    /// `super(…)`, `this(…)`, `: base(…)`.
    fn chained(&mut self, word: Node, parent: bool, list: Node) {
        let given = self.given(list);
        let target = match parent {
            false => Some(self.this.clone()),
            true => {
                let parents = self.all.parents(&self.this).into_iter();
                parents.into_iter().find(|p| match p {
                    Ty::Own(id, _) => !self.all.is_interface(*id),
                    _ => true,
                })
            }
        };
        match target {
            Some(Ty::Own(id, args)) => {
                self.construct(word, id, &args, given);
            }
            _ => {
                self.lambdas(&given, &[], 0);
            }
        }
    }

    /// Notes a constructor call: the constructor, or the type where it declares none.
    fn construct(&mut self, node: Node, id: Id, args: &[Ty], given: Given) -> Ty {
        let all = self.all;
        let id = all.first(id);
        let names = all.given(id, args);
        let Some(name) = all.ty(id).map(|t| t.name.clone()) else {
            return Ty::Unknown;
        };
        let own = all.methods.get(&id).and_then(|m| m.get(&name));
        let own = own.into_iter().flatten().copied();
        let own: Vec<Id> = own
            // `static Shop()` runs by itself.
            .filter(|m| {
                all.func(*m)
                    .is_some_and(|f| f.marks.makes && !f.marks.fixed)
            })
            .collect();
        let found: Vec<(Id, Names)> = own.iter().map(|m| (*m, names.clone())).collect();
        let picked = all.pick(found, &given.types, &given.names, 0);
        let picked = self.settle(&given, picked, 0);
        self.lambdas(&given, &picked, 0);
        let mut to: Vec<Id> = picked.iter().map(|p| p.0).collect();
        if to.is_empty() {
            // One without parameters is there when none is written; otherwise the arguments fit none that is read.
            to = match own.is_empty() || given.nodes.is_empty() {
                true => vec![id],
                false => own,
            };
        }
        // `new Shop<>(…)` takes its type arguments from the constructor's.
        let mut args = args.to_vec();
        if args.is_empty() {
            if let Some((func, _)) = picked.first() {
                let (_, open) = all.this(id);
                let mut learned = Names::new();
                for (index, ty) in given.types.iter().enumerate() {
                    all.learn(&all.param(*func, index, &open), ty, &mut learned);
                }
                let own = all.ty(id).map(|t| &t.generics[..]).unwrap_or_default();
                args = own
                    .iter()
                    .map(|g| learned.remove(&g.0).unwrap_or(Ty::Unknown))
                    .collect();
            }
        }
        self.one_of(node, to);
        if let Some(site) = self.sites.last_mut() {
            site.name = name;
        }
        Ty::Own(id, args)
    }

    /// Types of the arguments. A lambda counts by its parameters until the callee is known.
    fn given<'t>(&mut self, list: Node<'t>) -> Given<'t>
    where
        'a: 't,
    {
        let mut nodes = Vec::new();
        let mut names = Vec::new();
        let mut types = Vec::new();
        for mut node in kids(list) {
            let mut called = None;
            if node.kind() == "argument" {
                let name = field(node, "name");
                let value = kids(node).into_iter().find(|n| Some(*n) != name);
                // `this` has no node of its own kind.
                let value = value.or_else(|| node.child(node.child_count().saturating_sub(1)));
                let Some(value) = value else { continue };
                node = value;
                called = name.map(|n| self.text(n));
            }
            if node.kind() == "comment" || node.kind().ends_with("_comment") {
                continue;
            }
            let ty = match LAMBDAS.contains(&node.kind()) {
                true => {
                    let names = self.lambda_names(node);
                    let takes = names.iter().map(|(_, ty)| self.resolve(ty)).collect();
                    Ty::Fn(takes, Box::new(Ty::Unknown))
                }
                false if node.kind() == "null_literal" => Ty::ext(NULL, Vec::new()),
                false => self.go(node),
            };
            nodes.push(node);
            types.push(ty);
            names.push(called);
        }
        Given {
            nodes,
            types,
            names,
        }
    }

    fn lambda_names(&self, node: Node) -> Vec<(&'a str, Written)> {
        let Some(list) = field(node, "parameters") else {
            return Vec::new();
        };
        match list.kind() {
            "formal_parameters" | "parameter_list" => params(list, self.source)
                .into_iter()
                .filter_map(|p| Some((p.name?, p.ty)))
                .collect(),
            "inferred_parameters" => kids(list)
                .into_iter()
                .map(|n| (self.text(n), Written::Unknown))
                .collect(),
            _ => vec![(self.text(list), Written::Unknown)],
        }
    }

    /// Goes into the lambdas among the arguments, now that it is known what they are for.
    fn lambdas(&mut self, given: &Given, picked: &[(Id, Names)], skip: usize) -> Vec<Ty> {
        let mut types = given.types.clone();
        let all = self.all;
        for (index, node) in given.nodes.iter().enumerate() {
            if !LAMBDAS.contains(&node.kind()) {
                continue;
            }
            let wanted = match picked.first() {
                Some((func, own)) => {
                    // What the other arguments say about the type parameters holds for the lambda too.
                    let mut learned = own.clone();
                    if let Some(info) = all.func(*func) {
                        let mut found = Names::new();
                        for (at, ty) in types
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| !matches!(t, Ty::Fn(..)))
                        {
                            let called = given.names.get(at).copied().flatten();
                            if let Some(place) = Classes::<SHARP>::place(info, called, at, skip) {
                                all.learn(&all.param(*func, place, own), ty, &mut found);
                            }
                        }
                        for (name, _) in &info.generics {
                            learned.insert(name.clone(), found.remove(name).unwrap_or(Ty::Unknown));
                        }
                    }
                    let called = given.names.get(index).copied().flatten();
                    let place = all.func(*func);
                    let place = place.and_then(|f| Classes::<SHARP>::place(f, called, index, skip));
                    place.map_or(Ty::Unknown, |place| all.param(*func, place, &learned))
                }
                None => Ty::Unknown,
            };
            let receives = match &wanted {
                Ty::Unknown => std::mem::take(&mut self.awaited),
                wanted => self.receives(wanted),
            };
            types[index] = self.lambda(*node, receives);
        }
        types
    }

    /// Of several methods that fit, those that the lambdas among the arguments leave: by what they hand back.
    fn settle(&mut self, given: &Given, picked: Vec<(Id, Names)>, skip: usize) -> Vec<(Id, Names)> {
        let lambda = |n: &&Node| LAMBDAS.contains(&n.kind());
        if !(2..=12).contains(&picked.len())
            || self.trying > 1
            || !given.nodes.iter().any(|n| lambda(&n))
        {
            return picked;
        }
        self.trying += 1;
        let (mut best, mut most) = (Vec::new(), 0);
        for one in &picked {
            // Its calls are noted once it is known which one is meant.
            let (count, awaited) = (self.sites.len(), self.awaited.clone());
            let types = self.lambdas(given, std::slice::from_ref(one), skip);
            self.sites.truncate(count);
            self.awaited = awaited;
            let mut score = Some(0);
            for (index, node) in given.nodes.iter().enumerate().filter(|(_, n)| lambda(n)) {
                let Ty::Fn(_, result) = &types[index] else {
                    continue;
                };
                let (back, waits) = self.hands(*node);
                let called = given.names.get(index).copied().flatten();
                let func = self.all.func(one.0);
                let place = func.and_then(|f| Classes::<SHARP>::place(f, called, index, skip));
                let wanted = place.map_or(Ty::Unknown, |p| self.all.param(one.0, p, &one.1));
                let fits = self.all.hands_back(back, waits, result, &wanted);
                score = score.zip(fits).map(|(a, b)| a + b);
            }
            let Some(score) = score else { continue };
            if best.is_empty() || score > most {
                (best, most) = (vec![one.clone()], score);
            } else if score == most {
                best.push(one.clone());
            }
        }
        self.trying -= 1;
        match best.is_empty() {
            true => picked,
            false => best,
        }
    }

    /// Whether a lambda hands a value back, as far as it is written, and whether it is `async`.
    fn hands(&self, node: Node) -> (Back, bool) {
        let waits = self.text(node).trim_start().starts_with("async");
        let block = kids(node).into_iter().rfind(|n| n.kind() == "block");
        let body = field(node, "body").or(block);
        let back = match body {
            Some(body) if body.kind() == "block" => match gives(body) {
                Some(true) => Back::Value,
                Some(false) => Back::Nothing,
                None => Back::Either,
            },
            Some(body) => match body.kind() {
                "invocation_expression"
                | "method_invocation"
                | "assignment_expression"
                | "await_expression"
                | "postfix_unary_expression"
                | "update_expression"
                | "object_creation_expression"
                | "conditional_access_expression"
                | "throw_expression"
                | "prefix_unary_expression" => Back::Either,
                _ => Back::Value,
            },
            None => Back::Either,
        };
        (back, waits)
    }

    /// Parameters of the function that a type stands for.
    fn receives(&self, wanted: &Ty) -> Vec<Ty> {
        match wanted {
            Ty::Ext(name, args) => library::handed(name, args).unwrap_or_default(),
            Ty::Own(id, args) => {
                let names = self.all.given(*id, args);
                let Some(method) = self.all.only_method(*id) else {
                    return Vec::new();
                };
                let count = self.all.func(method).map_or(0, |f| f.params.len());
                (0..count)
                    .map(|n| self.all.param(method, n, &names))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn lambda(&mut self, node: Node, receives: Vec<Ty>) -> Ty {
        let list = self.lambda_names(node);
        let types: Vec<Ty> = list
            .iter()
            .enumerate()
            .map(|(at, (_, ty))| match ty {
                Written::Unknown => receives.get(at).cloned().unwrap_or(Ty::Unknown),
                ty => self.resolve(ty),
            })
            .collect();
        self.scopes.push(HashMap::new());
        for ((name, _), ty) in list.iter().zip(&types) {
            self.bind(name, ty.clone());
        }
        let body =
            field(node, "body").or_else(|| kids(node).into_iter().rfind(|n| n.kind() == "block"));
        let mut result = Ty::Unknown;
        let owed = self.owed.take();
        if let Some(body) = body {
            result = self.go(body);
            if body.kind() == "block" {
                result = self.handed_back(body);
            }
        }
        self.owed = owed;
        self.scopes.pop();
        Ty::Fn(types, Box::new(result))
    }

    /// The type a block of a lambda returns: that of its last `return`, where the block ends in one.
    fn handed_back(&mut self, body: Node) -> Ty {
        let last = kids(body)
            .into_iter()
            .rfind(|n| n.kind() == "return_statement");
        let value = last.and_then(|r| kids(r).into_iter().next());
        // Its calls are noted already.
        let count = self.sites.len();
        let ty = value.map_or(Ty::Unknown, |v| self.go(v));
        self.sites.truncate(count);
        ty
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

    fn part(&mut self, node: Node, name: &str) -> Ty {
        field(node, name).map_or(Ty::Unknown, |n| self.go(n))
    }

    fn declare(&mut self, holder: Node) {
        let ty = field(holder, "type").map(|t| written(t, self.source));
        for one in kids(holder) {
            if one.kind() != "variable_declarator" {
                continue;
            }
            let name = field(one, "name");
            let value = field(one, "value").or_else(|| {
                let last = kids(one).into_iter().last();
                last.filter(|l| Some(*l) != name && l.kind() != "bracketed_argument_list")
            });
            let own = match &ty {
                None | Some(Written::Unknown) => None,
                Some(ty) => {
                    let shape = field(one, "dimensions").map_or(0, |d| {
                        self.text(d).bytes().filter(|b| *b == b'[').count().min(8)
                    });
                    let ty = self.resolve(ty);
                    Some((0..shape).fold(ty, |inner, _| Ty::ext("[]", vec![inner])))
                }
            };
            let found = match value {
                Some(value) => self.go_as(value, own.as_ref()),
                None => Ty::Unknown,
            };
            if let Some(name) = name {
                self.bind(self.text(name), own.unwrap_or(found));
            }
        }
    }

    /// An expression where a type is asked for: gives lambdas and `new()` their type.
    fn go_as(&mut self, node: Node, wanted: Option<&Ty>) -> Ty {
        let Some(wanted) = wanted else {
            return self.go(node);
        };
        match node.kind() {
            kind if LAMBDAS.contains(&kind) => {
                let receives = self.receives(wanted);
                self.lambda(node, receives);
                wanted.clone()
            }
            "implicit_object_creation_expression" => {
                let list = kids(node).into_iter().find(|n| n.kind() == "argument_list");
                if let (Some(list), Ty::Own(id, args)) = (list, wanted) {
                    let given = self.given(list);
                    self.construct(node, *id, args, given);
                    for part in kids(node).into_iter().filter(|n| *n != list) {
                        self.go(part);
                    }
                } else {
                    self.children(node);
                }
                wanted.clone()
            }
            _ => self.go(node),
        }
    }

    fn go_inner(&mut self, node: Node) -> Ty {
        match node.kind() {
            kind if TYPES.contains(&kind) => {
                let def = self.reader.types.get(&node.start_byte()).copied();
                // One written in a method is known only from there on; another method may have its own.
                let local = node.parent().is_some_and(|p| p.kind() == "block");
                if let (true, Some(def), Some(name)) = (local, def, field(node, "name")) {
                    let own = Ty::Own(self.all.first((self.file, def)), Vec::new());
                    self.names.insert(arc(self.text(name)), own);
                }
                self.within(def, field(node, "body"), node);
                Ty::Unknown
            }
            "string_literal"
            | "text_block"
            | "verbatim_string_literal"
            | "raw_string_literal"
            | "interpolated_string_expression"
            | "template_expression" => {
                if node.kind().starts_with("inter") || node.kind() == "template_expression" {
                    self.children(node);
                }
                basic("string")
            }
            "character_literal" => basic("char"),
            "true" | "false" | "boolean_literal" => basic("bool"),
            "decimal_integer_literal"
            | "hex_integer_literal"
            | "octal_integer_literal"
            | "binary_integer_literal"
            | "integer_literal" => match self.text(node).ends_with(['l', 'L']) {
                true => basic("long"),
                false => basic("int"),
            },
            "decimal_floating_point_literal" | "hex_floating_point_literal" | "real_literal" => {
                match self.text(node).as_bytes().last() {
                    Some(b'f' | b'F') => basic("float"),
                    Some(b'm' | b'M') => basic("decimal"),
                    _ => basic("double"),
                }
            }
            "collection_expression" => {
                let first = kids(node).into_iter().next().and_then(|n| {
                    let inner = kids(n).into_iter().next();
                    inner
                        .filter(|_| n.kind() == "expression_element")
                        .or(Some(n))
                });
                let count = self.sites.len();
                let item = first.map_or(Ty::Unknown, |n| self.go(n));
                self.sites.truncate(count);
                self.children(node);
                Ty::ext("[]", vec![item])
            }
            "null_literal" => Ty::Unknown,
            "unary_expression"
            | "prefix_unary_expression"
            | "postfix_unary_expression"
            | "update_expression" => {
                let inner = kids(node).into_iter().next();
                let ty = inner.map_or(Ty::Unknown, |n| self.go(n));
                match self.text(node).starts_with('!') {
                    true => basic("bool"),
                    false => ty,
                }
            }
            "this" => self.this.clone(),
            "super" | "base" => self.above(),
            "identifier" => self.name(node),
            "generic_name" => {
                let name = kids(node).into_iter().find(|n| n.kind() == "identifier");
                name.map_or(Ty::Unknown, |n| self.name(n))
            }
            "field_access" | "member_access_expression" => self.access(node),
            "conditional_access_expression" => self.conditional(node),
            "method_invocation" | "invocation_expression" => self.call(node),
            "object_creation_expression" => self.create(node),
            "implicit_object_creation_expression" => {
                self.children(node);
                Ty::Unknown
            }
            "explicit_constructor_invocation" => {
                let (Some(word), Some(list)) =
                    (field(node, "constructor"), field(node, "arguments"))
                else {
                    return Ty::Unknown;
                };
                self.chained(word, word.kind() == "super", list);
                Ty::Unknown
            }
            "method_reference" => self.reference(node),
            "lambda_expression" | "anonymous_method_expression" => self.lambda(node, Vec::new()),
            "array_access" => {
                let on = self.part(node, "array");
                self.part(node, "index");
                library::items(&on)
            }
            "element_access_expression" => {
                let on = self.part(node, "expression");
                self.part(node, "subscript");
                self.indexed(&on)
            }
            "cast_expression" => {
                self.part(node, "value");
                field(node, "type").map_or(Ty::Unknown, |t| self.type_of(t))
            }
            "as_expression" => {
                self.part(node, "left");
                field(node, "right").map_or(Ty::Unknown, |t| self.type_of(t))
            }
            "parenthesized_expression" | "checked_expression" | "ref_expression" => {
                let inner = kids(node).into_iter().next();
                inner.map_or(Ty::Unknown, |n| self.go(n))
            }
            "await_expression" => {
                let inner = kids(node).into_iter().next();
                let ty = inner.map_or(Ty::Unknown, |n| self.go(n));
                library::awaited(&ty)
            }
            "ternary_expression" | "conditional_expression" => {
                self.part(node, "condition");
                let first = self.part(node, "consequence");
                let second = self.part(node, "alternative");
                first.or(|| second)
            }
            "assignment_expression" => {
                let left = field(node, "left");
                let wanted = left.map_or(Ty::Unknown, |l| self.go(l));
                match field(node, "right") {
                    Some(right) if wanted.is_known() => {
                        self.go_as(right, Some(&wanted));
                    }
                    Some(right) => {
                        self.go(right);
                    }
                    None => {}
                }
                wanted
            }
            "binary_expression" => {
                let left = self.part(node, "left");
                let right = self.part(node, "right");
                match field(node, "operator").map(|o| self.text(o)) {
                    Some("==" | "!=" | "<" | "<=" | ">" | ">=" | "&&" | "||") => basic("bool"),
                    Some("+") if [&left, &right].iter().any(|t| **t == basic("string")) => {
                        basic("string")
                    }
                    Some("<<" | ">>" | ">>>" | "??") => left,
                    _ => library::wider(left, right),
                }
            }
            "instanceof_expression" => {
                self.part(node, "left");
                if let (Some(ty), Some(name)) = (field(node, "right"), field(node, "name")) {
                    let ty = self.type_of(ty);
                    self.bind(self.text(name), ty);
                }
                self.part(node, "pattern");
                basic("bool")
            }
            "is_expression" => {
                self.part(node, "left");
                basic("bool")
            }
            "is_pattern_expression" => {
                let on = self.part(node, "expression");
                if let Some(pattern) = field(node, "pattern") {
                    self.pattern(pattern, &on);
                }
                basic("bool")
            }
            "type_pattern"
            | "record_pattern"
            | "record_pattern_component"
            | "declaration_pattern"
            | "recursive_pattern"
            | "var_pattern" => {
                self.pattern(node, &Ty::Unknown);
                Ty::Unknown
            }
            "declaration_expression" => {
                let ty = field(node, "type").map_or(Ty::Unknown, |t| self.type_of(t));
                if let Some(name) = field(node, "name") {
                    self.bind(self.text(name), ty.clone());
                }
                ty
            }
            "local_variable_declaration"
            | "variable_declaration"
            | "field_declaration"
            | "constant_declaration" => {
                let inner = kids(node)
                    .into_iter()
                    .find(|n| n.kind() == "variable_declaration");
                self.declare(inner.unwrap_or(node));
                Ty::Unknown
            }
            "enhanced_for_statement" | "foreach_statement" => {
                let over = field(node, "value").or_else(|| field(node, "right"));
                let name = field(node, "name").or_else(|| field(node, "left"));
                self.scoped(|walk| {
                    let over = over.map_or(Ty::Unknown, |n| walk.go(n));
                    let own = field(node, "type").map(|t| written(t, walk.source));
                    let ty = match own {
                        None | Some(Written::Unknown) => match &over {
                            Ty::Own(..) => walk.own_items(&over),
                            _ => library::items(&over),
                        },
                        Some(ty) => walk.resolve(&ty),
                    };
                    if let Some(name) = name.filter(|n| n.kind() == "identifier") {
                        walk.bind(walk.text(name), ty);
                    }
                    if let Some(body) = field(node, "body") {
                        walk.go(body);
                    }
                });
                Ty::Unknown
            }
            "resource" => {
                let value = field(node, "value").map_or(Ty::Unknown, |v| self.go(v));
                let own = field(node, "type").map(|t| self.type_of(t));
                match field(node, "name") {
                    Some(name) => {
                        let ty = own.filter(Ty::is_known).unwrap_or(value);
                        self.bind(self.text(name), ty);
                    }
                    None => self.children(node),
                }
                Ty::Unknown
            }
            "catch_clause" => {
                self.scoped(|walk| walk.children(node));
                Ty::Unknown
            }
            "catch_formal_parameter" | "catch_declaration" => {
                let ty = field(node, "type").or_else(|| {
                    let list = kids(node).into_iter().find(|n| n.kind() == "catch_type")?;
                    // `A | B e`: what both have in common is not worked out.
                    match &kids(list)[..] {
                        [one] => Some(*one),
                        _ => None,
                    }
                });
                let ty = ty.map_or(Ty::Unknown, |t| self.type_of(t));
                if let Some(name) = field(node, "name") {
                    self.bind(self.text(name), ty);
                }
                Ty::Unknown
            }
            "local_function_statement" => {
                let def = self.reader.starts.get(&node.start_byte()).copied();
                let from = def.or(self.from);
                let before = (self.names.clone(), std::mem::replace(&mut self.from, from));
                let owed = self.owed.take();
                self.scoped(|walk| {
                    if let Some(list) = field(node, "parameters") {
                        walk.parameters(list);
                    }
                    walk.part(node, "body");
                });
                self.owed = owed;
                (self.names, self.from) = before;
                Ty::Unknown
            }
            "return_statement" | "arrow_expression_clause" if self.owed.is_some() => {
                let owed = self.owed.clone();
                let inner = kids(node).into_iter().next();
                inner.map_or(Ty::Unknown, |n| self.go_as(n, owed.as_ref()))
            }
            "arrow_expression_clause" | "expression_statement" => {
                let inner = kids(node).into_iter().next();
                inner.map_or(Ty::Unknown, |n| self.go(n))
            }
            "block" | "constructor_body" => {
                self.scopes.push(HashMap::new());
                let near = self.near.len();
                for child in kids(node) {
                    self.announce(child);
                }
                self.children(node);
                self.near.truncate(near);
                self.scopes.pop();
                Ty::Unknown
            }
            "for_statement"
            | "using_statement"
            | "try_with_resources_statement"
            | "switch_rule"
            | "switch_block_statement_group"
            | "switch_section"
            | "switch_expression_arm"
            | "fixed_statement" => {
                self.scoped(|walk| walk.children(node));
                Ty::Unknown
            }
            "switch_expression" => {
                self.children(node);
                Ty::Unknown
            }
            "query_expression" => {
                self.query(node);
                Ty::Unknown
            }
            "array_creation_expression" => {
                self.children_after(node, "type");
                let item = field(node, "type").map_or(Ty::Unknown, |t| self.type_of(t));
                match item {
                    array @ Ty::Ext(..) if SHARP => array,
                    item => Ty::ext("[]", vec![item]),
                }
            }
            "implicit_array_creation_expression" => {
                let mut item = Ty::Unknown;
                for one in kids(node).into_iter().flat_map(kids) {
                    let ty = self.go(one);
                    item = item.or(|| ty);
                }
                Ty::ext("[]", vec![item])
            }
            "class_literal" => {
                let of = kids(node).into_iter().next();
                let of = of.map_or(Ty::Unknown, |n| self.type_of(n));
                Ty::ext("Class", vec![of])
            }
            "typeof_expression" => basic("Type"),
            "sizeof_expression" => basic("int"),
            "default_expression" => field(node, "type").map_or(Ty::Unknown, |t| self.type_of(t)),
            "tuple_expression" => {
                let given = self.given(node);
                let fields = given.types.into_iter().enumerate();
                let fields = fields.map(|(at, ty)| (arc(&format!("Item{}", at + 1)), ty));
                Ty::Record(fields.collect(), Vec::new())
            }
            "marker_annotation" | "annotation" | "attribute_list" | "modifiers" | "modifier" => {
                Ty::Unknown
            }
            kind if kind.ends_with("comment") || kind.ends_with("_type") => Ty::Unknown,
            _ => {
                self.children(node);
                Ty::Unknown
            }
        }
    }

    fn children_after(&mut self, node: Node, skip: &str) {
        let skip = field(node, skip);
        for child in kids(node) {
            if Some(child) != skip {
                self.go(child);
            }
        }
    }

    /// `from order in orders where order.Open() select order.Total()`
    fn query(&mut self, node: Node) {
        self.scoped(|walk| {
            for clause in kids(node) {
                if clause.kind() == "from_clause" {
                    let name = field(clause, "name");
                    let ty = field(clause, "type").map(|t| walk.type_of(t));
                    let over = kids(clause).into_iter().rfind(|n| Some(*n) != name);
                    let over = over.map_or(Ty::Unknown, |n| walk.go(n));
                    let item = ty.unwrap_or_else(|| library::items(&over));
                    if let Some(name) = name {
                        walk.bind(walk.text(name), item);
                    }
                } else {
                    walk.go(clause);
                }
            }
        });
    }

    fn pattern(&mut self, node: Node, on: &Ty) {
        match node.kind() {
            "type_pattern" | "record_pattern_component" => {
                let parts = kids(node);
                if let [ty, .., name] = &parts[..] {
                    let ty = self.type_of(*ty);
                    self.bind(self.text(*name), ty);
                }
            }
            "declaration_pattern" | "recursive_pattern" => {
                let ty = field(node, "type").map_or_else(|| on.clone(), |t| self.type_of(t));
                if let Some(name) = field(node, "name") {
                    self.bind(self.text(name), ty.clone());
                }
                for part in kids(node) {
                    if part.kind() != "property_pattern_clause" {
                        continue;
                    }
                    for sub in kids(part) {
                        // `{ Order: { } order }`
                        let inner = kids(sub);
                        let name = inner.first().filter(|_| inner.len() > 1);
                        let member = name.and_then(|n| {
                            let name = kids(*n).first().copied().unwrap_or(*n);
                            self.all.field(&ty, self.text(name))
                        });
                        if let Some(last) = inner.last() {
                            self.pattern(*last, &member.unwrap_or(Ty::Unknown));
                        }
                    }
                }
            }
            "var_pattern" => {
                if let Some(name) = field(node, "name") {
                    self.bind(self.text(name), on.clone());
                }
            }
            "and_pattern" | "or_pattern" | "negated_pattern" | "parenthesized_pattern" => {
                for part in kids(node) {
                    self.pattern(part, on);
                }
            }
            kind if kind.ends_with("_pattern")
                || kind.ends_with("_clause")
                || kind == "record_pattern_body" =>
            {
                for part in kids(node) {
                    self.pattern(part, &Ty::Unknown);
                }
            }
            "identifier" | "type_identifier" | "generic_type" | "qualified_name" => {}
            _ => {
                self.go(node);
            }
        }
    }

    fn above(&self) -> Ty {
        let mut parents = self.all.parents(&self.this);
        // The class before the interfaces.
        let class = parents
            .iter()
            .position(|p| matches!(p, Ty::Own(id, _) if !self.all.is_interface(*id)));
        match class {
            Some(at) => parents.swap_remove(at),
            None if parents.is_empty() => basic("object"),
            None => parents.swap_remove(0),
        }
    }

    /// Types around, the innermost first, each as its own methods see it.
    fn around(&self) -> Vec<Ty> {
        let mut out = Vec::new();
        let mut at = self.inside;
        while let Some(id) = at.filter(|_| out.len() < 32) {
            out.push(match out.is_empty() {
                true => self.this.clone(),
                false => self.all.this(id).0,
            });
            at = self.all.outer.get(&id).copied();
        }
        out
    }

    /// Items of a project's own collection: what its `iterator` or `GetEnumerator` goes over.
    fn own_items(&self, ty: &Ty) -> Ty {
        for parent in self.all.line(ty) {
            if let Ty::Ext(name, args) = &parent {
                if library::holds_items(name) && !args.is_empty() {
                    return args[0].clone();
                }
            }
        }
        Ty::Unknown
    }

    fn indexed(&self, on: &Ty) -> Ty {
        match on {
            Ty::Own(..) => {
                let own = self.all.field(on, "this[]");
                own.unwrap_or_else(|| self.own_items(on))
            }
            _ => library::index(on),
        }
    }

    /// Names brought in by `import static` and `using static`.
    fn imported(&self, name: &str) -> impl Iterator<Item = Ty> + '_ {
        let decl = &self.all.files[self.file as usize];
        let imports = decl.imports.iter().chain(&self.all.everywhere);
        let name = name.to_owned();
        imports
            .filter(|i| i.fixed)
            .filter_map(move |import: &Import| {
                let owner = match SHARP || import.all {
                    true => &import.path[..],
                    false => {
                        let (last, owner) = import.path.split_last()?;
                        (**last == *name).then_some(owner)?
                    }
                };
                match self.all.qualified(owner, 0) {
                    Some(Named::Own(id)) => Some(Ty::Own(id, Vec::new())),
                    _ => None,
                }
            })
    }

    /// Is a name brought in from a library by a static import?
    fn imported_from_outside(&self, name: &str) -> bool {
        let decl = &self.all.files[self.file as usize];
        decl.imports.iter().any(|i| {
            let named = SHARP || i.all || i.path.last().is_some_and(|l| &**l == name);
            let owner = match SHARP || i.all {
                true => &i.path[..],
                false => &i.path[..i.path.len().saturating_sub(1)],
            };
            i.fixed && named && !matches!(self.all.qualified(owner, 0), Some(Named::Own(_)))
        })
    }

    /// The value of a name: a local, a field of a type around, or an imported one.
    fn value(&self, name: &str) -> Option<Ty> {
        if let Some(ty) = self.local(name) {
            return Some(ty.clone());
        }
        let around = self.around();
        if let Some(ty) = around.iter().find_map(|ty| self.all.field(ty, name)) {
            return Some(ty);
        }
        self.imported(name).find_map(|ty| self.all.field(&ty, name))
    }

    fn name(&mut self, node: Node) -> Ty {
        let name = self.text(node);
        if let Some(ty) = self.value(name) {
            return ty;
        }
        // C#: a method handed over by its name.
        if SHARP {
            for ty in self.around() {
                let methods = self.all.methods(&ty, name);
                if !methods.found.is_empty() {
                    return self.handed_over(node, methods);
                }
            }
        }
        match self.all.find(&[arc(name)], self.at(), 0) {
            // A type, before one of its static members.
            Named::Own(id) => Ty::Own(id, Vec::new()),
            Named::Outside if name.starts_with(|c: char| c.is_uppercase()) => {
                Ty::ext(plain(name), Vec::new())
            }
            _ => Ty::Unknown,
        }
    }

    fn handed_over(&mut self, node: Node, methods: Methods) -> Ty {
        let (first, names) = methods.found[0].clone();
        let params = self.all.func(first).map_or(0, |f| f.params.len());
        let params = (0..params)
            .map(|n| self.all.param(first, n, &names))
            .collect();
        let result = self.all.returned(first, &names, &[], &[], 0);
        let ids = methods.found.into_iter().map(|f| f.0).collect();
        self.site(node, ids, Bound::Known, Use::Value);
        Ty::Fn(params, Box::new(result))
    }

    /// `a.b.C` as a type, where its first name is no value.
    fn as_type(&self, node: Node) -> Option<Ty> {
        let mut path = Vec::new();
        let mut at = node;
        loop {
            match at.kind() {
                "identifier" | "generic_name" => {
                    path.push(dotted(at, self.source).into_iter().next()?);
                    break;
                }
                "predefined_type" => return Some(self.type_of(at)),
                "field_access" => {
                    path.push(arc(self.text(field(at, "field")?)));
                    at = field(at, "object")?;
                }
                "member_access_expression" => {
                    let name = field(at, "name")?;
                    path.push(dotted(name, self.source).into_iter().next()?);
                    at = field(at, "expression")?;
                }
                "alias_qualified_name" => {
                    path.push(arc(self.text(field(at, "name")?)));
                    break;
                }
                _ => return None,
            }
        }
        path.reverse();
        if self.value(&path[0]).is_some() {
            return None;
        }
        if let ([name], Some(Ty::Own(..))) = (&path[..], self.names.get(&path[0])) {
            return self.names.get(name).cloned();
        }
        let generic = match node.kind() {
            "generic_name" => Some(node),
            _ => field(node, "name").filter(|n| n.kind() == "generic_name"),
        };
        let args = generic.map_or_else(Vec::new, |n| self.explicit(n));
        if let (Some(last), true) = (path.last_mut(), SHARP && !args.is_empty()) {
            *last = keyed::<SHARP>(last, args.len());
        }
        match self.all.find(&path, self.at(), 0) {
            Named::Own(id) => Some(Ty::Own(id, args)),
            Named::Outside => {
                let last = path.last()?.split('`').next()?;
                // `Shape.ROUND` is a value.
                let constant = last.len() > 1 && !last.contains(|c: char| c.is_lowercase());
                if path.len() > 1 && (constant || last == "NaN") {
                    return None;
                }
                last.starts_with(|c: char| c.is_uppercase())
                    .then(|| Ty::ext(plain(last), args))
            }
            Named::Unknown => None,
        }
    }

    /// The value or type before a dot.
    fn holder(&mut self, node: Node) -> Ty {
        match self.as_type(node) {
            Some(ty) => ty,
            None => self.go(node),
        }
    }

    fn access(&mut self, node: Node) -> Ty {
        let (on, name) = match node.kind() {
            "field_access" => (field(node, "object"), field(node, "field")),
            _ => (field(node, "expression"), field(node, "name")),
        };
        let (Some(on), Some(name)) = (on, name) else {
            return Ty::Unknown;
        };
        if name.kind() == "this" {
            return self.holder(on);
        }
        if self.as_type(on).is_none() {
            if let Some(ty) = self.as_type(node) {
                return ty;
            }
        }
        let on = self.holder(on);
        self.member_value(name, &on)
    }

    fn member_value(&mut self, name: Node, on: &Ty) -> Ty {
        let word_at = kids(name)
            .into_iter()
            .find(|n| n.kind() == "identifier")
            .unwrap_or(name);
        let word = self.text(word_at);
        if let Some(ty) = self.all.field(on, word) {
            return ty;
        }
        if SHARP {
            let methods = self.all.methods(on, word);
            if !methods.found.is_empty() {
                return self.handed_over(word_at, methods);
            }
        }
        match on {
            Ty::Own(id, _) => match self.all.nested(*id, word, 0) {
                Some(id) => Ty::Own(id, Vec::new()),
                None if missing(&self.all.methods(on, word)) == Bound::External => outside(),
                None => Ty::Unknown,
            },
            Ty::Record(..) => Ty::Unknown,
            // A constant of a library's type is most often one of its values.
            Ty::Ext(holder, _) => match library::field(on, word) {
                ty if ty == outside() && word.starts_with(|c: char| c.is_ascii_uppercase()) => {
                    hinted(holder)
                }
                ty => ty,
            },
            _ => library::field(on, word),
        }
    }

    /// What is there once it is known not to be missing.
    fn sure(ty: Ty) -> Ty {
        match &ty {
            Ty::Ext(name, inner) if &**name == library::MAYBE => {
                inner.first().cloned().unwrap_or(Ty::Unknown)
            }
            _ => ty,
        }
    }

    /// `a?.B`, `a?[0]`
    fn conditional(&mut self, node: Node) -> Ty {
        let on = Self::sure(self.part(node, "condition"));
        for part in kids(node) {
            match part.kind() {
                "member_binding_expression" => {
                    if let Some(name) = field(part, "name") {
                        return self.member_value(name, &on);
                    }
                }
                "element_binding_expression" => {
                    self.children(part);
                    return self.indexed(&on);
                }
                _ => {}
            }
        }
        Ty::Unknown
    }

    fn create(&mut self, node: Node) -> Ty {
        let Some(ty) = field(node, "type") else {
            self.children(node);
            return Ty::Unknown;
        };
        let list = field(node, "arguments");
        let mut whole = self.type_of(ty);
        // `outer.new Inner()`
        for part in kids(node) {
            if Some(part) != list && part != ty && part.kind() != "class_body" && !SHARP {
                let on = self.go(part);
                if let (Ty::Own(id, _), false) = (&on, matches!(whole, Ty::Own(..))) {
                    if let Some(inner) = self.all.nested(*id, self.text(ty), 0) {
                        whole = Ty::Own(inner, Vec::new());
                    }
                }
            }
        }
        let name = match ty.kind() {
            "generic_type" | "generic_name" => kids(ty).into_iter().next().unwrap_or(ty),
            _ => ty,
        };
        let given = match list {
            Some(list) => self.given(list),
            None => Given {
                nodes: Vec::new(),
                types: Vec::new(),
                names: Vec::new(),
            },
        };
        match &whole {
            Ty::Own(id, args) => {
                let interface = self.all.is_interface(*id);
                if interface {
                    // `new Visitor() { … }` calls no constructor of the project.
                    self.lambdas(&given, &[], 0);
                } else {
                    whole = self.construct(name, *id, args, given);
                }
            }
            other => {
                let external = other.is_known();
                self.lambdas(&given, &[], 0);
                let bound = match external {
                    true => Bound::External,
                    false => Bound::Unknown,
                };
                let word = dotted(ty, self.source).pop();
                self.site(name, Vec::new(), bound, Use::Call);
                if let (Some(site), Some(word)) = (self.sites.last_mut(), word) {
                    site.name = word;
                }
            }
        }
        if let Some(body) = kids(node).into_iter().find(|n| n.kind() == "class_body") {
            let def = self.reader.types.get(&body.start_byte()).copied();
            self.within(def, Some(body), body);
        }
        if let Some(list) = field(node, "initializer") {
            self.initializer(list, &whole);
        }
        whole
    }

    /// `new Order { Lines = Read(), Total = 3 }`
    fn initializer(&mut self, list: Node, on: &Ty) {
        for one in kids(list) {
            if one.kind() == "assignment_expression" {
                let name = field(one, "left").filter(|l| l.kind() == "identifier");
                let wanted = name.and_then(|n| self.all.field(on, self.text(n)));
                if let Some(right) = field(one, "right") {
                    match (right.kind(), wanted) {
                        ("initializer_expression", Some(inner)) => self.initializer(right, &inner),
                        (_, wanted) => {
                            self.go_as(right, wanted.as_ref());
                        }
                    }
                }
            } else {
                // `new Rules { r => r.For(1) }` hands each to `Add`.
                let add = LAMBDAS
                    .contains(&one.kind())
                    .then(|| self.all.methods(on, "Add").found);
                let wanted = match add.as_deref() {
                    Some([(id, names)]) => {
                        let mut names = names.clone();
                        for (name, _) in self
                            .all
                            .func(*id)
                            .map(|f| &f.generics[..])
                            .unwrap_or_default()
                        {
                            names.insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
                        }
                        Some(self.all.param(*id, 0, &names))
                    }
                    _ => None,
                };
                self.go_as(one, wanted.as_ref());
            }
        }
    }

    /// `Shop::total`, `this::total`, `Shop::new`
    fn reference(&mut self, node: Node) -> Ty {
        let parts = kids(node);
        let Some(on) = parts.first().copied() else {
            return Ty::Unknown;
        };
        let new = (0..node.child_count())
            .filter_map(|n| node.child(n))
            .find(|c| c.kind() == "new");
        let ty = match on.kind() {
            "super" => self.above(),
            kind if kind.ends_with("type")
                || kind == "type_identifier"
                || kind == "scoped_type_identifier" =>
            {
                self.type_of(on)
            }
            _ => self.holder(on),
        };
        if let Some(new) = new {
            if let Ty::Own(id, args) = &ty {
                let id = self.all.first(*id);
                let name = self.all.ty(id).map(|t| t.name.clone());
                let own = name
                    .as_ref()
                    .and_then(|n| self.all.methods.get(&id)?.get(n))
                    .cloned();
                self.site(
                    new,
                    own.unwrap_or_else(|| vec![id]),
                    Bound::Known,
                    Use::Value,
                );
                if let (Some(site), Some(name)) = (self.sites.last_mut(), name) {
                    site.name = name;
                }
                return Ty::Fn(Vec::new(), Box::new(Ty::Own(id, args.clone())));
            }
            return Ty::Unknown;
        }
        let Some(name) = parts.last().copied().filter(|n| *n != on) else {
            return Ty::Unknown;
        };
        let methods = self.all.methods(&ty, self.text(name));
        if methods.found.is_empty() {
            let bound = missing(&methods);
            self.site(name, Vec::new(), bound, Use::Value);
            return Ty::Unknown;
        }
        self.handed_over(name, methods)
    }

    fn call(&mut self, node: Node) -> Ty {
        let Some(list) = field(node, "arguments") else {
            self.children(node);
            return Ty::Unknown;
        };
        if !SHARP {
            let Some(name) = field(node, "name") else {
                return Ty::Unknown;
            };
            let explicit = field(node, "type_arguments").map(kids).unwrap_or_default();
            let explicit = explicit.into_iter().map(|a| self.type_of(a)).collect();
            // `Outer.super.run()`: the parent of the one named, close enough to this one's.
            let through = kids(node)
                .into_iter()
                .any(|n| n.kind() == "super" && Some(n) != field(node, "object"));
            return match field(node, "object") {
                Some(on) => {
                    let on = match through {
                        true => match self.as_type(on) {
                            Some(ty) if self.all.parents(&self.this).contains(&ty) => ty,
                            _ => self.above(),
                        },
                        false => self.holder(on),
                    };
                    self.call_on(name, &on, list, explicit)
                }
                None => self.call_name(name, list, explicit),
            };
        }
        let Some(mut callee) = field(node, "function") else {
            return Ty::Unknown;
        };
        while callee.kind() == "parenthesized_expression" {
            match kids(callee).first() {
                Some(inner) => callee = *inner,
                None => break,
            }
        }
        match callee.kind() {
            "identifier" | "generic_name" => {
                let explicit = self.explicit(callee);
                let name = kids(callee)
                    .into_iter()
                    .find(|n| n.kind() == "identifier")
                    .unwrap_or(callee);
                self.call_name(name, list, explicit)
            }
            "member_access_expression" => {
                let (Some(on), Some(name)) = (field(callee, "expression"), field(callee, "name"))
                else {
                    return Ty::Unknown;
                };
                let on = self.holder(on);
                let explicit = self.explicit(name);
                let name = kids(name)
                    .into_iter()
                    .find(|n| n.kind() == "identifier")
                    .unwrap_or(name);
                self.call_on(name, &on, list, explicit)
            }
            "conditional_access_expression" => {
                let on = self.part(callee, "condition");
                let binding = kids(callee)
                    .into_iter()
                    .find(|n| n.kind() == "member_binding_expression");
                let Some(name) = binding.and_then(|b| field(b, "name")) else {
                    self.go(list);
                    return Ty::Unknown;
                };
                let explicit = self.explicit(name);
                let name = kids(name)
                    .into_iter()
                    .find(|n| n.kind() == "identifier")
                    .unwrap_or(name);
                self.call_on(name, &on, list, explicit)
            }
            _ => {
                let on = self.go(callee);
                let given = self.given(list);
                self.lambdas(&given, &[], 0);
                self.invoked(&on)
            }
        }
    }

    fn explicit(&self, name: Node) -> Vec<Ty> {
        if name.kind() != "generic_name" {
            return Vec::new();
        }
        let list = kids(name)
            .into_iter()
            .find(|n| n.kind() == "type_argument_list");
        let list = list.map(kids).unwrap_or_default();
        list.into_iter().map(|a| self.type_of(a)).collect()
    }

    /// The result of calling a value: a delegate, a function that was handed over.
    fn invoked(&self, on: &Ty) -> Ty {
        match on {
            Ty::Fn(_, result) => (**result).clone(),
            Ty::Ext(name, args) => match (&**name, args.last()) {
                ("Func", Some(last)) => last.clone(),
                ("Action", _) => basic("void"),
                _ => library::opaque(on),
            },
            Ty::Own(id, args) => {
                let names = self.all.given(*id, args);
                let method = self.all.only_method(*id);
                method.map_or(Ty::Unknown, |m| self.all.returned(m, &names, &[], &[], 0))
            }
            _ => Ty::Unknown,
        }
    }

    /// `total(order)`: a method of a type around, or an imported one.
    fn call_name(&mut self, name: Node, list: Node, explicit: Vec<Ty>) -> Ty {
        let word = self.text(name);
        if SHARP {
            if word == "nameof" {
                return basic("string");
            }
            if let Some(on) = self.local(word).cloned() {
                let given = self.given(list);
                // What a lambda that is handed to a function of the function is given.
                let first = given.nodes.iter().position(|n| LAMBDAS.contains(&n.kind()));
                if let (Ty::Fn(takes, _), Some(first)) = (&on, first) {
                    self.awaited = takes
                        .get(first)
                        .map_or_else(Vec::new, |ty| self.receives(ty));
                }
                self.lambdas(&given, &[], 0);
                self.awaited.clear();
                let near = self.near.iter().rfind(|(n, _)| *n == word);
                match near.filter(|_| matches!(on, Ty::Fn(..))) {
                    Some(&(_, def)) => {
                        self.site(name, vec![(self.file, def)], Bound::Known, Use::Call);
                    }
                    None => self.site(name, Vec::new(), Bound::External, Use::Call),
                }
                return self.invoked(&on);
            }
        }
        let given = self.given(list);
        let mut last = Methods::default();
        for ty in self.around() {
            let methods = self.all.methods(&ty, word);
            if !methods.found.is_empty() {
                return self.finish(name, methods, given, explicit, None);
            }
            last.outside |= methods.outside;
            last.unknown |= methods.unknown;
        }
        // Several static imports can bring in methods of one name; the arguments choose among all.
        let imported: Vec<Ty> = self.imported(word).collect();
        let mut all = Methods::default();
        for ty in imported {
            for one in self.all.methods(&ty, word).found {
                if !all.found.iter().any(|(id, _)| *id == one.0) {
                    all.found.push(one);
                }
            }
        }
        if !all.found.is_empty() {
            return self.finish(name, all, given, explicit, None);
        }
        if SHARP {
            if let Some(on) = self.value(word) {
                self.lambdas(&given, &[], 0);
                self.site(name, Vec::new(), Bound::External, Use::Call);
                return self.invoked(&on);
            }
        }
        last.outside |= self.imported_from_outside(word);
        if !SHARP && word == "getClass" && given.nodes.is_empty() {
            self.site(name, Vec::new(), Bound::External, Use::Call);
            return Ty::ext("Class", vec![self.this.clone()]);
        }
        let types = self.lambdas(&given, &[], 0);
        let bound = missing(&last);
        self.site(name, Vec::new(), bound, Use::Call);
        match bound {
            // From the library above the type: `size()` in a list of one's own.
            Bound::External => {
                let around = self.around();
                let mut known = around
                    .iter()
                    .map(|ty| self.inherited(ty, word, &types, None));
                known.find(Ty::is_known).unwrap_or_else(outside)
            }
            _ => Ty::Unknown,
        }
    }

    fn call_on(&mut self, name: Node, on: &Ty, list: Node, explicit: Vec<Ty>) -> Ty {
        let word = self.text(name);
        let given = self.given(list);
        if !SHARP && word == "getClass" && given.nodes.is_empty() {
            self.site(name, Vec::new(), Bound::External, Use::Call);
            return Ty::ext("Class", vec![on.clone()]);
        }
        if let (Ty::Ext(maybe, _), "GetValueOrDefault") = (on, word) {
            if &**maybe == library::MAYBE {
                self.site(name, Vec::new(), Bound::External, Use::Call);
                return Self::sure(on.clone());
            }
        }
        let methods = self.all.methods(on, word);
        if !methods.found.is_empty() {
            let count = explicit.len();
            let (types, names) = (&given.types, &given.names);
            let found = self
                .all
                .typed(methods.found.clone(), count, types, names, 0);
            let fits = !self.all.pick(found, types, names, 0).is_empty();
            // An extension method can take over where the arguments fit no own one.
            if fits || !SHARP {
                return self.finish(name, methods, given, explicit, Some(on));
            }
        }
        if SHARP {
            let spaces = self.all.spaces_around(self.at());
            let found: Vec<(Id, Names)> = self
                .all
                .extensions
                .get(word)
                .into_iter()
                .flatten()
                .filter(|id| self.all.reached(**id, self.at(), &spaces))
                .filter(|id| {
                    let func = self.all.func(**id);
                    let mut names = Names::new();
                    let at = At {
                        file: id.0,
                        inside: self.all.holder(**id),
                    };
                    let generics = func.map(|f| &f.generics[..]).unwrap_or_default();
                    self.all.open(generics, at, &mut names);
                    let first = self.all.param(**id, 0, &names);
                    // A receiver that is not known fits everything, which says nothing.
                    let open = matches!(first, Ty::Param(..));
                    on.is_known()
                        && (open || !is_outside(on) || !library::is_common(word))
                        && self.all.fits(on, &first).is_some()
                })
                .map(|id| (*id, Names::new()))
                .collect();
            let found = self
                .all
                .typed(found, explicit.len(), &given.types, &given.names, 1);
            // The value it is called on is an argument like the others.
            let types: Vec<Ty> = [on].into_iter().chain(&given.types).cloned().collect();
            let names: Vec<Option<&str>> = [None]
                .into_iter()
                .chain(given.names.iter().copied())
                .collect();
            let picked = self.all.pick(found, &types, &names, 0);
            let picked = self.settle(&given, picked, 1);
            if !picked.is_empty() {
                let types = self.lambdas(&given, &picked, 1);
                self.one_of(name, picked.iter().map(|p| p.0).collect());
                let (id, names) = &picked[0];
                let mut whole = vec![on.clone()];
                whole.extend(given.in_line(types));
                return self.all.returned(*id, names, &explicit, &whole, 0);
            }
            if !methods.found.is_empty() {
                return self.finish(name, methods, given, explicit, Some(on));
            }
            // A delegate in a field: `order.Changed(1)`.
            if let Some(ty) = self.all.field(on, word) {
                self.lambdas(&given, &[], 0);
                self.site(name, Vec::new(), Bound::External, Use::Call);
                return self.invoked(&ty);
            }
        }
        self.awaited = library::receives(on, word);
        let types = self.lambdas(&given, &[], 0);
        self.awaited.clear();
        let back = types.iter().find_map(|t| match t {
            Ty::Fn(_, result) => Some(&**result),
            _ => None,
        });
        // The accessor that a record writes for itself.
        if !SHARP && given.nodes.is_empty() {
            if let (Ty::Own(id, _), Some(ty)) = (on, self.all.field(on, word)) {
                let record = self.all.ty(*id).is_some_and(|t| {
                    let first = t
                        .funcs
                        .first()
                        .and_then(|f| self.all.files[id.0 as usize].funcs.get(*f as usize));
                    first.is_some_and(|f| f.marks.makes && f.def == t.def)
                });
                if record {
                    self.site(name, Vec::new(), Bound::External, Use::Call);
                    return ty;
                }
            }
        }
        let bound = match on {
            Ty::Own(..) | Ty::Param(..) => missing(&methods),
            Ty::Unknown => Bound::Unknown,
            _ => Bound::External,
        };
        self.site(name, Vec::new(), bound, Use::Call);
        match (bound, on) {
            // `Enumerable.Empty<Order>()`
            (Bound::External, Ty::Ext(holder, _))
                if &**holder == "Enumerable" && !explicit.is_empty() =>
            {
                library::call(on, word, &explicit, back)
            }
            (Bound::External, Ty::Ext(..)) => match library::call(on, word, &types, back) {
                Ty::Unknown if is_outside(on) => outside(),
                ty if ty == outside() => hinted(word),
                ty => ty,
            },
            (Bound::External, Ty::Own(..)) => self.inherited(on, word, &types, back),
            _ => Ty::Unknown,
        }
    }

    /// A method that a project's type has from a library type above it.
    fn inherited(&self, on: &Ty, word: &str, types: &[Ty], back: Option<&Ty>) -> Ty {
        for one in self.all.line(on) {
            if let Ty::Ext(..) = &one {
                let ty = library::call(&one, word, types, back);
                if ty.is_known() {
                    return ty;
                }
            }
        }
        Ty::Unknown
    }

    fn finish(
        &mut self,
        name: Node,
        methods: Methods,
        given: Given,
        explicit: Vec<Ty>,
        on: Option<&Ty>,
    ) -> Ty {
        let mut methods = methods;
        // In Java what is private is so for the whole file, and for that alone.
        let away =
            |id: &Id| id.0 != self.file && self.all.func(*id).is_some_and(|f| f.marks.private);
        if !SHARP && !methods.found.iter().all(|(id, _)| away(id)) {
            methods.found.retain(|(id, _)| !away(id));
        }
        let ids: Vec<Id> = methods.found.iter().map(|f| f.0).collect();
        let found = self
            .all
            .typed(methods.found, explicit.len(), &given.types, &given.names, 0);
        let picked = self.all.pick(found, &given.types, &given.names, 0);
        let picked = self.settle(&given, picked, 0);
        let types = self.lambdas(&given, &picked, 0);
        let types = given.in_line(types);
        if picked.is_empty() {
            // The name is right and no signature fits what was understood of the arguments.
            let only = ids.len() == 1 && !methods.outside;
            match only {
                true => self.site(name, ids, Bound::Known, Use::Call),
                false => {
                    let bound = if methods.outside && !methods.unknown {
                        Bound::External
                    } else {
                        Bound::Unknown
                    };
                    self.site(name, Vec::new(), bound, Use::Call);
                    if let (Bound::External, Some(on)) = (bound, on) {
                        let word = self.text(name);
                        return self.inherited(on, word, &types, None);
                    }
                }
            }
            return Ty::Unknown;
        }
        self.one_of(name, picked.iter().map(|p| p.0).collect());
        let (id, names) = &picked[0];
        self.all.returned(*id, names, &explicit, &types, 0)
    }

    /// A call of one of these. Among more than a few nothing is known but the name.
    fn one_of(&mut self, name: Node, ids: Vec<Id>) {
        match ids.len() > super::choose::MAX_LEFT {
            true => self.site(name, Vec::new(), Bound::Unknown, Use::Call),
            false => self.site(name, ids, Bound::Known, Use::Call),
        }
    }
}
