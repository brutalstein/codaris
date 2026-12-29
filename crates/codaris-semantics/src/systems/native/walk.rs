//! Binds the calls inside a C or C++ file, one expression after another.

use super::super::{
    arc, field, kids, line, text, Bound, Id, Names, Site, Ty, Use, Written, MAX_DEPTH,
};
use super::read::{declared, dotted, generics, join, params, shaped, written, Reader, TYPES};
use super::{library, missing, At, Found, Named, Native, Near, Ref};
use crate::lower::has_token;
use std::collections::HashMap;
use std::sync::Arc;
use tree_sitter::Node;

pub(super) struct Walk<'a> {
    all: &'a Native,
    file: u32,
    source: &'a str,
    reader: &'a Reader<'a>,
    scopes: Vec<HashMap<&'a str, Ty>>,
    pub sites: Vec<Site>,
    from: Option<u32>,
    space: Arc<str>,
    this: Ty,
    names: Names,
    near: Arc<Vec<Near>>,
    depth: u32,
}

fn plain(name: &str) -> Ty {
    Ty::Ext(arc(name), Vec::new())
}

fn star(ty: Ty) -> Ty {
    Ty::Ext(arc("*"), vec![ty])
}

impl<'a> Walk<'a> {
    pub fn new(all: &'a Native, file: u32, source: &'a str, reader: &'a Reader<'a>) -> Self {
        Walk {
            all,
            file,
            source,
            reader,
            scopes: vec![HashMap::new()],
            sites: Vec::new(),
            from: None,
            space: arc(""),
            this: Ty::Unknown,
            names: Names::new(),
            near: Arc::default(),
            depth: 0,
        }
    }

    fn text(&self, node: Node) -> &'a str {
        text(node, self.source)
    }

    fn at(&self) -> At {
        At {
            file: self.file,
            space: self.space.clone(),
            near: self.near.clone(),
        }
    }

    fn resolve(&self, written: &Written) -> Ty {
        self.all.resolve(written, &self.at(), &self.names, 0)
    }

    fn type_of(&self, node: Node) -> Ty {
        self.resolve(&written(node, self.source))
    }

    fn bind(&mut self, name: &'a str, ty: Ty) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, ty);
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
        let near = self.near.clone();
        run(self);
        self.near = near;
        self.scopes.pop();
    }

    fn children(&mut self, node: Node) {
        for child in kids(node) {
            self.go(child);
        }
    }

    /// Outside functions.
    pub fn top(&mut self, node: Node) {
        match node.kind() {
            "namespace_definition" => {
                let before = self.space.clone();
                if let Some(name) = field(node, "name").filter(|_| !has_token(node, "inline")) {
                    for part in dotted(name, self.source).0 {
                        self.space = join(&self.space, part);
                    }
                }
                self.tops(field(node, "body"));
                self.space = before;
            }
            "linkage_specification" => match field(node, "body") {
                Some(body) if body.kind() == "declaration_list" => self.tops(Some(body)),
                Some(body) => self.top(body),
                None => {}
            },
            "template_declaration" => {
                let before = self.names.clone();
                if let Some(list) = field(node, "parameters") {
                    for name in generics(list, self.source) {
                        self.names.insert(name.clone(), Ty::Param(name, Vec::new()));
                    }
                }
                if let Some(what) = kids(node).into_iter().last() {
                    self.top(what);
                }
                self.names = before;
            }
            "function_definition" | "inline_method_definition" => self.function(node),
            kind if TYPES.contains(&kind) => self.type_body(node),
            "declaration" | "field_declaration" | "type_definition" | "alias_declaration" => {
                if let Some(ty) = field(node, "type") {
                    let ty = match ty.kind() {
                        "type_descriptor" => field(ty, "type").unwrap_or(ty),
                        _ => ty,
                    };
                    if TYPES.contains(&ty.kind()) {
                        self.type_body(ty);
                    }
                }
                if matches!(node.kind(), "declaration" | "field_declaration") {
                    let mut cursor = node.walk();
                    let all: Vec<Node> = node
                        .children_by_field_name("declarator", &mut cursor)
                        .collect();
                    for one in all {
                        if one.kind() == "init_declarator" {
                            self.start_value(node, one);
                        }
                    }
                    if let Some(value) = field(node, "default_value") {
                        self.go(value);
                    }
                }
            }
            "using_declaration"
            | "preproc_include"
            | "preproc_def"
            | "preproc_function_def"
            | "preproc_call" => {}
            "friend_declaration" => self.tops(Some(node)),
            "expression_statement" | "compound_statement" => {
                self.go(node);
            }
            _ => self.tops(Some(node)),
        }
    }

    fn tops(&mut self, node: Option<Node>) {
        for child in node.map(kids).unwrap_or_default() {
            self.top(child);
        }
    }

    fn type_body(&mut self, node: Node) {
        let Some(body) = field(node, "body") else {
            return;
        };
        let def = self.reader.starts.get(&node.start_byte()).copied();
        let id = def.map(|d| (self.file, d));
        let Some(id) = id.filter(|id| self.all.types.contains_key(id)) else {
            return self.tops(Some(body));
        };
        let own = self.all.given(id, &[]);
        let args = self.all.ty(id).map(|t| &t.generics[..]).unwrap_or_default();
        let args = args.iter().map(|g| Ty::Param(g.clone(), Vec::new()));
        let mut names = self.names.clone();
        names.extend(own);
        let this = Ty::Own(id, args.collect());
        let before = (
            std::mem::replace(&mut self.space, self.all.path_of(id)),
            std::mem::replace(&mut self.this, this),
            std::mem::replace(&mut self.names, names),
            std::mem::replace(&mut self.from, def),
        );
        self.tops(Some(body));
        (self.space, self.this, self.names, self.from) = before;
    }

    fn function(&mut self, node: Node) {
        if let Some(ty) = field(node, "type").filter(|t| TYPES.contains(&t.kind())) {
            self.type_body(ty);
        }
        let def = self.reader.starts.get(&node.start_byte()).copied();
        let at: Option<Ref> = def.and_then(|d| self.all.by_def.get(&(self.file, d)).copied());
        let from = def.or(self.from);
        let before = (
            std::mem::replace(&mut self.from, from),
            self.space.clone(),
            self.this.clone(),
            self.names.clone(),
        );
        if let Some(at) = at {
            self.space = self.all.at_of(at).space;
            if let Some(holder) = self.all.holder.get(&at) {
                let own = self.all.given(*holder, &[]);
                let args = self.all.ty(*holder).map(|t| &t.generics[..]);
                let args = args.unwrap_or_default().iter();
                let args = args.map(|g| Ty::Param(g.clone(), Vec::new())).collect();
                self.this = Ty::Own(*holder, args);
                self.names.extend(own);
            }
            for name in self
                .all
                .func(at)
                .map(|f| &f.generics[..])
                .unwrap_or_default()
            {
                self.names
                    .insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
            }
        }
        self.scoped(|walk| {
            let func = field(node, "declarator").and_then(|d| declared(d).func);
            if let Some(list) = func.and_then(|f| field(f, "parameters")) {
                walk.parameters(list);
            }
            for part in kids(node) {
                if part.kind() == "field_initializer_list" {
                    for one in kids(part) {
                        walk.start_field(one);
                    }
                }
            }
            if let Some(body) = field(node, "body") {
                walk.go(body);
            }
        });
        (self.from, self.space, self.this, self.names) = before;
    }

    fn parameters(&mut self, list: Node) {
        for one in params(list, self.source) {
            let ty = self.resolve(&one.ty);
            if let Some(name) = one.name {
                self.bind(name, ty);
            }
        }
        for one in kids(list) {
            if let Some(value) = field(one, "default_value") {
                self.go(value);
            }
        }
    }

    /// `: Base(size), items_(start)`
    fn start_field(&mut self, node: Node) {
        if node.kind() != "field_initializer" {
            return;
        }
        let all = kids(node);
        let (Some(name), Some(list)) = (all.first(), all.last()) else {
            return;
        };
        let given = self.given(*list);
        let word = self.text(*name);
        let ty = match self.all.field(&self.this, word) {
            Some(ty) => ty,
            None => self.type_of(*name),
        };
        if let Ty::Own(id, args) = &ty {
            self.construct(*name, *id, args, &given);
        }
    }

    /// `Shelf shelf(3), *other = find();` The type at the front, one declarator after it.
    fn start_value(&mut self, node: Node, one: Node) {
        let front = field(node, "type");
        let ty = front.map_or(Ty::Unknown, |t| self.type_of(t));
        let it = declared(one);
        let value = field(one, "value");
        let mut ty = match (&it.held, it.pointers) {
            (None, 0) => ty,
            (None, times) => (0..times).fold(ty, |ty, _| star(ty)),
            (Some(_), _) => {
                let base = front.map_or(Written::Unknown, |t| written(t, self.source));
                self.resolve(&shaped(base, &it, self.source))
            }
        };
        match value {
            Some(list) if matches!(list.kind(), "argument_list" | "initializer_list") => {
                let given = self.given(list);
                if let (Ty::Own(id, args), Some(front), 0) = (&ty, front, it.pointers) {
                    self.construct(front, *id, args, &given);
                }
            }
            Some(value) => {
                let got = self.go(value);
                let auto = front.is_some_and(|f| {
                    matches!(f.kind(), "placeholder_type_specifier" | "auto" | "decltype")
                        || self.text(f) == "auto"
                });
                if auto {
                    // `auto *item = find();` has its star from the value.
                    ty = got;
                }
            }
            None => {}
        }
        if let Some(name) = it.name {
            if name.kind() == "structured_binding_declarator" {
                let pair = library::field(&ty, "first");
                let other = library::field(&ty, "second");
                for (at, name) in kids(name).into_iter().enumerate() {
                    let ty = match at {
                        0 => pair.clone(),
                        1 => other.clone(),
                        _ => Ty::Unknown,
                    };
                    self.bind(self.text(name), ty);
                }
            } else if it.func.is_none() {
                self.bind(self.text(name), ty);
            }
        }
    }

    fn declaration(&mut self, node: Node) {
        if let Some(ty) = field(node, "type").filter(|t| TYPES.contains(&t.kind())) {
            self.local_type(ty);
        }
        let mut cursor = node.walk();
        let all: Vec<Node> = node
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        for one in all {
            let it = declared(one);
            if let (Some(func), Some(front)) = (it.func, field(node, "type")) {
                // `Widget w(size);` reads like a function that is declared.
                let list = field(func, "parameters");
                let bare = list.is_some_and(|l| {
                    let mut all = kids(l).into_iter();
                    !kids(l).is_empty()
                        && all.all(|p| {
                            field(p, "declarator").is_none()
                                && field(p, "type").is_some_and(|t| {
                                    t.kind() == "type_identifier"
                                        && self.value(self.text(t)).is_some()
                                })
                        })
                });
                if let (true, Some(list)) = (bare, list) {
                    let ty = self.type_of(front);
                    let types = kids(list).into_iter().map(|p| {
                        let name = field(p, "type").map_or("", |t| self.text(t));
                        self.value(name).unwrap_or(Ty::Unknown)
                    });
                    let given: Vec<Ty> = types.collect();
                    if let Ty::Own(id, args) = &ty {
                        self.construct(front, *id, args, &given);
                    }
                    if let Some(name) = it.name {
                        self.bind(self.text(name), ty);
                    }
                }
                continue;
            }
            self.start_value(node, one);
        }
    }

    fn local_type(&mut self, node: Node) {
        if field(node, "body").is_none() {
            return;
        }
        let def = self.reader.starts.get(&node.start_byte()).copied();
        if let (Some(def), Some(name)) = (def, field(node, "name")) {
            let id = (self.file, def);
            if self.all.types.contains_key(&id) {
                self.names
                    .insert(arc(self.text(name)), Ty::Own(id, Vec::new()));
            }
        }
        self.type_body(node);
    }

    fn given(&mut self, list: Node) -> Vec<Ty> {
        kids(list)
            .into_iter()
            .filter(|n| n.kind() != "comment")
            .map(|n| self.go(n))
            .collect()
    }

    /// Notes a constructor call: the constructor, or the type where it declares none.
    fn construct(&mut self, node: Node, id: Id, args: &[Ty], given: &[Ty]) -> Ty {
        let names = self.all.given(id, args);
        let word = self.all.ty(id).map(|t| t.name.clone());
        let own = word.and_then(|w| self.all.members.get(&id)?.get(&w));
        let found = own.into_iter().flatten().map(|r| (*r, names.clone()));
        let picked = self.all.pick(found.collect(), given);
        let mut to = self.ids(&picked);
        if to.is_empty() {
            to.push(id);
        }
        let node = match node.kind() {
            "qualified_identifier" | "template_type" | "template_function" => {
                field(node, "name").unwrap_or(node)
            }
            _ => node,
        };
        let node = match node.kind() {
            "template_type" | "template_function" => field(node, "name").unwrap_or(node),
            _ => node,
        };
        self.site(node, to, Bound::Known, Use::Call);
        Ty::Own(id, args.to_vec())
    }

    fn ids(&self, picked: &[(Ref, Names)]) -> Vec<Id> {
        let mut out: Vec<Id> = Vec::new();
        for (at, _) in picked {
            if let Some(id) = self.all.id_of(*at) {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        out
    }

    /// The value of a name: a local, a field of a type around, or a global.
    fn value(&self, name: &str) -> Option<Ty> {
        if let Some(ty) = self.local(name) {
            return Some(ty.clone());
        }
        if let Some(ty) = self.all.field(&self.this, name) {
            return Some(ty);
        }
        self.global(name, &self.at())
    }

    fn global(&self, name: &str, at: &At) -> Option<Ty> {
        let spaces = super::around(&at.space).into_iter().map(arc);
        let spaces: Vec<Arc<str>> = spaces.chain(self.all.open_to(at)).collect();
        for space in spaces {
            let held = self.all.spaces.get(&space);
            let all = held.and_then(|s| s.values.get(name));
            let seen = all
                .into_iter()
                .flatten()
                .find(|r| self.all.sees(at.file, r.0));
            if let Some(found) = seen {
                let (_, _, ty) = &self.all.files[found.0 as usize].values[found.1 as usize];
                let place = At {
                    file: found.0,
                    space,
                    ..At::default()
                };
                return Some(self.all.resolve(ty, &place, &Names::new(), 0));
            }
        }
        None
    }

    /// `using shelf::Book;` in a function.
    fn nearby(&mut self, node: Node) {
        let Some(what) = kids(node).into_iter().last() else {
            return;
        };
        let path: Vec<Arc<str>> = dotted(what, self.source).0.into_iter().map(arc).collect();
        let path = match path.first() {
            Some(first) if first.is_empty() => &path[1..],
            _ => &path[..],
        };
        let at = self.at();
        let mut new = Vec::new();
        if node.kind() == "namespace_alias_definition" {
            if let Some(name) = field(node, "name") {
                let to = self.all.spaces_of(path, &at, 0).into_iter();
                new.extend(to.map(|space| Near::Short(arc(self.text(name)), space)));
            }
        } else if has_token(node, "namespace") {
            new.extend(self.all.spaces_of(path, &at, 0).into_iter().map(Near::All));
        } else if let Some((last, before)) = path.split_last().filter(|(_, b)| !b.is_empty()) {
            let to = self.all.spaces_of(before, &at, 0).into_iter();
            new.extend(to.map(|space| Near::One(last.clone(), space)));
        }
        if !new.is_empty() {
            Arc::make_mut(&mut self.near).extend(new);
        }
    }

    fn go(&mut self, node: Node) -> Ty {
        self.depth += 1;
        let ty = match self.depth > MAX_DEPTH {
            true => Ty::Unknown,
            false => self.go_inner(node),
        };
        self.depth -= 1;
        ty
    }

    fn part(&mut self, node: Node, name: &str) -> Ty {
        field(node, name).map_or(Ty::Unknown, |n| self.go(n))
    }

    fn go_inner(&mut self, node: Node) -> Ty {
        match node.kind() {
            kind if TYPES.contains(&kind) => {
                self.local_type(node);
                Ty::Unknown
            }
            "string_literal" | "raw_string_literal" | "concatenated_string" | "char_literal" => {
                let word = self.text(node);
                let ty = plain(match word.as_bytes().first() {
                    Some(b'L') => "wchar_t",
                    Some(b'U') => "char32_t",
                    Some(b'u') if word.starts_with("u8") => "char8_t",
                    Some(b'u') => "char16_t",
                    _ => "char",
                });
                match node.kind() {
                    "char_literal" => ty,
                    _ => star(ty),
                }
            }
            // `"text"_view`: what the operator of that ending gives.
            "user_defined_literal" => {
                let all = kids(node);
                let ending = all.iter().find(|n| n.kind() == "literal_suffix");
                let name = ending.map(|n| format!("operator\"\"{}", self.text(*n)));
                let name = name.unwrap_or_default();
                match self.all.plain(&name, &self.at(), &[]).first() {
                    Some(at) => self.all.returned(*at, &Names::new(), &[], &[]),
                    None => Ty::Unknown,
                }
            }
            "true" | "false" => plain("bool"),
            "null" | "nullptr" => plain("nullptr"),
            "number_literal" => self.number(node),
            "sizeof_expression" | "alignof_expression" | "offsetof_expression" => {
                if let Some(value) = field(node, "value") {
                    let count = self.sites.len();
                    self.go(value);
                    self.sites.truncate(count);
                }
                plain("size_t")
            }
            "this" => star(self.this.clone()),
            "identifier" | "field_identifier" => self.name(node),
            "qualified_identifier" => self.qualified(node),
            "template_function" | "template_method" => {
                field(node, "name").map_or(Ty::Unknown, |n| self.name(n))
            }
            "field_expression" => {
                let on = self.receiver(node);
                let Some(name) = field(node, "field") else {
                    return Ty::Unknown;
                };
                let word = self.text(name);
                match self.all.field(&on, word) {
                    Some(ty) => ty,
                    None => library::field(&on, word),
                }
            }
            "call_expression" => self.call(node),
            "new_expression" => {
                if let Some(placement) = field(node, "placement") {
                    self.given(placement);
                }
                let ty = field(node, "type");
                let what = ty.map_or(Ty::Unknown, |t| self.type_of(t));
                let list = field(node, "arguments");
                let given = list.map(|l| self.given(l)).unwrap_or_default();
                if let Some(size) = field(node, "declarator") {
                    self.children(size);
                }
                if let (Ty::Own(id, args), Some(ty)) = (&what, ty) {
                    self.construct(ty, *id, args, &given);
                }
                star(what)
            }
            "compound_literal_expression" => {
                let ty = field(node, "type");
                let what = ty.map_or(Ty::Unknown, |t| self.type_of(t));
                let given = field(node, "value").map(|v| self.given(v));
                if let (Ty::Own(id, args), Some(ty), Some(given)) = (&what, ty, given) {
                    if ty.kind() != "type_descriptor" {
                        self.construct(ty, *id, args, &given);
                    }
                }
                what
            }
            "cast_expression" => {
                self.part(node, "value");
                field(node, "type").map_or(Ty::Unknown, |t| self.type_of(t))
            }
            "parenthesized_expression" => {
                let inner = kids(node).into_iter().last();
                inner.map_or(Ty::Unknown, |n| self.go(n))
            }
            "pointer_expression" => {
                let on = self.part(node, "argument");
                match has_token(node, "&") {
                    true => star(on),
                    false => self.behind(&on),
                }
            }
            "unary_expression" => {
                let on = self.part(node, "argument");
                match has_token(node, "!") || has_token(node, "not") {
                    true => plain("bool"),
                    false => on,
                }
            }
            "update_expression" => self.part(node, "argument"),
            "binary_expression" => {
                let left = self.part(node, "left");
                let right = self.part(node, "right");
                let operator = field(node, "operator").map_or("", |o| self.text(o));
                if let Ty::Own(..) = left {
                    let found = self.all.methods(&left, &format!("operator{operator}"));
                    if let Some((at, names)) = found.all.first() {
                        return self.all.returned(*at, names, &[], &[]);
                    }
                }
                match operator {
                    "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" | "and" | "or" => {
                        plain("bool")
                    }
                    "<<" | ">>" => left,
                    _ => match (&left, &right) {
                        (Ty::Ext(star, _), _) if &**star == "*" && operator == "+" => left,
                        (_, Ty::Ext(star, _)) if &**star == "*" && operator == "+" => right,
                        (Ty::Ext(a, _), Ty::Ext(b, _)) if &**a == "*" && &**b == "*" => {
                            plain("ptrdiff_t")
                        }
                        (Ty::Ext(a, _), Ty::Ext(b, _))
                            if library::is_number(a) && library::is_number(b) =>
                        {
                            match library::converts(a, b) {
                                Some(3) => right,
                                _ => left,
                            }
                        }
                        _ if left == right => left,
                        _ => Ty::Unknown,
                    },
                }
            }
            "assignment_expression" => {
                let left = self.part(node, "left");
                self.part(node, "right");
                left
            }
            "conditional_expression" => {
                self.part(node, "condition");
                let one = self.part(node, "consequence");
                let other = self.part(node, "alternative");
                one.or(|| other)
            }
            "comma_expression" => {
                self.part(node, "left");
                self.part(node, "right")
            }
            "subscript_expression" => {
                let on = self.part(node, "argument");
                if let Some(list) = field(node, "indices").or_else(|| field(node, "index")) {
                    self.go(list);
                }
                let found = self.all.methods(&on, "operator[]");
                match found.all.first() {
                    Some((at, names)) => self.all.returned(*at, names, &[], &[]),
                    None => library::index(&on),
                }
            }
            "lambda_expression" => self.lambda(node),
            "declaration" => {
                self.declaration(node);
                Ty::Unknown
            }
            "using_declaration" | "namespace_alias_definition" => {
                self.nearby(node);
                Ty::Unknown
            }
            "alias_declaration" | "type_definition" => {
                let name = field(node, "name");
                if let (Some(name), Some(ty)) = (name, field(node, "type")) {
                    let ty = self.type_of(ty);
                    self.names.insert(arc(self.text(name)), ty);
                }
                Ty::Unknown
            }
            "for_range_loop" => {
                self.scoped(|walk| {
                    walk.part(node, "initializer");
                    let over = walk.part(node, "right");
                    let item = walk.item(&over);
                    if let Some(one) = field(node, "declarator") {
                        let it = declared(one);
                        let front = field(node, "type");
                        let auto = front.is_none_or(|f| walk.text(f) == "auto");
                        let ty = match auto {
                            true => item,
                            false => {
                                let ty = front.map_or(Ty::Unknown, |t| walk.type_of(t));
                                (0..it.pointers).fold(ty, |ty, _| star(ty))
                            }
                        };
                        match it.name {
                            Some(names) if names.kind() == "structured_binding_declarator" => {
                                for (at, name) in kids(names).into_iter().enumerate() {
                                    let part = ["first", "second"].get(at);
                                    let ty = part.map_or(Ty::Unknown, |p| library::field(&ty, p));
                                    walk.bind(walk.text(name), ty);
                                }
                            }
                            Some(name) => walk.bind(walk.text(name), ty),
                            None => {}
                        }
                    }
                    walk.part(node, "body");
                });
                Ty::Unknown
            }
            "compound_statement" | "for_statement" | "if_statement" | "while_statement"
            | "switch_statement" | "case_statement" | "try_statement" => {
                let before = self.names.clone();
                self.scoped(|walk| walk.children(node));
                self.names = before;
                Ty::Unknown
            }
            "catch_clause" => {
                self.scoped(|walk| {
                    if let Some(list) = field(node, "parameters") {
                        walk.parameters(list);
                    }
                    walk.part(node, "body");
                });
                Ty::Unknown
            }
            "condition_clause" => {
                // The names hold in what follows too.
                self.children(node);
                Ty::Unknown
            }
            "init_declarator" => {
                self.start_value(node, node);
                Ty::Unknown
            }
            "function_definition" => {
                self.function(node);
                Ty::Unknown
            }
            "expression_statement" | "return_statement" | "co_return_statement" => {
                self.children(node);
                Ty::Unknown
            }
            "co_await_expression" => {
                self.part(node, "argument");
                Ty::Unknown
            }
            "type_descriptor" | "type_identifier" | "primitive_type" | "comment" => Ty::Unknown,
            _ => {
                self.children(node);
                Ty::Unknown
            }
        }
    }

    fn number(&self, node: Node) -> Ty {
        let word = self.text(node).to_ascii_lowercase();
        let hex = word.starts_with("0x");
        let real = !hex && word.contains(['.', 'e']);
        let end = word.trim_start_matches(|c: char| c.is_ascii_hexdigit() || ".x'+-".contains(c));
        plain(match (real, end) {
            (true, _) if word.ends_with('f') => "float",
            (true, _) => "double",
            (_, "u") => "uint",
            (_, "l") => "long",
            (_, "ul" | "lu") => "ulong",
            (_, "ll") => "llong",
            (_, "ull" | "llu") => "ullong",
            _ => "int",
        })
    }

    /// What `*value` is, `operator*` of the project's own types among it.
    fn behind(&self, on: &Ty) -> Ty {
        if let Ty::Own(..) = on {
            let found = self.all.methods(on, "operator*");
            return found.all.first().map_or(Ty::Unknown, |(at, names)| {
                self.all.returned(*at, names, &[], &[])
            });
        }
        library::behind(on)
    }

    /// One item of what a loop runs over.
    fn item(&self, over: &Ty) -> Ty {
        if let Ty::Own(..) = over {
            let found = self.all.methods(over, "begin");
            let begin = found.all.first().map_or(Ty::Unknown, |(at, names)| {
                self.all.returned(*at, names, &[], &[])
            });
            return self.behind(&begin);
        }
        library::items(over)
    }

    /// The value before `.` or `->`, without the pointer.
    fn receiver(&mut self, node: Node) -> Ty {
        let on = self.part(node, "argument");
        if !has_token(node, "->") {
            return on;
        }
        match &on {
            Ty::Own(..) => {
                let found = self.all.methods(&on, "operator->");
                let to = found
                    .all
                    .first()
                    .map(|(at, names)| self.all.returned(*at, names, &[], &[]));
                // Without one the star of a declaration went unseen.
                to.map_or(on, |to| library::behind(&to))
            }
            on => library::behind(on),
        }
    }

    fn name(&mut self, node: Node) -> Ty {
        let word = self.text(node);
        if let Some(ty) = self.value(word) {
            return ty;
        }
        // A function handed over: `sort(items, by_name)`.
        if !self.all.known_funcs.contains(word) {
            return Ty::Unknown;
        }
        let methods = self.all.methods(&self.this, word);
        let found: Vec<Ref> = match methods.all.is_empty() {
            true => self.all.plain(word, &self.at(), &[]),
            false => methods.all.iter().map(|m| m.0).collect(),
        };
        self.hand_over(node, &found)
    }

    fn hand_over(&mut self, node: Node, found: &[Ref]) -> Ty {
        let found: Vec<(Ref, Names)> = found.iter().map(|r| (*r, Names::new())).collect();
        let ids = self.ids(&found);
        if ids.is_empty() {
            return Ty::Unknown;
        }
        self.site(node, ids, Bound::Known, Use::Value);
        let (at, names) = &found[0];
        let count = self.all.func(*at).map_or(0, |f| f.params.len());
        let params = (0..count).map(|n| self.all.param(*at, n, names)).collect();
        Ty::Fn(params, Box::new(self.all.returned(*at, names, &[], &[])))
    }

    /// `Shelf::open`, `detail::limit`
    fn qualified(&mut self, node: Node) -> Ty {
        let (path, _) = dotted(node, self.source);
        let path: Vec<Arc<str>> = path.into_iter().map(arc).collect();
        let Some((last, before)) = path.split_last() else {
            return Ty::Unknown;
        };
        let at = self.at();
        if let Named::Own(id) = self.all.find(before, &[], &at, 0) {
            let on = Ty::Own(id, Vec::new());
            if let Some(ty) = self.all.field(&on, last) {
                return ty;
            }
            let found = self.all.methods(&on, last);
            if !found.all.is_empty() {
                let found: Vec<Ref> = found.all.iter().map(|m| m.0).collect();
                let name = field(node, "name").unwrap_or(node);
                return self.hand_over(name, &found);
            }
            let space = self.all.path_of(id);
            let place = At { space, ..at };
            return self.global(last, &place).unwrap_or(Ty::Unknown);
        }
        for space in self.all.spaces_of(before, &at, 0) {
            let place = At {
                space: space.clone(),
                file: self.file,
                ..At::default()
            };
            if let Some(ty) = self.global(last, &place) {
                return ty;
            }
            let found = self.all.funcs_in(&space, last, self.file);
            if !found.is_empty() {
                let name = field(node, "name").unwrap_or(node);
                return self.hand_over(name, &found);
            }
        }
        Ty::Unknown
    }

    fn lambda(&mut self, node: Node) -> Ty {
        let list = field(node, "declarator").and_then(|d| field(d, "parameters"));
        let types: Vec<Ty> = list
            .map(|l| params(l, self.source))
            .unwrap_or_default()
            .iter()
            .map(|p| self.resolve(&p.ty))
            .collect();
        if let Some(captures) = field(node, "captures") {
            self.children(captures);
        }
        let mut result = Ty::Unknown;
        self.scoped(|walk| {
            if let Some(list) = list {
                walk.parameters(list);
            }
            if let Some(body) = field(node, "body") {
                walk.go(body);
                let last = kids(body)
                    .into_iter()
                    .rfind(|n| n.kind() == "return_statement");
                if let Some(value) = last.and_then(|r| kids(r).into_iter().next()) {
                    let count = walk.sites.len();
                    result = walk.go(value);
                    walk.sites.truncate(count);
                }
            }
        });
        Ty::Fn(types, Box::new(result))
    }

    fn call(&mut self, node: Node) -> Ty {
        let (Some(callee), Some(list)) = (field(node, "function"), field(node, "arguments")) else {
            self.children(node);
            return Ty::Unknown;
        };
        match callee.kind() {
            "identifier" => self.call_name(callee, Vec::new(), list),
            "template_function" => {
                let Some(name) = field(callee, "name") else {
                    return Ty::Unknown;
                };
                let explicit = self.explicit(callee);
                self.call_name(name, explicit, list)
            }
            "qualified_identifier" => self.call_path(callee, list),
            "field_expression" => {
                let on = self.receiver(callee);
                let Some(name) = field(callee, "field") else {
                    self.given(list);
                    return Ty::Unknown;
                };
                let (name, explicit) = match name.kind() {
                    "template_method" => {
                        let explicit = self.explicit(name);
                        (field(name, "name").unwrap_or(name), explicit)
                    }
                    "qualified_identifier" => {
                        // `value.Base::open()`
                        let (path, _) = dotted(name, self.source);
                        let path: Vec<Arc<str>> = path.into_iter().map(arc).collect();
                        let before = &path[..path.len().saturating_sub(1)];
                        if let Named::Own(id) = self.all.find(before, &[], &self.at(), 0) {
                            let name = field(name, "name").unwrap_or(name);
                            return self.call_on(name, &Ty::Own(id, Vec::new()), Vec::new(), list);
                        }
                        (name, Vec::new())
                    }
                    "dependent_name" => (kids(name).into_iter().last().unwrap_or(name), Vec::new()),
                    _ => (name, Vec::new()),
                };
                let name = match name.kind() {
                    "template_method" => field(name, "name").unwrap_or(name),
                    _ => name,
                };
                self.call_on(name, &on, explicit, list)
            }
            "primitive_type" => {
                self.given(list);
                self.type_of(callee)
            }
            _ => {
                let on = self.go(callee);
                self.given(list);
                self.invoked(&on)
            }
        }
    }

    fn explicit(&self, node: Node) -> Vec<Ty> {
        let list = field(node, "arguments").map(kids).unwrap_or_default();
        list.into_iter().map(|a| self.type_of(a)).collect()
    }

    fn invoked(&self, on: &Ty) -> Ty {
        match on {
            Ty::Fn(_, result) => (**result).clone(),
            Ty::Ext(name, args) if &**name == "*" => match args.first() {
                Some(Ty::Fn(_, result)) => (**result).clone(),
                _ => Ty::Unknown,
            },
            Ty::Own(..) => {
                let found = self.all.methods(on, "operator()");
                found.all.first().map_or(Ty::Unknown, |(at, names)| {
                    self.all.returned(*at, names, &[], &[])
                })
            }
            _ => Ty::Unknown,
        }
    }

    /// `total(order)`: a method of a type around, a function, a type, or a value that is called.
    fn call_name(&mut self, name: Node, explicit: Vec<Ty>, list: Node) -> Ty {
        let word = self.text(name);
        let given = self.given(list);
        if matches!(
            word,
            "static_cast" | "dynamic_cast" | "reinterpret_cast" | "const_cast"
        ) {
            return explicit.into_iter().next().unwrap_or(Ty::Unknown);
        }
        if let Some(on) = self.local(word).cloned() {
            self.site(name, Vec::new(), Bound::External, Use::Call);
            return self.invoked(&on);
        }
        // Methods of the type around, then those of the types around that.
        let mut found = match self.this {
            Ty::Own(..) => self.all.methods(&self.this, word),
            _ => Found::default(),
        };
        if found.all.is_empty() {
            for space in super::around(&self.space).into_iter().skip(1) {
                let (before, last) = space.rsplit_once("::").unwrap_or(("", space));
                let held = self.all.spaces.get(before);
                let types = held.and_then(|s| s.types.get(last));
                if let Some(id) = types.and_then(|t| self.all.chosen(t, self.file)) {
                    let outer = self.all.methods(&Ty::Own(id, Vec::new()), word);
                    if !outer.all.is_empty() {
                        found = outer;
                        break;
                    }
                }
            }
        }
        if !found.all.is_empty() {
            return self.finish(name, found, &explicit, &given);
        }
        let unknown = found.unknown;
        if let Some(on) = self.all.field(&self.this, word) {
            self.site(name, Vec::new(), Bound::External, Use::Call);
            return self.invoked(&on);
        }
        let free = self.all.plain(word, &self.at(), &given);
        if !free.is_empty() {
            let found = Found {
                all: free.into_iter().map(|r| (r, Names::new())).collect(),
                ..Found::default()
            };
            return self.finish(name, found, &explicit, &given);
        }
        // `Shelf(3)`
        let written = Written::Path(vec![arc(word)], Vec::new());
        match self.resolve(&written) {
            Ty::Own(id, _) => return self.construct(name, id, &explicit, &given),
            Ty::Ext(star, args) if &*star == "*" => {
                self.site(name, Vec::new(), Bound::External, Use::Call);
                return Ty::Ext(star, args);
            }
            _ => {}
        }
        if let Some(on) = self.global(word, &self.at()) {
            self.site(name, Vec::new(), Bound::External, Use::Call);
            return self.invoked(&on);
        }
        let own = self.all.known_funcs.contains(word) && !self.all.macros.contains(word);
        let bound = match own || unknown {
            true => Bound::Unknown,
            false => Bound::External,
        };
        self.site(name, Vec::new(), bound, Use::Call);
        library::free(&arc(word), &explicit, &given)
    }

    /// `shelf::total(order)`, `Shelf::open(3)`
    fn call_path(&mut self, callee: Node, list: Node) -> Ty {
        let given = self.given(list);
        let (path, args) = dotted(callee, self.source);
        let path: Vec<Arc<str>> = path.into_iter().map(arc).collect();
        let explicit: Vec<Ty> = args.iter().map(|a| self.resolve(a)).collect();
        let mut name = callee;
        while let Some(inner) = field(name, "name") {
            name = inner;
        }
        let Some((last, before)) = path.split_last() else {
            return Ty::Unknown;
        };
        let at = self.at();
        // `::open()`
        if before.is_empty() || before.iter().all(|b| b.is_empty()) {
            let free = self.all.funcs_in("", last, self.file);
            let found = Found {
                all: free.into_iter().map(|r| (r, Names::new())).collect(),
                outside: true,
                ..Found::default()
            };
            return self.finish(name, found, &explicit, &given);
        }
        let param = matches!(before, [one] if self.names.contains_key(one));
        let holder = match param {
            true => self.names.get(&before[0]).cloned().unwrap_or(Ty::Unknown),
            false => match self.all.find(before, &[], &at, 0) {
                Named::Own(id) => Ty::Own(id, self.given_to(callee)),
                Named::Stands(ty) => ty,
                _ => Ty::Unknown,
            },
        };
        if let Ty::Own(..) = holder {
            let found = self.all.methods(&holder, last);
            if !found.all.is_empty() {
                return self.finish(name, found, &explicit, &given);
            }
        }
        let mut free: Vec<Ref> = Vec::new();
        for space in self.all.spaces_of(before, &at, 0) {
            free = self.all.funcs_in(&space, last, self.file);
            if free.is_empty() {
                // `using namespace` inside the one named.
                for inner in self.all.opened(self.file, &space) {
                    free.extend(self.all.funcs_in(&inner, last, self.file));
                }
            }
            if !free.is_empty() {
                break;
            }
        }
        if !free.is_empty() {
            let found = Found {
                all: free.into_iter().map(|r| (r, Names::new())).collect(),
                ..Found::default()
            };
            return self.finish(name, found, &explicit, &given);
        }
        let written = Written::Path(path.clone(), args);
        if let Ty::Own(id, args) = self.resolve(&written) {
            return self.construct(name, id, &args, &given);
        }
        let known = holder.is_known() && !matches!(holder, Ty::Param(..))
            || !param && !self.all.known_funcs.contains(last)
            || &*before[0] == "std";
        let bound = match known {
            true => Bound::External,
            false => Bound::Unknown,
        };
        self.site(name, Vec::new(), bound, Use::Call);
        match &*before[0] == "std" {
            true => library::free(last, &explicit, &given),
            false => Ty::Unknown,
        }
    }

    /// `int` of `Shelf<int>::open()`.
    fn given_to(&self, callee: Node) -> Vec<Ty> {
        let mut scope = field(callee, "scope");
        let mut at = field(callee, "name");
        while let Some(inner) = at.filter(|n| n.kind() == "qualified_identifier") {
            scope = field(inner, "scope");
            at = field(inner, "name");
        }
        match scope.filter(|s| s.kind() == "template_type") {
            Some(scope) => self.explicit(scope),
            None => Vec::new(),
        }
    }

    fn call_on(&mut self, name: Node, on: &Ty, explicit: Vec<Ty>, list: Node) -> Ty {
        let word = self.text(name);
        let given = self.given(list);
        let found = self.all.methods(on, word);
        if !found.all.is_empty() {
            return self.finish(name, found, &explicit, &given);
        }
        // A function in a field.
        if let Some(ty) = self.all.field(on, word) {
            self.site(name, Vec::new(), Bound::External, Use::Call);
            return self.invoked(&ty);
        }
        let bound = match on {
            Ty::Own(..) => missing(&found),
            Ty::Unknown | Ty::Param(..) => match self.all.known_funcs.contains(word) {
                true => Bound::Unknown,
                false => Bound::External,
            },
            _ => Bound::External,
        };
        self.site(name, Vec::new(), bound, Use::Call);
        library::call(on, word)
    }

    fn finish(&mut self, name: Node, found: Found, explicit: &[Ty], given: &[Ty]) -> Ty {
        let all = found.all.clone();
        let mut picked = self.all.pick(found.all, given);
        if picked.is_empty() && all.len() == 1 && !found.outside {
            // The name is right, and what was understood of the arguments is not.
            picked = all;
        }
        let ids = self.ids(&picked);
        if ids.is_empty() {
            // Only declared in the project, or nothing fits.
            let bound = match picked.is_empty() && !found.outside {
                true => Bound::Unknown,
                false => Bound::External,
            };
            self.site(name, Vec::new(), bound, Use::Call);
            return picked.first().map_or(Ty::Unknown, |(at, names)| {
                self.all.returned(*at, names, explicit, given)
            });
        }
        self.site(name, ids, Bound::Known, Use::Call);
        let (at, names) = &picked[0];
        self.all.returned(*at, names, explicit, given)
    }
}
