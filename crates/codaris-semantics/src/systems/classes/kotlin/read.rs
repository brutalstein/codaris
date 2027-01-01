//! What a Kotlin file declares, in the same terms as Java: what stands outside all classes belongs to the class that
//! Java sees it in, `ToolsKt` for `Tools.kt`.

use super::super::super::{arc, field, kids, span, text, DefInfo, Span, Written};
use super::super::read::{Alias, Decl, Func, Import, Marks, Type};
use std::collections::HashMap;
use std::sync::Arc;
use tree_sitter::Node;

const TYPES: &[&str] = &[
    "user_type",
    "nullable_type",
    "function_type",
    "parenthesized_type",
    "non_nullable_type",
];

pub(super) fn is_type(node: Node) -> bool {
    TYPES.contains(&node.kind())
}

pub(super) fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    kids(node).into_iter().find(|n| n.kind() == kind)
}

/// A word or sign that stands in a node by itself: `val`, `interface`, `::`.
pub(super) fn has_token(node: Node, token: &str) -> bool {
    let mut parts = node.walk();
    let found = node.children(&mut parts).any(|n| n.kind() == token);
    found
}

pub(super) fn modified(node: Node, source: &str, word: &str) -> bool {
    let marks = child(node, "modifiers").into_iter().flat_map(kids);
    marks.into_iter().any(|m| text(m, source) == word)
}

/// Does an annotation say this? They are blanked in what the tree was read from, and stand before it in the source.
fn noted(node: Node, source: &str, what: &str) -> bool {
    let before = node.prev_sibling().map_or(0, |n| n.end_byte());
    let end = field(node, "name").map_or(node.start_byte(), |n| n.start_byte());
    source
        .get(before..end)
        .is_some_and(|head| head.contains(what))
}

/// The name without the signs that let it be a keyword.
pub(super) fn bare(name: &str) -> &str {
    name.trim_matches('`')
}

fn path(name: &str, args: Vec<Written>) -> Written {
    Written::Path(vec![arc(name)], args)
}

/// Kotlin's own names for what the JVM has already.
pub(super) fn same_on_jvm(name: &str, args: Vec<Written>) -> Written {
    let array = |item: &str| path("[]", vec![path(item, Vec::new())]);
    match name {
        "Int" => path("int", args),
        "UInt" => path("uint", args),
        "Long" => path("long", args),
        "ULong" => path("ulong", args),
        "Short" => path("short", args),
        "UShort" => path("ushort", args),
        "Byte" => path("byte", args),
        "UByte" => path("ubyte", args),
        "Double" => path("double", args),
        "Float" => path("float", args),
        "Boolean" => path("bool", args),
        "Char" => path("char", args),
        "String" => path("string", args),
        "Any" => path("object", args),
        "Unit" | "Nothing" => path("void", args),
        "Array" => path("[]", args),
        "ByteArray" => array("byte"),
        "ShortArray" => array("short"),
        "FloatArray" => array("float"),
        "DoubleArray" => array("double"),
        "UByteArray" => array("ubyte"),
        "UIntArray" => array("uint"),
        "IntArray" => array("int"),
        "LongArray" => array("long"),
        "CharArray" => array("char"),
        "BooleanArray" => array("bool"),
        "MutableList" => path("List", args),
        "MutableSet" => path("Set", args),
        "MutableMap" => path("Map", args),
        "MutableCollection" => path("Collection", args),
        "MutableIterable" => path("Iterable", args),
        "MutableIterator" => path("Iterator", args),
        name => path(name, args),
    }
}

pub(super) fn written(node: Node, source: &str) -> Written {
    match node.kind() {
        "nullable_type" | "parenthesized_type" | "non_nullable_type" | "type_projection" => {
            let inner = kids(node).into_iter().rfind(|n| is_type(*n));
            inner.map_or(Written::Unknown, |n| written(n, source))
        }
        "user_type" => {
            let mut names = Vec::new();
            let mut args = Vec::new();
            for part in kids(node) {
                match part.kind() {
                    "identifier" => names.push(arc(bare(text(part, source)))),
                    "type_arguments" => {
                        args = kids(part).into_iter().map(|n| written(n, source)).collect();
                    }
                    _ => {}
                }
            }
            match &names[..] {
                [] => Written::Unknown,
                [one] => same_on_jvm(one, args),
                [.., before, last] if &**before == "Map" && &**last == "Entry" => {
                    path("Entry", args)
                }
                _ => Written::Path(names, args),
            }
        }
        "function_type" => {
            // `Order.(Int) -> Unit` is called with an order too, and hands it over as `this`.
            let mut args = Vec::new();
            let mut name = "fun";
            let mut result = Written::Unknown;
            for part in kids(node) {
                match part.kind() {
                    "function_type_parameters" => {
                        for one in kids(part) {
                            let one = match one.kind() {
                                "parameter" => kids(one).into_iter().rfind(|n| is_type(*n)),
                                _ => Some(one),
                            };
                            args.push(one.map_or(Written::Unknown, |n| written(n, source)));
                        }
                    }
                    _ if is_type(part) && !has_passed(node, part, "function_type_parameters") => {
                        name = "fun@";
                        args.insert(0, written(part, source));
                    }
                    _ if is_type(part) => result = written(part, source),
                    _ => {}
                }
            }
            args.push(result);
            // In `suspend Order.() -> Unit` the grammar gives the word to the order.
            let words = [Some(node), kids(node).into_iter().find(|n| is_type(*n))];
            let waits = words.into_iter().flatten().any(|n| {
                child(n, "type_modifiers")
                    .filter(|m| m.start_byte() == node.start_byte())
                    .is_some_and(|m| text(m, source).split_whitespace().any(|w| w == "suspend"))
            });
            let name = match (name, waits) {
                ("fun", true) => "fun!",
                (_, true) => "fun@!",
                (name, false) => name,
            };
            path(name, args)
        }
        _ => Written::Unknown,
    }
}

fn has_passed(node: Node, part: Node, kind: &str) -> bool {
    child(node, kind).is_some_and(|n| n.start_byte() < part.start_byte())
}

#[derive(Clone, Debug)]
pub(super) struct Param<'a> {
    pub name: &'a str,
    pub ty: Written,
    pub optional: bool,
    pub open: bool,
    pub receiver: bool,
}

/// Parameters of a function or a class. What stands before one (`vararg`) and behind it (`= 3`) are its neighbours.
pub(super) fn params<'a>(list: Node, source: &'a str) -> Vec<Param<'a>> {
    let mut out: Vec<Param> = Vec::new();
    let mut open = false;
    for part in kids(list) {
        match part.kind() {
            "parameter_modifiers" => open = text(part, source).contains("vararg"),
            "parameter" | "class_parameter" => {
                let inner = kids(part);
                let name = inner.iter().find(|n| n.kind() == "identifier");
                let ty = inner.iter().find(|n| is_type(**n));
                let mut ty = ty.map_or(Written::Unknown, |n| written(*n, source));
                let open = std::mem::take(&mut open) || modified(part, source, "vararg");
                if open {
                    ty = path("[]", vec![ty]);
                }
                out.push(Param {
                    name: name.map_or("", |n| bare(text(*n, source))),
                    ty,
                    optional: open || has_token(part, "="),
                    open,
                    receiver: false,
                });
            }
            // A default value.
            _ => {
                if let Some(last) = out.last_mut() {
                    last.optional = true;
                }
            }
        }
    }
    out
}

pub(super) struct Reader<'a> {
    source: &'a str,
    file: &'a str,
    pub decl: Decl,
    pub infos: Vec<DefInfo>,
    pub spans: Vec<Span>,
    /// Definitions by where their node starts.
    pub types: HashMap<usize, u32>,
    pub starts: HashMap<usize, u32>,
    /// The class of what stands outside all classes: its position, once there is something.
    pub facade: Option<u32>,
    facade_name: String,
    space: Arc<str>,
}

impl<'a> Reader<'a> {
    pub fn new(source: &'a str, file: &'a str) -> Self {
        let stem = file.rsplit('/').next().unwrap_or(file);
        let stem = stem.split('.').next().unwrap_or(stem);
        let mut letters = stem.chars();
        let first = letters.next().map(|c| c.to_uppercase().collect::<String>());
        let facade_name = format!("{}{}Kt", first.unwrap_or_default(), letters.as_str());
        Reader {
            source,
            file,
            decl: Decl {
                kotlin: true,
                ..Decl::default()
            },
            infos: Vec::new(),
            spans: Vec::new(),
            types: HashMap::new(),
            starts: HashMap::new(),
            facade: None,
            facade_name: facade_name.replace(|c: char| !(c.is_alphanumeric() || c == '_'), "_"),
            space: arc(""),
        }
    }

    fn text(&self, node: Node) -> &'a str {
        bare(text(node, self.source))
    }

    fn define(&mut self, name: &str, owner: Option<&str>, kind: &'static str, node: Node) -> u32 {
        self.infos.push(DefInfo {
            name: arc(name),
            owner: owner.map(arc),
            kind,
        });
        self.spans.push(span(node));
        self.infos.len() as u32 - 1
    }

    pub fn file(&mut self, root: Node) {
        for node in kids(root) {
            match node.kind() {
                "file_annotation" => {
                    // `@file:JvmName("Tools")`
                    let words = text(node, self.source);
                    if let Some((_, rest)) = words.split_once("JvmName") {
                        if let Some(name) = rest.split('"').nth(1) {
                            self.facade_name = name.to_owned();
                        }
                    }
                }
                "package_header" => {
                    let names = child(node, "qualified_identifier").map(kids);
                    let names = names.unwrap_or_default().into_iter();
                    let names: Vec<&str> = names.map(|n| self.text(n)).collect();
                    self.space = arc(&names.join("."));
                }
                "import" => {
                    let parts = kids(node);
                    let Some(name) = parts.first() else { continue };
                    let names = kids(*name).into_iter().map(|n| arc(self.text(n)));
                    let all = text(node, self.source).trim_end().ends_with('*');
                    self.decl.imports.push(Import {
                        path: names.collect(),
                        all,
                        fixed: false,
                        alias: parts.get(1).filter(|_| !all).map(|n| arc(self.text(*n))),
                        everywhere: false,
                    });
                }
                _ => {}
            }
        }
        self.decl.space = Some(self.space.clone());
        for node in kids(root) {
            self.declaration(node, None, root);
        }
    }

    /// The class around, or the one that stands for the file.
    fn owner(&mut self, owner: Option<u32>, root: Node) -> u32 {
        if let Some(at) = owner.or(self.facade) {
            return at;
        }
        let name = self.facade_name.clone();
        let def = self.define(&name, None, "file", root);
        let at = self.add(def, &name, None, Vec::new(), Vec::new());
        self.decl.types[at as usize].facade = true;
        self.facade = Some(at);
        at
    }

    fn add(
        &mut self,
        def: u32,
        name: &str,
        outer: Option<u32>,
        generics: Vec<(Arc<str>, Vec<Written>)>,
        supers: Vec<Written>,
    ) -> u32 {
        self.decl.types.push(Type {
            def,
            name: arc(name),
            space: self.space.clone(),
            outer,
            generics,
            supers,
            value: false,
            choice: false,
            private: false,
            turns: Vec::new(),
            interface: false,
            companion: false,
            facade: false,
            fields: Vec::new(),
            funcs: Vec::new(),
        });
        self.decl.types.len() as u32 - 1
    }

    fn declaration(&mut self, node: Node, owner: Option<u32>, root: Node) {
        match node.kind() {
            "class_declaration" => self.class(node, owner),
            "object_declaration" | "companion_object" => self.object(node, owner),
            "function_declaration" => {
                let owner = self.owner(owner, root);
                self.function(node, owner, owner == self.facade.unwrap_or(u32::MAX), false);
            }
            "property_declaration" => self.property(node, owner, root),
            "type_alias" => {
                let target = kids(node).into_iter().rfind(|n| is_type(*n));
                if let (Some(name), Some(target)) = (field(node, "type"), target) {
                    self.decl.aliases.push(Alias {
                        space: self.space.clone(),
                        name: arc(self.text(name)),
                        generics: self.generics(node).into_iter().map(|g| g.0).collect(),
                        ty: written(target, self.source),
                    });
                }
            }
            "secondary_constructor" => {
                let Some(owner) = owner else { return };
                let name = self.decl.types[owner as usize].name.clone();
                let def = self.define(&name, Some(&name), "method", node);
                self.starts.insert(node.start_byte(), def);
                let list = child(node, "function_value_parameters");
                let list = list.map(|l| params(l, self.source)).unwrap_or_default();
                let marks = Marks {
                    makes: true,
                    body: true,
                    ..Marks::default()
                };
                self.push(
                    def,
                    &name,
                    owner,
                    Vec::new(),
                    &list,
                    Written::Unknown,
                    marks,
                );
                self.within(node, owner);
            }
            "enum_entry" => {
                let Some(owner) = owner else { return };
                let base = self.decl.types[owner as usize].name.clone();
                if let Some(name) = child(node, "identifier") {
                    let name = arc(self.text(name));
                    let ty = path(&base, Vec::new());
                    self.decl.types[owner as usize].fields.push((name, ty));
                }
                if let Some(body) = child(node, "class_body") {
                    self.anonymous(body, body, owner, vec![path(&base, Vec::new())]);
                }
                for part in kids(node)
                    .into_iter()
                    .filter(|n| n.kind() == "value_arguments")
                {
                    self.within(part, owner);
                }
            }
            "comment" | "line_comment" | "block_comment" | "import" | "package_header"
            | "file_annotation" => {}
            _ => {
                if owner.is_some() || self.file.ends_with(".kts") {
                    let owner = self.owner(owner, root);
                    self.within(node, owner);
                }
            }
        }
    }

    fn generics(&self, node: Node) -> Vec<(Arc<str>, Vec<Written>)> {
        let mut out: Vec<(Arc<str>, Vec<Written>)> = Vec::new();
        for one in child(node, "type_parameters").map(kids).unwrap_or_default() {
            let parts = kids(one);
            let Some(name) = parts.iter().find(|n| n.kind() == "identifier") else {
                continue;
            };
            let bound = parts.iter().find(|n| is_type(**n));
            let bound = bound.map(|n| written(*n, self.source));
            out.push((arc(self.text(*name)), bound.into_iter().collect()));
        }
        for one in child(node, "type_constraints")
            .map(kids)
            .unwrap_or_default()
        {
            let parts = kids(one);
            if let [name, .., bound] = &parts[..] {
                let name = self.text(*name);
                if let Some(own) = out.iter_mut().find(|g| &*g.0 == name) {
                    own.1.push(written(*bound, self.source));
                }
            }
        }
        out
    }

    fn supers(&self, node: Node) -> Vec<Written> {
        let list = child(node, "delegation_specifiers").map(kids);
        let list = list.unwrap_or_default().into_iter().flat_map(kids);
        let types = list.filter_map(|one| match is_type(one) {
            true => Some(one),
            false => kids(one).into_iter().find(|n| is_type(*n)),
        });
        types.map(|t| written(t, self.source)).collect()
    }

    fn class(&mut self, node: Node, outer: Option<u32>) {
        let Some(name) = field(node, "name").map(|n| self.text(n)) else {
            return;
        };
        let interface = has_token(node, "interface");
        let kind = match interface {
            true => "interface",
            false if modified(node, self.source, "enum") => "enum",
            false => "class",
        };
        let around = outer.filter(|o| Some(*o) != self.facade);
        let holder = around.map(|o| self.decl.types[o as usize].name.clone());
        let def = self.define(name, holder.as_deref(), kind, node);
        self.types.insert(node.start_byte(), def);
        let (generics, supers) = (self.generics(node), self.supers(node));
        let at = self.add(def, name, around, generics, supers);
        self.decl.types[at as usize].interface = interface;
        let head = child(node, "primary_constructor").and_then(|n| child(n, "class_parameters"));
        if let Some(head) = head {
            let list = params(head, self.source);
            let parts = kids(head)
                .into_iter()
                .filter(|n| n.kind() == "class_parameter");
            for (one, part) in list.iter().zip(parts) {
                if has_token(part, "val") || has_token(part, "var") {
                    let own = &mut self.decl.types[at as usize].fields;
                    own.push((arc(one.name), one.ty.clone()));
                }
            }
            let private = child(node, "primary_constructor");
            let marks = Marks {
                makes: true,
                body: true,
                private: private.is_some_and(|n| modified(n, self.source, "private")),
                ..Marks::default()
            };
            self.push(def, name, at, Vec::new(), &list, Written::Unknown, marks);
            self.within(head, at);
        }
        self.members(node, at);
    }

    fn members(&mut self, node: Node, at: u32) {
        for part in kids(node) {
            match part.kind() {
                "class_body" | "enum_class_body" => {
                    for member in kids(part) {
                        self.declaration(member, Some(at), node);
                    }
                }
                "delegation_specifiers" => self.within(part, at),
                _ => {}
            }
        }
    }

    fn object(&mut self, node: Node, outer: Option<u32>) {
        let name = field(node, "name").map_or("Companion", |n| self.text(n));
        let around = outer.filter(|o| Some(*o) != self.facade);
        let holder = around.map(|o| self.decl.types[o as usize].name.clone());
        let def = self.define(name, holder.as_deref(), "object", node);
        self.types.insert(node.start_byte(), def);
        let supers = self.supers(node);
        let at = self.add(def, name, around, Vec::new(), supers);
        let own = &mut self.decl.types[at as usize];
        own.companion = node.kind() == "companion_object";
        // How Java gets at it.
        own.fields.push((arc("INSTANCE"), path(name, Vec::new())));
        self.members(node, at);
    }

    /// `object : Listener { … }`, or an entry of an enum with members of its own.
    fn anonymous(&mut self, node: Node, body: Node, outer: u32, supers: Vec<Written>) {
        let base = supers.first().and_then(|s| match s {
            Written::Path(path, _) => path.last().cloned(),
            _ => None,
        });
        let name = format!("{}$anonymous", base.as_deref().unwrap_or("object"));
        let def = self.define(&name, None, "class", body);
        self.types.insert(node.start_byte(), def);
        let at = self.add(def, &name, Some(outer), Vec::new(), supers);
        match node == body {
            true => {
                for member in kids(body) {
                    self.declaration(member, Some(at), node);
                }
            }
            false => self.members(node, at),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        def: u32,
        name: &str,
        owner: u32,
        generics: Vec<(Arc<str>, Vec<Written>)>,
        list: &[Param],
        result: Written,
        marks: Marks,
    ) {
        let position = self.decl.funcs.len() as u32;
        let rest = list.iter().position(|p| p.open);
        self.decl.funcs.push(Func {
            def,
            name: arc(name),
            owner,
            generics,
            least: list.iter().filter(|p| !p.optional && !p.receiver).count(),
            open: rest.is_some(),
            behind: rest.map_or(0, |at| list.len() - 1 - at),
            params: list.iter().map(|p| p.ty.clone()).collect(),
            names: list.iter().map(|p| arc(p.name)).collect(),
            result,
            marks: Marks {
                extends: list.first().is_some_and(|p| p.receiver),
                ..marks
            },
        });
        self.decl.types[owner as usize].funcs.push(position);
    }

    /// The type before a name: what an extension is called on.
    fn receiver(&self, node: Node, name: Node) -> Option<Param<'a>> {
        let ty = kids(node).into_iter().find(|n| is_type(*n))?;
        (ty.start_byte() < name.start_byte()).then(|| Param {
            name: "",
            ty: written(ty, self.source),
            optional: false,
            open: false,
            receiver: true,
        })
    }

    fn function(&mut self, node: Node, owner: u32, free: bool, near: bool) {
        let Some(place) = field(node, "name") else {
            return;
        };
        let name = self.text(place);
        let holder = (!free).then(|| self.decl.types[owner as usize].name.clone());
        let kind = if free || near { "function" } else { "method" };
        let holder = holder.filter(|_| !near);
        let def = self.define(name, holder.as_deref(), kind, node);
        self.starts.insert(node.start_byte(), def);
        let list = child(node, "function_value_parameters");
        let mut all: Vec<Param> = self.receiver(node, place).into_iter().collect();
        all.extend(list.map(|l| params(l, self.source)).unwrap_or_default());
        let after = list.map_or(usize::MAX, |l| l.end_byte());
        let told = kids(node)
            .into_iter()
            .find(|n| is_type(*n) && n.start_byte() >= after);
        let body = child(node, "function_body");
        let result = match (told, body.and_then(|b| kids(b).into_iter().next())) {
            (Some(told), _) => written(told, self.source),
            (None, Some(body)) if body.kind() != "block" => self.simple(body, 0),
            _ => path("void", Vec::new()),
        };
        let marks = Marks {
            private: modified(node, self.source, "private"),
            body: body.is_some(),
            near,
            hidden: noted(node, self.source, "DeprecationLevel.HIDDEN"),
            late: noted(node, self.source, "LowPriorityInOverloadResolution"),
            ..Marks::default()
        };
        let generics = self.generics(node);
        self.push(def, name, owner, generics, &all, result, marks);
        for part in [list, body].into_iter().flatten() {
            self.within(part, owner);
        }
    }

    fn property(&mut self, node: Node, owner: Option<u32>, root: Node) {
        let owner = self.owner(owner, root);
        let free = Some(owner) == self.facade;
        let parts = kids(node);
        let declared = parts.iter().find(|n| n.kind() == "variable_declaration");
        if let Some(declared) = declared {
            let inner = kids(*declared);
            let Some(place) = inner.iter().find(|n| n.kind() == "identifier").copied() else {
                return;
            };
            let name = self.text(place);
            let holder = (!free).then(|| self.decl.types[owner as usize].name.clone());
            let def = self.define(name, holder.as_deref(), "property", node);
            self.starts.insert(node.start_byte(), def);
            let ty = match inner.iter().find(|n| is_type(**n)) {
                Some(told) => written(*told, self.source),
                None => self.held(&parts, *declared),
            };
            match self.receiver(node, *declared) {
                // Found like an extension function, under a name that no call can have.
                Some(on) => {
                    let marks = Marks {
                        private: modified(node, self.source, "private"),
                        body: true,
                        ..Marks::default()
                    };
                    let generics = self.generics(node);
                    let name = format!("={name}");
                    self.push(def, &name, owner, generics, &[on], ty, marks);
                }
                None => {
                    let own = &mut self.decl.types[owner as usize].fields;
                    own.push((arc(name), ty));
                }
            }
        }
        self.within(node, owner);
    }

    /// The type of a property that says none: that of its value, its delegate or its getter.
    fn held(&self, parts: &[Node], declared: Node) -> Written {
        for part in parts
            .iter()
            .filter(|n| n.start_byte() > declared.start_byte())
        {
            match part.kind() {
                "property_delegate" => {
                    let Some(value) = kids(*part).into_iter().next() else {
                        continue;
                    };
                    // `by lazy { Store() }`
                    let lambda = kids(value)
                        .into_iter()
                        .find(|n| n.kind() == "annotated_lambda");
                    let lambda = lambda.and_then(|l| child(l, "lambda_literal"));
                    let last = lambda.and_then(|l| kids(l).into_iter().next_back());
                    return last.map_or(Written::Unknown, |n| self.simple(n, 0));
                }
                "getter" => {
                    let body = child(*part, "function_body");
                    let value = body.and_then(|b| kids(b).into_iter().next());
                    return match value {
                        Some(value) if value.kind() != "block" => self.simple(value, 0),
                        _ => Written::Unknown,
                    };
                }
                "setter" | "type_constraints" => {}
                _ => return self.simple(*part, 0),
            }
        }
        Written::Unknown
    }

    /// The type of an expression in terms of names, to be worked out when all files are read.
    fn simple(&self, node: Node, depth: u32) -> Written {
        if depth > 12 {
            return Written::Unknown;
        }
        let next = |node: Node| self.simple(node, depth + 1);
        let parts = kids(node);
        let first = || parts.first().copied();
        match node.kind() {
            "identifier" => match self.text(node) {
                "true" | "false" => path("bool", Vec::new()),
                "null" => Written::Unknown,
                name => Written::Binding(arc(name), Box::new(Written::Unknown)),
            },
            "this_expression" if parts.is_empty() => {
                Written::Binding(arc("this"), Box::new(Written::Unknown))
            }
            "string_literal" | "multiline_string_literal" => path("string", Vec::new()),
            "number_literal" => path(number(text(node, self.source)), Vec::new()),
            "call_expression" => {
                let args = parts.iter().find(|n| n.kind() == "type_arguments");
                let args = args.map(|n| kids(*n)).unwrap_or_default().into_iter();
                let args: Vec<Written> = args.map(|n| written(n, self.source)).collect();
                match first() {
                    Some(name) if name.kind() == "identifier" => {
                        let name = self.text(name);
                        Written::Binding(arc(name), Box::new(path(name, args)))
                    }
                    Some(on) => match next(on) {
                        Written::Assoc(on, _, name) => {
                            Written::Assoc(on, Some(Box::new(Written::Unknown)), name)
                        }
                        // `each(1) { … }`
                        other if on.kind() == "call_expression" => other,
                        _ => Written::Unknown,
                    },
                    None => Written::Unknown,
                }
            }
            "navigation_expression" => match &parts[..] {
                [on, .., name] if !has_token(node, "::") && name.kind() == "identifier" => {
                    Written::Assoc(Box::new(next(*on)), None, arc(self.text(*name)))
                }
                _ => Written::Unknown,
            },
            "as_expression" => parts
                .last()
                .map_or(Written::Unknown, |n| match is_type(*n) {
                    true => written(*n, self.source),
                    false => Written::Unknown,
                }),
            "is_expression" => path("bool", Vec::new()),
            "parenthesized_expression" | "unary_expression" | "annotated_expression" => {
                match text(node, self.source).starts_with('!') {
                    true => path("bool", Vec::new()),
                    false => parts.last().map_or(Written::Unknown, |n| next(*n)),
                }
            }
            "object_literal" => self
                .supers(node)
                .into_iter()
                .next()
                .unwrap_or(Written::Unknown),
            "binary_expression" => {
                if let Some((called, of)) = super::walk::compared_call(node, self.source) {
                    return match called.kind() {
                        "identifier" => {
                            let name = self.text(called);
                            Written::Binding(arc(name), Box::new(path(name, vec![of])))
                        }
                        _ => next(called),
                    };
                }
                let word = operator(node, self.source);
                match word {
                    "?:" => first().map_or(Written::Unknown, next),
                    "==" | "!=" | "===" | "!==" | "<" | ">" | "<=" | ">=" | "&&" | "||" => {
                        path("bool", Vec::new())
                    }
                    _ => Written::Unknown,
                }
            }
            "if_expression" => {
                let mut branches = parts.iter().skip(1).map(|n| match n.kind() {
                    "block" => kids(*n)
                        .into_iter()
                        .next_back()
                        .map_or(Written::Unknown, next),
                    _ => next(*n),
                });
                let known = branches.find(|w| *w != Written::Unknown);
                known.unwrap_or(Written::Unknown)
            }
            _ => Written::Unknown,
        }
    }

    /// Declarations inside a body: local classes, objects and functions. An explicit stack, since expressions nest
    /// without bound.
    fn within(&mut self, node: Node, owner: u32) {
        let mut stack: Vec<Node> = kids(node).into_iter().rev().collect();
        while let Some(node) = stack.pop() {
            match node.kind() {
                "class_declaration" => self.class(node, Some(owner)),
                "object_declaration" => self.object(node, Some(owner)),
                "function_declaration" => self.function(node, owner, false, true),
                "object_literal" => {
                    let supers = self.supers(node);
                    let body = child(node, "class_body").unwrap_or(node);
                    match body == node {
                        // `object : Base() {}` always has a body; without one there is nothing to define.
                        true => stack.extend(kids(node).into_iter().rev()),
                        false => self.anonymous(node, body, owner, supers),
                    }
                }
                _ => stack.extend(kids(node).into_iter().rev()),
            }
        }
    }
}

pub(super) fn number(text: &str) -> &'static str {
    let hex = text.starts_with("0x") || text.starts_with("0X");
    let lower = text.to_ascii_lowercase();
    if lower.ends_with("ul") {
        return "ulong";
    }
    if lower.ends_with('u') {
        return "uint";
    }
    match text.as_bytes().last() {
        Some(b'L') => "long",
        Some(b'f' | b'F') if !hex => "float",
        _ if !hex && text.contains(['.', 'e', 'E']) => "double",
        _ => "int",
    }
}

/// The sign between two sides.
pub(super) fn operator<'a>(node: Node, source: &'a str) -> &'a str {
    let mut parts = node.walk();
    let found = node
        .children(&mut parts)
        .find(|n| !n.is_named() && n.kind() != "(");
    found.map_or("", |n| text(n, source))
}
