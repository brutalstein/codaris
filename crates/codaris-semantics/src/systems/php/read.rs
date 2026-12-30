//! What a PHP file declares: namespaces, imports, classes, interfaces, traits, enums, functions, and their types.

use super::super::{arc, field, kids, span, text, DefInfo, Span};
use super::doc::{self, any, Said};
use std::collections::HashMap;
use std::sync::Arc;
use tree_sitter::Node;

/// Names are the same in any case, but for variables and properties.
pub(super) fn low(name: &str) -> Arc<str> {
    match name.bytes().any(|b| b.is_ascii_uppercase()) {
        true => arc(&name.to_ascii_lowercase()),
        false => arc(name),
    }
}

/// A namespace, and what is imported into it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Scope {
    /// In lower case, as all paths here, without a sign at either end.
    pub space: Arc<str>,
    pub types: HashMap<Arc<str>, Arc<str>>,
    pub funcs: HashMap<Arc<str>, Arc<str>>,
    /// Names given to what is imported, as written, with the last name of what they stand for.
    pub aliases: Vec<(Arc<str>, Arc<str>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Class,
    Interface,
    Trait,
    Enum,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Type {
    pub def: u32,
    pub name: Arc<str>,
    pub kind: Kind,
    pub scope: u32,
    pub templates: Vec<(Arc<str>, Said)>,
    /// What it extends, then what it implements, with type arguments where a comment gives them.
    pub above: Vec<Said>,
    pub traits: Vec<Said>,
    /// `use Logs { log as write; }`: new name, old name.
    pub renamed: Vec<(Arc<str>, Arc<str>)>,
    pub props: HashMap<Arc<str>, Said>,
    /// Positions among the functions of the file.
    pub funcs: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Func {
    pub def: u32,
    pub name: Arc<str>,
    /// Position of its type among those of the file.
    pub owner: Option<u32>,
    pub scope: u32,
    pub params: Vec<(Arc<str>, Said)>,
    pub result: Said,
    pub templates: Vec<(Arc<str>, Said)>,
    /// Only declared: of an interface, or abstract.
    pub bare: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct Decl {
    pub(super) scopes: Vec<Scope>,
    pub(super) types: Vec<Type>,
    pub(super) funcs: Vec<Func>,
}

#[derive(Default)]
pub(super) struct Reader<'a> {
    pub source: &'a str,
    pub decl: Decl,
    pub infos: Vec<DefInfo>,
    pub spans: Vec<Span>,
    /// Definitions by where their node starts: types and functions, by their position in `decl`.
    pub types: HashMap<usize, u32>,
    pub funcs: HashMap<usize, u32>,
    /// Which scope holds at a byte, in rising order.
    pub scopes: Vec<(usize, u32)>,
    /// Types of properties that are only seen from what is put into them; a declaration goes first.
    guessed: Vec<(u32, Arc<str>, Said)>,
}

/// The comment right above a declaration.
pub(super) fn comment<'a>(node: Node, source: &'a str) -> &'a str {
    let above = node.prev_sibling().filter(|n| n.kind() == "comment");
    above.map_or("", |n| text(n, source))
}

/// The name of a variable without its sign.
pub(super) fn variable<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    match node.kind() {
        "variable_name" => text(node, source).strip_prefix('$'),
        "by_ref" => variable(kids(node).into_iter().next()?, source),
        _ => None,
    }
}

/// A type in a declaration.
pub(super) fn declared(node: Node, source: &str) -> Said {
    match node.kind() {
        "named_type" | "name" | "qualified_name" | "relative_name" | "primitive_type" => {
            doc::read(text(node, source)).0
        }
        "optional_type" => {
            let mut all: Vec<Said> = kids(node)
                .into_iter()
                .map(|n| declared(n, source))
                .collect();
            all.push(Said::Plain);
            any(all)
        }
        "union_type" | "intersection_type" | "disjunctive_normal_form_type" | "type_list" => {
            any(kids(node)
                .into_iter()
                .map(|n| declared(n, source))
                .collect())
        }
        "bottom_type" => Said::Plain,
        _ => Said::Nothing,
    }
}

fn best(declared: Said, told: Option<Said>) -> Said {
    match (declared, told) {
        (declared, None) => declared,
        (Said::Nothing, Some(told)) => told,
        (declared, Some(told)) if declared == told => told,
        (declared, Some(told)) => Said::Told(Box::new(declared), Box::new(told)),
    }
}

impl<'a> Reader<'a> {
    pub fn new(source: &'a str) -> Self {
        let decl = Decl {
            scopes: vec![Scope::default()],
            ..Decl::default()
        };
        Reader {
            source,
            decl,
            scopes: vec![(0, 0)],
            ..Self::default()
        }
    }

    fn text(&self, node: Node) -> &'a str {
        text(node, self.source)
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

    fn scope(&self) -> u32 {
        self.decl.scopes.len() as u32 - 1
    }

    fn import(&mut self, node: Node) {
        let mut before = String::new();
        let mut clauses = Vec::new();
        for part in kids(node) {
            match part.kind() {
                "namespace_name" => before = format!("{}\\", self.text(part)),
                "namespace_use_group" => clauses.extend(kids(part)),
                "namespace_use_clause" => clauses.push(part),
                _ => {}
            }
        }
        let whole = field(node, "type").map(|t| self.text(t));
        for clause in clauses {
            let own = field(clause, "type").map(|t| self.text(t)).or(whole);
            let alias = field(clause, "alias");
            let target = kids(clause)
                .into_iter()
                .find(|n| Some(*n) != alias && n.kind() != "function");
            let Some(target) = target else { continue };
            let path = low(format!("{before}{}", self.text(target)).trim_matches('\\'));
            let name = match alias {
                Some(alias) => low(self.text(alias)),
                None => arc(path.rsplit('\\').next().unwrap_or(&path)),
            };
            let given = alias.map(|a| {
                (
                    arc(self.text(a)),
                    arc(path.rsplit('\\').next().unwrap_or(&path)),
                )
            });
            if let Some(scope) = self.decl.scopes.last_mut() {
                scope.aliases.extend(given);
                match own {
                    Some("function") => scope.funcs.insert(name, path),
                    Some("const") => None,
                    _ => scope.types.insert(name, path),
                };
            }
        }
    }

    /// Reads declarations below a node, those inside functions and conditions too.
    pub fn scan(&mut self, node: Node) {
        let mut stack = vec![node];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "namespace_definition" => {
                    let name = field(node, "name").map_or("", |n| self.text(n));
                    self.decl.scopes.push(Scope {
                        space: low(name),
                        ..Scope::default()
                    });
                    self.scopes.push((node.start_byte(), self.scope()));
                    if let Some(body) = field(node, "body") {
                        self.scan(body);
                    }
                }
                "namespace_use_declaration" => self.import(node),
                "class_declaration"
                | "interface_declaration"
                | "trait_declaration"
                | "enum_declaration" => {
                    self.type_declaration(node, field(node, "name"));
                }
                "anonymous_class" => self.type_declaration(node, None),
                "function_definition" => self.function(node, None),
                _ => {
                    let below = kids(node);
                    stack.extend(below.into_iter().rev());
                }
            }
        }
    }

    fn type_declaration(&mut self, node: Node, name: Option<Node>) {
        let mut above = Vec::new();
        for part in kids(node) {
            if matches!(part.kind(), "base_clause" | "class_interface_clause") {
                above.extend(kids(part).into_iter().map(|n| declared(n, self.source)));
            }
        }
        let comment = comment(node, self.source);
        for rest in doc::tagged(
            comment,
            &[
                "extends",
                "implements",
                "template-extends",
                "template-implements",
            ],
        ) {
            let (said, _) = doc::read(rest);
            let same = |a: &str, b: &str| a.rsplit('\\').next() == b.rsplit('\\').next();
            // `@implements IteratorAggregate<int, Foo>` is read as the list it is.
            let place = above.iter_mut().find(|own| match (&**own, &said) {
                (Said::Name(own, _), Said::Name(told, _)) => same(own, told),
                (Said::Name(..), Said::List(_)) => rest.contains("Iterator"),
                _ => false,
            });
            match (place, &said) {
                (_, Said::List(_)) => above.push(said),
                (Some(place), _) => *place = said,
                _ => {}
            }
        }
        let (kind, word) = match node.kind() {
            "interface_declaration" => (Kind::Interface, "interface"),
            "trait_declaration" => (Kind::Trait, "trait"),
            "enum_declaration" => (Kind::Enum, "enum"),
            _ => (Kind::Class, "class"),
        };
        let name = match name {
            Some(name) => arc(self.text(name)),
            None => {
                let base = above.iter().find_map(|s| match s {
                    Said::Name(name, _) => name.rsplit('\\').next(),
                    _ => None,
                });
                arc(&format!("{}@anonymous", base.unwrap_or("class")))
            }
        };
        let def = self.define(&name, None, word, node);
        let at = self.decl.types.len() as u32;
        self.types.insert(node.start_byte(), at);
        self.decl.types.push(Type {
            def,
            name: name.clone(),
            kind,
            scope: self.scope(),
            templates: doc::templates(comment),
            above,
            traits: Vec::new(),
            renamed: Vec::new(),
            props: doc::named(comment, &["property", "property-read"])
                .into_iter()
                .collect(),
            funcs: Vec::new(),
        });
        for member in field(node, "body").map(kids).unwrap_or_default() {
            self.member(member, at);
        }
        let (own, others) = std::mem::take(&mut self.guessed)
            .into_iter()
            .partition(|(owner, ..)| *owner == at);
        self.guessed = others;
        for (owner, name, said) in own {
            self.put(owner, &name, said);
        }
    }

    fn put(&mut self, owner: u32, name: &str, said: Said) {
        if said != Said::Nothing {
            let props = &mut self.decl.types[owner as usize].props;
            props.entry(arc(name)).or_insert(said);
        }
    }

    fn member(&mut self, node: Node, owner: u32) {
        match node.kind() {
            "method_declaration" => self.function(node, Some(owner)),
            "use_declaration" => {
                for part in kids(node) {
                    if part.kind() != "use_list" {
                        let said = declared(part, self.source);
                        self.decl.types[owner as usize].traits.push(said);
                        continue;
                    }
                    for clause in kids(part)
                        .into_iter()
                        .filter(|c| c.kind() == "use_as_clause")
                    {
                        let names: Vec<Node> = kids(clause)
                            .into_iter()
                            .filter(|n| n.kind() != "visibility_modifier")
                            .collect();
                        if let [old, new] = names[..] {
                            let old = self.text(old).rsplit(':').next().unwrap_or_default();
                            let pair = (low(self.text(new)), low(old));
                            self.decl.types[owner as usize].renamed.push(pair);
                        }
                    }
                }
            }
            "property_declaration" => {
                let own = field(node, "type").map_or(Said::Nothing, |t| declared(t, self.source));
                let said = best(own, doc::tag(comment(node, self.source), "var"));
                for one in kids(node)
                    .into_iter()
                    .filter(|n| n.kind() == "property_element")
                {
                    let name = field(one, "name").and_then(|n| variable(n, self.source));
                    if let Some(name) = name {
                        self.put(owner, name, said.clone());
                    }
                }
            }
            _ => {}
        }
    }

    fn function(&mut self, node: Node, owner: Option<u32>) {
        let Some(name) = field(node, "name").map(|n| self.text(n)) else {
            return;
        };
        let holder = owner.map(|o| self.decl.types[o as usize].name.clone());
        let kind = if owner.is_some() {
            "method"
        } else {
            "function"
        };
        let def = self.define(name, holder, kind, node);
        let above = comment(node, self.source);
        let told = doc::named(above, &["param"]);
        let mut params = Vec::new();
        for one in field(node, "parameters").map(kids).unwrap_or_default() {
            let Some(name) = field(one, "name").and_then(|n| variable(n, self.source)) else {
                continue;
            };
            let own = field(one, "type").map_or(Said::Nothing, |t| declared(t, self.source));
            let told = told.iter().find(|t| &*t.0 == name).map(|t| t.1.clone());
            let mut said = best(
                own,
                told.or_else(|| doc::tag(comment(one, self.source), "var")),
            );
            if one.kind() == "property_promotion_parameter" {
                if let Some(owner) = owner {
                    self.put(owner, name, said.clone());
                }
            }
            if one.kind() == "variadic_parameter" {
                said = Said::List(Box::new(said));
            }
            params.push((arc(name), said));
        }
        let own = field(node, "return_type").map_or(Said::Nothing, |t| declared(t, self.source));
        let mut result = best(own, doc::tag(above, "return"));
        let position = self.decl.funcs.len() as u32;
        self.funcs.insert(node.start_byte(), position);
        self.decl.funcs.push(Func {
            def,
            name: arc(name),
            owner,
            scope: self.scope(),
            params: params.clone(),
            result: Said::Nothing,
            templates: doc::templates(above),
            bare: field(node, "body").is_none(),
        });
        if let Some(owner) = owner {
            self.decl.types[owner as usize].funcs.push(position);
        }
        if let Some(body) = field(node, "body") {
            let given = self.inside(body, owner, &params);
            if matches!(&result, Said::Nothing) {
                result = given;
            }
        }
        self.decl.funcs[position as usize].result = result;
    }

    /// Goes through a body once: classes and functions written in it, what is put into properties, and what is returned.
    fn inside(&mut self, body: Node, owner: Option<u32>, params: &[(Arc<str>, Said)]) -> Said {
        let mut given = Vec::new();
        let mut open = false;
        let mut stack = vec![(body, true)];
        while let Some((node, own)) = stack.pop() {
            match node.kind() {
                "function_definition" => {
                    self.function(node, None);
                    continue;
                }
                "class_declaration"
                | "interface_declaration"
                | "trait_declaration"
                | "enum_declaration" => {
                    self.type_declaration(node, field(node, "name"));
                    continue;
                }
                "anonymous_class" => {
                    self.type_declaration(node, None);
                    let list = kids(node).into_iter().filter(|n| n.kind() == "arguments");
                    stack.extend(list.map(|n| (n, own)));
                    continue;
                }
                "assignment_expression" => {
                    let left =
                        field(node, "left").filter(|l| l.kind() == "member_access_expression");
                    if let (Some(left), Some(right), Some(owner)) =
                        (left, field(node, "right"), owner)
                    {
                        let this = field(left, "object").is_some_and(|o| self.text(o) == "$this");
                        let name = field(left, "name").filter(|n| n.kind() == "name" && this);
                        if let Some(name) = name {
                            let said = self.simple(right, params);
                            self.guessed.push((owner, arc(self.text(name)), said));
                        }
                    }
                }
                "return_statement" if own => {
                    let value = kids(node).into_iter().next();
                    match value.map(|v| self.simple(v, params)) {
                        Some(Said::Nothing) | None => open = true,
                        Some(said) if !given.contains(&said) => given.push(said),
                        _ => {}
                    }
                }
                _ => {}
            }
            let own = own && !matches!(node.kind(), "anonymous_function" | "arrow_function");
            stack.extend(kids(node).into_iter().rev().map(|n| (n, own)));
        }
        match open {
            true => Said::Nothing,
            false => any(given),
        }
    }

    /// The type of what needs no other declaration to be known.
    fn simple(&self, node: Node, params: &[(Arc<str>, Said)]) -> Said {
        match node.kind() {
            "object_creation_expression" => {
                let made = kids(node).into_iter().next();
                match made
                    .filter(|n| matches!(n.kind(), "name" | "qualified_name" | "relative_name"))
                {
                    Some(name) => declared(name, self.source),
                    None => Said::Nothing,
                }
            }
            "variable_name" => match variable(node, self.source) {
                Some("this") => Said::Late,
                Some(name) => {
                    let one = params.iter().find(|p| &*p.0 == name);
                    one.map_or(Said::Nothing, |p| p.1.clone())
                }
                None => Said::Nothing,
            },
            "member_access_expression" => {
                let this = field(node, "object").is_some_and(|o| self.text(o) == "$this");
                let name = field(node, "name").filter(|n| n.kind() == "name" && this);
                name.map_or(Said::Nothing, |n| Said::Property(arc(self.text(n))))
            }
            "integer" | "float" | "string" | "encapsed_string" | "boolean" | "null" | "heredoc" => {
                Said::Plain
            }
            "parenthesized_expression" => kids(node)
                .into_iter()
                .next()
                .map_or(Said::Nothing, |n| self.simple(n, params)),
            _ => Said::Nothing,
        }
    }
}
