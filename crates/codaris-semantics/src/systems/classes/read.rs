//! What a Java or C# file declares: packages and namespaces, imports, types, their members and signatures.

use super::super::{arc, field, kids, span, text, DefInfo, Span, Written};
use super::library;
use std::collections::HashMap;
use std::sync::Arc;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Marks {
    /// Belongs to the type, not to a value of it.
    pub fixed: bool,
    pub private: bool,
    /// C#: written for one interface, and called through that alone. Kotlin: there for programs built earlier.
    pub hidden: bool,
    /// A constructor.
    pub makes: bool,
    /// C#: `static R M(this T value)`.
    pub extends: bool,
    /// Written out here: a method of an interface that has a body is not one to fill in.
    pub body: bool,
    /// Kotlin: written inside another function, and only to be called there.
    pub near: bool,
    /// Kotlin: meant only where nothing else is: `@LowPriorityInOverloadResolution`.
    pub late: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Func {
    pub def: u32,
    pub name: Arc<str>,
    /// Position of its type among those of the file.
    pub owner: u32,
    pub generics: Vec<(Arc<str>, Vec<Written>)>,
    pub params: Vec<Written>,
    /// Names of the parameters, which C# can call them by.
    pub names: Vec<Arc<str>>,
    /// Arguments that cannot be left out.
    pub least: usize,
    /// A parameter takes any number of arguments: the last one, or in Kotlin one with others behind it.
    pub open: bool,
    pub behind: usize,
    pub result: Written,
    pub marks: Marks,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Type {
    pub def: u32,
    pub name: Arc<str>,
    pub space: Arc<str>,
    pub outer: Option<u32>,
    pub generics: Vec<(Arc<str>, Vec<Written>)>,
    pub supers: Vec<Written>,
    pub interface: bool,
    /// C#: a `struct` or an `enum`, which nothing can be missing from without a `?`.
    pub value: bool,
    pub choice: bool,
    /// Seen by the type it stands in alone, and not by what extends that one.
    pub private: bool,
    /// C#: what `implicit operator` turns into what.
    pub turns: Vec<(Written, Written)>,
    /// Kotlin: its members are also reached through the type it stands in.
    pub companion: bool,
    /// Kotlin: stands for a file.
    pub facade: bool,
    pub fields: Vec<(Arc<str>, Written)>,
    /// Positions among the functions of the file.
    pub funcs: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Import {
    pub path: Vec<Arc<str>>,
    /// `import a.b.*`, `using A.B`.
    pub all: bool,
    pub fixed: bool,
    pub alias: Option<Arc<str>>,
    /// `global using`: holds in every file.
    pub everywhere: bool,
}

/// Kotlin: `typealias Names = List<String>`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Alias {
    pub space: Arc<str>,
    pub name: Arc<str>,
    pub generics: Vec<Arc<str>>,
    pub ty: Written,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct Decl {
    pub(super) kotlin: bool,
    /// The package of a Kotlin file, which may declare no class to know it by.
    pub(super) space: Option<Arc<str>>,
    pub(super) aliases: Vec<Alias>,
    pub(super) imports: Vec<Import>,
    pub(super) types: Vec<Type>,
    pub(super) funcs: Vec<Func>,
}

#[derive(Default)]
pub(super) struct Reader<'a> {
    pub source: &'a str,
    /// C#, and not Java.
    pub sharp: bool,
    pub decl: Decl,
    pub infos: Vec<DefInfo>,
    pub spans: Vec<Span>,
    /// Definitions by where their node starts, to find them again: types, functions, properties.
    pub types: HashMap<usize, u32>,
    pub starts: HashMap<usize, u32>,
    space: Arc<str>,
}

pub(super) const TYPES: &[&str] = &[
    "class_declaration",
    "interface_declaration",
    "enum_declaration",
    "record_declaration",
    "struct_declaration",
    "annotation_type_declaration",
    "delegate_declaration",
];

/// The names of `a.b.C`, without type arguments.
pub(super) fn dotted(node: Node, source: &str) -> Vec<Arc<str>> {
    match node.kind() {
        "identifier" | "type_identifier" => vec![arc(text(node, source))],
        "scoped_identifier"
        | "qualified_name"
        | "scoped_type_identifier"
        | "generic_type"
        | "generic_name"
        | "alias_qualified_name" => {
            let parts = kids(node).into_iter();
            parts
                .filter(|n| {
                    !matches!(
                        n.kind(),
                        "type_arguments"
                            | "type_argument_list"
                            | "annotation"
                            | "marker_annotation"
                    )
                })
                .flat_map(|n| dotted(n, source))
                .collect()
        }
        _ => Vec::new(),
    }
}

fn arguments(node: Node, source: &str) -> Vec<Written> {
    // Those of the last name: `Map.Entry<K, V>`.
    let own = kids(node)
        .into_iter()
        .rev()
        .find(|n| matches!(n.kind(), "type_arguments" | "type_argument_list"));
    match own {
        Some(list) => kids(list).into_iter().map(|a| written(a, source)).collect(),
        None => kids(node)
            .into_iter()
            .last()
            .filter(|n| matches!(n.kind(), "generic_name" | "generic_type"))
            .map_or_else(Vec::new, |n| arguments(n, source)),
    }
}

pub(super) fn written(node: Node, source: &str) -> Written {
    let word = |name: &str, args| Written::Path(vec![arc(name)], args);
    let of = |name: &str| field(node, name).map_or(Written::Unknown, |n| written(n, source));
    match node.kind() {
        "identifier" | "type_identifier" => match text(node, source) {
            "var" | "dynamic" => Written::Unknown,
            name => word(name, Vec::new()),
        },
        "scoped_type_identifier"
        | "generic_type"
        | "qualified_name"
        | "generic_name"
        | "scoped_identifier" => Written::Path(dotted(node, source), arguments(node, source)),
        // `global::A.B`, `alias::A`.
        "alias_qualified_name" => {
            field(node, "name").map_or(Written::Unknown, |n| written(n, source))
        }
        "integral_type"
        | "floating_point_type"
        | "boolean_type"
        | "void_type"
        | "predefined_type" => word(plain(text(node, source)), Vec::new()),
        "array_type" => {
            let element = field(node, "element").or_else(|| field(node, "type"));
            let element = element.map_or(Written::Unknown, |n| written(n, source));
            // `int[][]` has its dimensions in one node.
            let shape = field(node, "dimensions").map_or(1, |d| {
                text(d, source)
                    .bytes()
                    .filter(|b| *b == b'[')
                    .count()
                    .clamp(1, 8)
            });
            (0..shape).fold(element, |inner, _| word("[]", vec![inner]))
        }
        "nullable_type" => match of("type") {
            // `int?` is another type than `int`; `string?` is not.
            Written::Path(path, args)
                if args.is_empty()
                    && matches!(&path[..], [name] if !matches!(&**name, "string" | "object")
                        && (library::is_basic(name) || library::is_closed(name))) =>
            {
                Written::Path(path, vec![word(library::BOXED, Vec::new())])
            }
            Written::Path(path, _) if matches!(&path[..], [name] if matches!(&**name, "string" | "object" | "[]")) => {
                of("type")
            }
            // Whether it is a type of its own shows once it is known what the name means.
            ty @ Written::Path(..) => word(library::MAYBE, vec![ty]),
            ty => ty,
        },
        "ref_type" | "scoped_type" => of("type"),
        "annotated_type" | "type_bound" | "catch_type" => kids(node)
            .into_iter()
            .rfind(|n| !matches!(n.kind(), "annotation" | "marker_annotation"))
            .map_or(Written::Unknown, |n| written(n, source)),
        // `? extends T` hands out a T.
        "wildcard" => kids(node)
            .into_iter()
            .rfind(|n| !matches!(n.kind(), "annotation" | "marker_annotation" | "super"))
            .map_or(Written::Unknown, |n| written(n, source)),
        "tuple_type" => {
            let parts: Vec<(Arc<str>, Written)> = kids(node)
                .into_iter()
                .enumerate()
                .map(|(at, one)| {
                    let name = field(one, "name").map(|n| arc(text(n, source)));
                    let ty = field(one, "type").map_or(Written::Unknown, |t| written(t, source));
                    (name.unwrap_or_else(|| arc(&format!("Item{}", at + 1))), ty)
                })
                .collect();
            Written::Record(parts, Vec::new())
        }
        _ => Written::Unknown,
    }
}

/// One name for each basic type.
pub(super) fn plain(name: &str) -> &str {
    match name {
        "String" => "string",
        "Object" => "object",
        "Boolean" | "boolean" => "bool",
        "Integer" | "Int32" => "int",
        "Character" | "Char" => "char",
        "Long" | "Int64" => "long",
        "Double" => "double",
        "Float" | "Single" => "float",
        "Short" | "Int16" => "short",
        "Byte" => "byte",
        name => name,
    }
}

/// `int values[]`: the brackets behind the name belong to the type.
fn shaped(ty: Written, declarator: Node, source: &str) -> Written {
    let shape = field(declarator, "dimensions").map_or(0, |d| {
        text(d, source)
            .bytes()
            .filter(|b| *b == b'[')
            .count()
            .min(8)
    });
    (0..shape).fold(ty, |inner, _| Written::Path(vec![arc("[]")], vec![inner]))
}

pub(super) struct Param<'a> {
    pub name: Option<&'a str>,
    pub ty: Written,
    pub open: bool,
    pub optional: bool,
    pub receiver: bool,
}

/// Parameters in the forms of both languages.
pub(super) fn params<'a>(list: Node, source: &'a str) -> Vec<Param<'a>> {
    let mut out = Vec::new();
    for one in kids(list) {
        match one.kind() {
            "formal_parameter" | "parameter" | "record_pattern_component" => {
                let name = field(one, "name").map(|n| text(n, source));
                let ty = field(one, "type").map_or(Written::Unknown, |t| written(t, source));
                let ty = shaped(ty, one, source);
                let modifiers: Vec<Node> = kids(one)
                    .into_iter()
                    .filter(|n| n.kind() == "modifier")
                    .collect();
                out.push(Param {
                    name,
                    ty,
                    open: false,
                    optional: kids(one).last().is_some_and(|last| {
                        one.kind() == "parameter"
                            && field(one, "name").is_some_and(|n| last.start_byte() > n.end_byte())
                    }),
                    receiver: modifiers.iter().any(|m| text(*m, source) == "this"),
                });
            }
            "spread_parameter" => {
                let parts = kids(one);
                let declared = parts.iter().rfind(|n| n.kind() == "variable_declarator");
                let ty = parts.iter().find(|n| {
                    !matches!(
                        n.kind(),
                        "modifiers" | "annotation" | "marker_annotation" | "variable_declarator"
                    )
                });
                let ty = ty.map_or(Written::Unknown, |t| written(*t, source));
                out.push(Param {
                    name: declared
                        .and_then(|d| field(*d, "name"))
                        .map(|n| text(n, source)),
                    ty: Written::Path(vec![arc("[]")], vec![ty]),
                    open: true,
                    optional: true,
                    receiver: false,
                });
            }
            _ => {}
        }
    }
    // C#: `params T[] rest` stands in the list without a node of its own.
    if list.kind() == "parameter_list" {
        if let (Some(ty), Some(name)) = (field(list, "type"), field(list, "name")) {
            out.push(Param {
                name: Some(text(name, source)),
                ty: written(ty, source),
                open: true,
                optional: true,
                receiver: false,
            });
        }
    }
    out
}

/// Words such as `static`, wherever the grammar puts them.
fn marked(node: Node, source: &str, word: &str) -> bool {
    kids(node).into_iter().any(|n| match n.kind() {
        "modifier" => text(n, source) == word,
        "modifiers" => text(n, source).split_whitespace().any(|w| w == word),
        _ => false,
    })
}

fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    kids(node).into_iter().find(|n| n.kind() == kind)
}

fn generics(node: Node, source: &str) -> Vec<(Arc<str>, Vec<Written>)> {
    let list = field(node, "type_parameters").or_else(|| child(node, "type_parameter_list"));
    let mut out: Vec<(Arc<str>, Vec<Written>)> = Vec::new();
    for one in list.map(kids).unwrap_or_default() {
        let name = field(one, "name")
            .or_else(|| child(one, "type_identifier"))
            .or_else(|| child(one, "identifier"));
        let Some(name) = name else { continue };
        let bounds = child(one, "type_bound").map(kids).unwrap_or_default();
        let bounds = bounds.into_iter().map(|b| written(b, source)).collect();
        out.push((arc(text(name, source)), bounds));
    }
    for clause in kids(node) {
        if clause.kind() != "type_parameter_constraints_clause" {
            continue;
        }
        let Some(name) = child(clause, "identifier").map(|n| text(n, source)) else {
            continue;
        };
        let bounds = kids(clause)
            .into_iter()
            .filter_map(|c| match field(c, "type") {
                Some(ty) => Some(written(ty, source)),
                None => matches!(text(c, source), "struct" | "unmanaged")
                    .then(|| Written::Path(vec![arc(library::VALUE)], Vec::new())),
            });
        let bounds: Vec<Written> = bounds.collect();
        if let Some(own) = out.iter_mut().find(|g| &*g.0 == name) {
            own.1 = bounds;
        }
    }
    out
}

impl<'a> Reader<'a> {
    pub fn new(source: &'a str, sharp: bool) -> Self {
        Reader {
            source,
            sharp,
            space: arc(""),
            ..Self::default()
        }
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

    fn import(&mut self, node: Node) {
        let words = text(node, self.source);
        let has = |word: &str| words.split_whitespace().any(|w| w == word);
        if node.kind() == "import_declaration" {
            let Some(name) = kids(node).into_iter().next() else {
                return;
            };
            self.decl.imports.push(Import {
                path: dotted(name, self.source),
                all: child(node, "asterisk").is_some(),
                fixed: has("static"),
                alias: None,
                everywhere: false,
            });
            return;
        }
        let alias = field(node, "name").map(|n| arc(text(n, self.source)));
        let target = kids(node).into_iter().last();
        self.decl.imports.push(Import {
            path: target.map_or_else(Vec::new, |n| dotted(n, self.source)),
            all: alias.is_none(),
            fixed: has("static"),
            alias,
            everywhere: words.trim_start().starts_with("global"),
        });
    }

    /// Reads declarations below a node, those inside functions too: local and anonymous classes.
    /// An explicit stack, because expressions nest without bound.
    pub fn scan(&mut self, node: Node, outer: Option<u32>) {
        let mut stack = vec![(node, outer)];
        while let Some((node, outer)) = stack.pop() {
            match node.kind() {
                "package_declaration" => {
                    let name = kids(node).into_iter().last();
                    let name = name.map_or_else(Vec::new, |n| dotted(n, self.source));
                    self.space = arc(&name.join("."));
                }
                "import_declaration" | "using_directive" => self.import(node),
                "namespace_declaration" | "file_scoped_namespace_declaration" => {
                    let name = field(node, "name");
                    let name = name.map_or_else(Vec::new, |n| dotted(n, self.source));
                    let before = self.space.clone();
                    self.space = match before.is_empty() {
                        true => arc(&name.join(".")),
                        false => arc(&format!("{before}.{}", name.join("."))),
                    };
                    if let Some(body) = field(node, "body") {
                        self.scan(body, outer);
                        self.space = before;
                    }
                }
                kind if TYPES.contains(&kind) => self.type_declaration(node, outer),
                "local_function_statement" => {
                    if let Some(name) = field(node, "name") {
                        let name = text(name, self.source);
                        let def = self.define(name, None, "function", node);
                        self.starts.insert(node.start_byte(), def);
                    }
                    stack.extend(kids(node).into_iter().map(|n| (n, outer)));
                }
                "object_creation_expression" | "enum_constant" => {
                    if let Some(body) = child(node, "class_body") {
                        self.anonymous(node, body, outer);
                    }
                    let rest = kids(node).into_iter().filter(|n| n.kind() != "class_body");
                    stack.extend(rest.map(|n| (n, outer)));
                }
                _ => {
                    let mut below = kids(node);
                    below.reverse();
                    stack.extend(below.into_iter().map(|n| (n, outer)));
                }
            }
        }
    }

    /// `new Visitor() { … }`: a type of its own that nobody can name.
    fn anonymous(&mut self, node: Node, body: Node, outer: Option<u32>) {
        let parent = match field(node, "type") {
            Some(ty) => written(ty, self.source),
            None => outer.map_or(Written::Unknown, |o| {
                Written::Path(vec![self.decl.types[o as usize].name.clone()], Vec::new())
            }),
        };
        let base = match &parent {
            Written::Path(path, _) => path.last().cloned(),
            _ => None,
        };
        let name = format!("{}$anonymous", base.as_deref().unwrap_or("class"));
        let def = self.define(&name, None, "class", body);
        self.types.insert(body.start_byte(), def);
        let at = self.add(def, &name, outer, Vec::new(), vec![parent], false);
        self.members(body, at);
    }

    fn add(
        &mut self,
        def: u32,
        name: &str,
        outer: Option<u32>,
        generics: Vec<(Arc<str>, Vec<Written>)>,
        supers: Vec<Written>,
        interface: bool,
    ) -> u32 {
        self.decl.types.push(Type {
            def,
            name: arc(name),
            space: self.space.clone(),
            outer,
            generics,
            supers,
            interface,
            value: false,
            choice: false,
            private: false,
            turns: Vec::new(),
            companion: false,
            facade: false,
            fields: Vec::new(),
            funcs: Vec::new(),
        });
        self.decl.types.len() as u32 - 1
    }

    fn type_declaration(&mut self, node: Node, outer: Option<u32>) {
        let Some(name) = field(node, "name").map(|n| text(n, self.source)) else {
            return;
        };
        let kind = match node.kind() {
            "interface_declaration" | "annotation_type_declaration" => "interface",
            "enum_declaration" => "enum",
            "record_declaration" => "record",
            "struct_declaration" => "struct",
            "delegate_declaration" => "delegate",
            _ => "class",
        };
        let around = outer.map(|o| self.decl.types[o as usize].name.clone());
        let def = self.define(name, around.as_deref(), kind, node);
        self.types.insert(node.start_byte(), def);
        let mut supers = Vec::new();
        for part in kids(node) {
            match part.kind() {
                "superclass" => {
                    supers.extend(kids(part).into_iter().map(|t| written(t, self.source)))
                }
                "super_interfaces" | "extends_interfaces" => {
                    let list = kids(part).into_iter().flat_map(kids);
                    supers.extend(list.map(|t| written(t, self.source)));
                }
                "base_list" => {
                    for base in kids(part) {
                        match base.kind() {
                            "argument_list" => {}
                            "primary_constructor_base_type" => {
                                supers.extend(field(base, "type").map(|t| written(t, self.source)))
                            }
                            _ => supers.push(written(base, self.source)),
                        }
                    }
                }
                _ => {}
            }
        }
        // What javac puts above it without a word.
        let above = match node.kind() {
            "annotation_type_declaration" => Some("Annotation"),
            "enum_declaration" if !self.sharp => Some("Enum"),
            _ => None,
        };
        supers.extend(above.map(|name| Written::Path(vec![arc(name)], Vec::new())));
        let own = generics(node, self.source);
        let at = self.add(def, name, outer, own, supers, kind == "interface");
        // `record struct Point(int X)`
        let record = kind == "record" && {
            let mut cursor = node.walk();
            let mut parts = node.children(&mut cursor);
            parts.any(|n| n.kind() == "struct")
        };
        let said = |word: &str| marked(node, self.source, word);
        let inside = outer.is_some_and(|o| !self.decl.types[o as usize].interface);
        let private = said("private") && !said("protected")
            || self.sharp && inside && !["public", "internal", "protected"].into_iter().any(said);
        let ty = &mut self.decl.types[at as usize];
        ty.choice = kind == "enum";
        ty.private = private;
        ty.value = ty.choice || kind == "struct" || record;
        if kind == "delegate" {
            // Called through a value, like the one method of an interface.
            let list = field(node, "parameters").map(|p| params(p, self.source));
            let list = list.unwrap_or_default();
            let result = field(node, "type").map_or(Written::Unknown, |t| written(t, self.source));
            self.push_func(
                def,
                "Invoke",
                at,
                Vec::new(),
                &list,
                result,
                Marks::default(),
            );
            self.decl.types[at as usize].interface = true;
            return;
        }
        // `record Point(int x, int y)`, `class Service(ILogger log)`.
        let heads = field(node, "parameters").or_else(|| child(node, "parameter_list"));
        if let Some(heads) = heads {
            let list = params(heads, self.source);
            for one in &list {
                if let Some(name) = one.name {
                    let ty = one.ty.clone();
                    self.decl.types[at as usize].fields.push((arc(name), ty));
                }
            }
            let marks = Marks {
                makes: true,
                ..Marks::default()
            };
            self.push_func(def, name, at, Vec::new(), &list, Written::Unknown, marks);
        }
        if let Some(body) = field(node, "body") {
            self.members(body, at);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_func(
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
        self.decl.funcs.push(Func {
            def,
            name: arc(name),
            owner,
            generics,
            least: list.iter().filter(|p| !p.optional && !p.receiver).count(),
            open: list.last().is_some_and(|p| p.open),
            behind: 0,
            params: list.iter().map(|p| p.ty.clone()).collect(),
            names: list.iter().map(|p| arc(p.name.unwrap_or(""))).collect(),
            result,
            marks: Marks {
                extends: list.first().is_some_and(|p| p.receiver),
                ..marks
            },
        });
        self.decl.types[owner as usize].funcs.push(position);
    }

    fn function(&mut self, node: Node, owner: u32) {
        let makes = matches!(
            node.kind(),
            "constructor_declaration" | "compact_constructor_declaration"
        );
        let holder = self.decl.types[owner as usize].name.clone();
        let name = match field(node, "name") {
            Some(name) => text(name, self.source),
            None => return,
        };
        let def = self.define(name, Some(&holder), "method", node);
        self.starts.insert(node.start_byte(), def);
        let list = field(node, "parameters").map(|p| params(p, self.source));
        let list = match list {
            Some(list) => list,
            // `record Range(int low) { Range { check(); } }` stands in for the one of the header.
            None if node.kind() == "compact_constructor_declaration" => {
                let own = &self.decl.types[owner as usize].funcs;
                let own = own.iter().map(|at| *at as usize);
                let header = own.into_iter().find(|at| self.decl.funcs[*at].marks.makes);
                if let Some(at) = header {
                    self.decl.funcs[at].def = def;
                }
                return;
            }
            // An element of an annotation: `String value() default "";`
            None => Vec::new(),
        };
        let result = field(node, "type").or_else(|| field(node, "returns"));
        let result = result.map_or(Written::Unknown, |t| {
            shaped(written(t, self.source), node, self.source)
        });
        let marks = Marks {
            fixed: marked(node, self.source, "static"),
            // `void IShape.Draw()` can only be reached through the interface.
            hidden: kids(node)
                .iter()
                .any(|n| n.kind() == "explicit_interface_specifier"),
            private: marked(node, self.source, "private"),
            makes,
            extends: false,
            body: field(node, "body").is_some(),
            near: false,
            late: false,
        };
        let own = generics(node, self.source);
        self.push_func(def, name, owner, own, &list, result, marks);
    }

    /// An operator or a destructor: no call names it, and it calls others.
    fn unnamed(&mut self, node: Node, name: &str, at: u32) {
        let holder = self.decl.types[at as usize].name.clone();
        let def = self.define(name, Some(&holder), "method", node);
        self.starts.insert(node.start_byte(), def);
        self.scan(node, Some(at));
    }

    fn members(&mut self, body: Node, at: u32) {
        let own = |reader: &Self| {
            let ty = &reader.decl.types[at as usize];
            Written::Path(vec![ty.name.clone()], Vec::new())
        };
        for one in kids(body) {
            match one.kind() {
                "method_declaration"
                | "constructor_declaration"
                | "annotation_type_element_declaration"
                | "compact_constructor_declaration" => {
                    self.function(one, at);
                    if let Some(body) = field(one, "body") {
                        self.scan(body, Some(at));
                    }
                }
                "operator_declaration" | "destructor_declaration" => {
                    let name = match field(one, "operator") {
                        Some(sign) => format!("operator {}", text(sign, self.source)),
                        None => format!("~{}", self.decl.types[at as usize].name),
                    };
                    self.unnamed(one, &name, at);
                }
                "conversion_operator_declaration" => {
                    let name = field(one, "type").map_or("", |t| text(t, self.source));
                    self.unnamed(one, &format!("operator {name}"), at);
                    let list = field(one, "parameters").map(|p| params(p, self.source));
                    let from = list.and_then(|l| l.into_iter().next()).map(|p| p.ty);
                    let to = field(one, "type").map(|t| written(t, self.source));
                    let mut cursor = one.walk();
                    let unasked = one.children(&mut cursor).any(|n| n.kind() == "implicit");
                    if let (Some(from), Some(to), true) = (from, to, unasked) {
                        self.decl.types[at as usize].turns.push((from, to));
                    }
                }
                "field_declaration" | "constant_declaration" | "event_field_declaration" => {
                    let holder = child(one, "variable_declaration").unwrap_or(one);
                    let ty = field(holder, "type");
                    let ty = ty.map_or(Written::Unknown, |t| written(t, self.source));
                    for declared in kids(holder) {
                        if declared.kind() != "variable_declarator" {
                            continue;
                        }
                        if let Some(name) = field(declared, "name") {
                            let name = arc(text(name, self.source));
                            let ty = shaped(ty.clone(), declared, self.source);
                            self.decl.types[at as usize].fields.push((name, ty));
                        }
                    }
                    self.scan(holder, Some(at));
                }
                "property_declaration" | "event_declaration" | "indexer_declaration" => {
                    let holder = self.decl.types[at as usize].name.clone();
                    let name = field(one, "name").map_or("this[]", |n| text(n, self.source));
                    let def = self.define(name, Some(&holder), "property", one);
                    self.starts.insert(one.start_byte(), def);
                    let ty = field(one, "type");
                    let ty = ty.map_or(Written::Unknown, |t| written(t, self.source));
                    self.decl.types[at as usize].fields.push((arc(name), ty));
                    for part in ["accessors", "value"] {
                        if let Some(part) = field(one, part) {
                            self.scan(part, Some(at));
                        }
                    }
                }
                "enum_constant" | "enum_member_declaration" => {
                    if let Some(name) = field(one, "name") {
                        let field = (arc(text(name, self.source)), own(self));
                        self.decl.types[at as usize].fields.push(field);
                    }
                    self.scan(one, Some(at));
                }
                "enum_body_declarations" | "preproc_if" | "preproc_elif" | "preproc_else" => {
                    self.members(one, at);
                }
                _ => self.scan(one, Some(at)),
            }
        }
    }
}
