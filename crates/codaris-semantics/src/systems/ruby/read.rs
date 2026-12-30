//! What a Ruby file defines, and how values move through it.
//!
//! Ruby writes no types, so a body is read as places that values are put into: parameters and locals, instance
//! variables, results. What each place holds is worked out when all files are known.

use super::super::{arc, field, kids, line, span, text, DefInfo, Span, MAX_DEPTH};
use std::collections::HashMap;
use std::sync::Arc;
use tree_sitter::Node;

/// Where a value comes from.
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) enum Expr {
    #[default]
    Unknown,
    /// A value of Ruby's own class of this name: `"a"`, `:a`, `1`.
    Core(&'static str),
    List(Box<Expr>),
    /// A hash: each value, with its key where that is written out.
    Map(Vec<(Option<Arc<str>>, Expr)>),
    /// `order[:owner]`: a value of a hash by its key.
    Key(Box<Expr>, Arc<str>),
    This,
    Const(Arc<[Arc<str>]>),
    /// A parameter or local of the body, by its place among them.
    Local(u32),
    Ivar(Arc<str>),
    /// What a method hands back: called on, name, what its block hands back.
    Call(Option<Box<Expr>>, Arc<str>, Option<Box<Expr>>),
    /// `super`
    Super,
    /// What a block is handed: by which call, at which place, whether as one of several.
    Handed(Box<Expr>, u32, bool),
    /// A constant inside what a value names: `kind::NAME`.
    Inside(Box<Expr>, Arc<str>),
    /// What `self` is in the block of this call.
    Within(Box<Expr>),
    /// The same where a block is only handed on to this call; nothing where the call leaves `self` alone.
    Moved(Box<Expr>),
    /// The block a method is given.
    Block,
    /// A value of a class: `rescue Broken => e`, `case x when Order`.
    Of(Box<Expr>),
    /// What is put into a list or a hash that the place holds.
    Added(Box<Expr>),
    Any(Vec<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Takes {
    One,
    Named,
    Rest,
    /// `**options`
    Options,
    Block,
}

/// A method, or what stands in a class or a file outside of methods.
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct Body {
    /// Its method; none for a class or a file.
    pub def: Option<u32>,
    pub name: Arc<str>,
    /// Position of the class around among those of the file.
    pub class: Option<u32>,
    /// Written under a condition: another of the name may be the one that is there.
    pub maybe: bool,
    /// `self` is the class: of a class method, and of a class body.
    pub on_class: bool,
    /// Name, how it takes a value, its place among the locals.
    pub params: Vec<(Arc<str>, Takes, u32)>,
    /// All that is put into each parameter and local; the parameters go first.
    pub slots: Vec<Vec<Expr>>,
    pub results: Vec<Expr>,
    /// Arguments of `yield` and of calls of the block.
    pub yields: Vec<Vec<Expr>>,
    /// What `self` is in the block: `instance_eval(&block)`.
    pub selves: Vec<Expr>,
    /// Calls whose arguments say something about the parameters of what they reach.
    pub passed: Vec<Passed>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Passed {
    /// The call itself.
    pub call: Expr,
    pub args: Vec<(Option<Arc<str>>, Expr)>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct Class {
    pub def: u32,
    /// As written, after the names of what it stands in.
    pub path: Vec<Arc<str>>,
    /// Classes and modules around, the outermost first, each as written.
    pub around: Vec<Vec<Arc<str>>>,
    pub module: bool,
    pub parent: Option<Expr>,
    pub includes: Vec<Expr>,
    pub prepends: Vec<Expr>,
    /// Modules whose methods the class itself has.
    pub extends: Vec<Expr>,
    /// What a module adds to the class that includes it: `base.extend(ClassMethods)`.
    pub gives: Vec<Expr>,
    /// Positions of its methods among the bodies.
    pub methods: Vec<u32>,
    /// `alias new old`
    pub aliases: Vec<(Arc<str>, Arc<str>, bool)>,
    pub consts: Vec<(Arc<str>, Expr, u32)>,
    /// What is put into instance variables: name, whether of the class itself, the body it happens in.
    pub ivars: Vec<(Arc<str>, bool, Expr, u32)>,
    /// `module_function` and `extend self`.
    pub own: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub(in super::super) struct Decl {
    /// The first stands for the file itself.
    pub(super) classes: Vec<Class>,
    pub(super) bodies: Vec<Body>,
}

/// A place where a method is called.
#[derive(Clone, Debug)]
pub(super) struct Call {
    pub line: u32,
    pub body: u32,
    pub expr: Expr,
    /// A name alone, which may be no call at all.
    pub bare: bool,
    /// Handed over by name: `&:run`, `method(:run)`.
    pub value: bool,
}

pub(super) struct Reader<'a> {
    source: &'a str,
    pub decl: Decl,
    pub infos: Vec<DefInfo>,
    pub spans: Vec<Span>,
    pub calls: Vec<Call>,
    body: usize,
    class: usize,
    /// Names of locals, one map for each scope: a block sees those around it, a method does not.
    names: Vec<HashMap<&'a str, u32>>,
    /// The parameter that a block is called by.
    block: Option<&'a str>,
    /// `def` behind `private_class_method` or in `class << self`.
    singleton: bool,
    /// What `self` is, inside of a block that can change it.
    me: Option<Expr>,
    module_function: bool,
    /// Conditions around.
    maybe: u32,
    depth: u32,
}

/// Values of one written hash that are looked at.
const KEYS: usize = 64;
const LITERAL: Expr = Expr::Core("Symbol");

pub(super) fn any(mut all: Vec<Expr>) -> Expr {
    all.retain(|e| *e != Expr::Unknown);
    all.dedup();
    all.truncate(24);
    match all.len() {
        0 => Expr::Unknown,
        1 => all.swap_remove(0),
        _ => Expr::Any(all),
    }
}

/// A type in a comment: `Order`, `Array<Order>`, `Order, nil`.
fn told(text: &str) -> Expr {
    let one = |part: &str| {
        let part = part.trim();
        let (name, inner) = part.split_once('<').unwrap_or((part, ""));
        let class = |name: &str| {
            let good = name.starts_with(|c: char| c.is_ascii_uppercase())
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == ':');
            match name {
                "String" | "Integer" | "Symbol" | "Float" | "Boolean" | "Proc" | "Object"
                | "Array" | "Hash" => Expr::Unknown,
                _ if good => Expr::Of(Box::new(Expr::Const(
                    name.split("::")
                        .filter(|p| !p.is_empty())
                        .map(arc)
                        .collect(),
                ))),
                _ => Expr::Unknown,
            }
        };
        match name {
            "Array" | "Enumerable" | "Set" => {
                Expr::List(Box::new(class(inner.trim_end_matches('>'))))
            }
            name => class(name),
        }
    };
    any(text.split(',').map(one).collect())
}

impl<'a> Reader<'a> {
    pub fn new(source: &'a str) -> Self {
        let decl = Decl {
            classes: vec![Class::default()],
            bodies: vec![Body::default()],
        };
        Reader {
            source,
            decl,
            infos: Vec::new(),
            spans: Vec::new(),
            calls: Vec::new(),
            body: 0,
            class: 0,
            names: vec![HashMap::new()],
            block: None,
            singleton: false,
            me: None,
            module_function: false,
            maybe: 0,
            depth: 0,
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

    fn here(&mut self) -> &mut Body {
        &mut self.decl.bodies[self.body]
    }

    fn slot(&mut self, name: &'a str) -> u32 {
        if let Some(at) = self.names.iter().rev().find_map(|n| n.get(name)) {
            return *at;
        }
        self.new_slot(name)
    }

    fn new_slot(&mut self, name: &'a str) -> u32 {
        let slots = &mut self.here().slots;
        slots.push(Vec::new());
        let at = slots.len() as u32 - 1;
        if let Some(names) = self.names.last_mut() {
            names.insert(name, at);
        }
        at
    }

    fn put(&mut self, slot: u32, value: Expr) {
        if value != Expr::Unknown && value != Expr::Local(slot) {
            if let Some(all) = self.here().slots.get_mut(slot as usize) {
                if all.len() < 24 && !all.contains(&value) {
                    all.push(value);
                }
            }
        }
    }

    fn put_ivar(&mut self, name: &str, value: Expr) {
        if value != Expr::Unknown {
            let (body, on_class) = (self.body as u32, self.here().on_class);
            self.decl.classes[self.class]
                .ivars
                .push((arc(name), on_class, value, body));
        }
    }

    pub fn file(&mut self, root: Node<'a>) {
        self.block(root);
    }

    /// Statements in a row; the value of the last.
    fn block(&mut self, node: Node<'a>) -> Expr {
        let mut last = Expr::Unknown;
        for part in kids(node) {
            last = self.go(part);
        }
        last
    }

    // ---- classes and methods

    fn name_path(&self, node: Node<'a>) -> Vec<Arc<str>> {
        // `::Order` starts from the top, which the empty name stands for.
        self.text(node).split("::").map(|p| arc(p.trim())).collect()
    }

    fn class_node(&mut self, node: Node<'a>, module: bool) {
        let Some(name) = field(node, "name") else {
            return;
        };
        let path = self.name_path(name);
        let above = field(node, "superclass").and_then(|s| kids(s).into_iter().next());
        let fields = above.filter(|n| self.made(*n) == Some(true));
        let parent = above.map(|n| self.go(n));
        let body = field(node, "body");
        let at = self.within_class(node, path, module, parent, body);
        if let Some(made) = fields {
            self.fields(made, at);
        }
    }

    fn within_class(
        &mut self,
        node: Node<'a>,
        path: Vec<Arc<str>>,
        module: bool,
        parent: Option<Expr>,
        body: Option<Node<'a>>,
    ) -> usize {
        let around = match self.class {
            0 => Vec::new(),
            at => {
                let own = &self.decl.classes[at];
                let mut around = own.around.clone();
                around.push(own.path.clone());
                around
            }
        };
        let owner = around.last().and_then(|p| p.last().cloned());
        let Some(last) = path.last().cloned() else {
            return 0;
        };
        let shown = last.split(':').next().unwrap_or(&last);
        let def = self.define(shown, owner, if module { "module" } else { "class" }, node);
        self.decl.classes.push(Class {
            def,
            path,
            around,
            module,
            parent,
            ..Class::default()
        });
        let at = self.decl.classes.len() - 1;
        let before = (
            std::mem::replace(&mut self.class, at),
            self.enter(Body {
                name: arc(""),
                class: Some(at as u32),
                on_class: true,
                ..Body::default()
            }),
            std::mem::replace(&mut self.names, vec![HashMap::new()]),
            std::mem::take(&mut self.singleton),
            std::mem::take(&mut self.module_function),
            self.me.take(),
        );
        if let Some(body) = body {
            self.block(body);
        }
        (
            self.class,
            self.body,
            self.names,
            self.singleton,
            self.module_function,
            self.me,
        ) = before;
        at
    }

    fn enter(&mut self, body: Body) -> usize {
        self.decl.bodies.push(body);
        std::mem::replace(&mut self.body, self.decl.bodies.len() - 1)
    }

    fn owner(&self) -> Option<Arc<str>> {
        self.decl.classes[self.class].path.last().cloned()
    }

    /// A method that is written nowhere as one: an accessor, a field of a struct.
    fn accessor(&mut self, name: &str, node: Node, on_class: bool, result: Expr) -> usize {
        let owner = self.owner();
        let def = self.define(name, owner, "method", node);
        let at = self.decl.bodies.len();
        self.decl.bodies.push(Body {
            def: Some(def),
            name: arc(name),
            class: Some(self.class as u32),
            on_class,
            results: vec![result],
            ..Body::default()
        });
        self.decl.classes[self.class].methods.push(at as u32);
        at
    }

    fn setter(&mut self, name: &str, node: Node, on_class: bool) {
        let at = self.accessor(&format!("{name}="), node, on_class, Expr::Unknown);
        let body = &mut self.decl.bodies[at];
        body.params.push((arc("value"), Takes::One, 0));
        body.slots.push(Vec::new());
        let value = (
            arc(&format!("@{name}")),
            on_class,
            Expr::Local(0),
            at as u32,
        );
        self.decl.classes[self.class].ivars.push(value);
    }

    fn method(&mut self, node: Node<'a>, on_class: bool) -> Expr {
        let Some(name) = field(node, "name").map(|n| self.text(n)) else {
            return Expr::Unknown;
        };
        let owner = self.owner();
        let kind = if owner.is_some() {
            "method"
        } else {
            "function"
        };
        let def = self.define(name, owner, kind, node);
        let on_class = on_class || self.singleton;
        if self.module_function {
            self.decl.classes[self.class].own = true;
        }
        let at = self.decl.bodies.len() as u32;
        let before = (
            self.enter(Body {
                def: Some(def),
                name: arc(name),
                class: Some(self.class as u32),
                on_class,
                maybe: self.maybe > 0,
                ..Body::default()
            }),
            std::mem::replace(&mut self.names, vec![HashMap::new()]),
            self.block.take(),
            self.me.take(),
            std::mem::take(&mut self.maybe),
        );
        self.decl.classes[self.class].methods.push(at);
        if let Some(list) = field(node, "parameters") {
            self.parameters(list, true);
        }
        self.comment(node);
        let result = match field(node, "body") {
            Some(body) => self.go(body),
            None => Expr::Unknown,
        };
        self.here().results.push(result);
        (self.body, self.names, self.block, self.me, self.maybe) = before;
        LITERAL
    }

    /// `# @param order [Order]`, `# @return [Array<Order>]` above a method.
    fn comment(&mut self, node: Node<'a>) {
        let mut at = node;
        // `private def …`
        while let Some(parent) = at
            .parent()
            .filter(|p| matches!(p.kind(), "argument_list" | "call"))
        {
            at = parent;
        }
        let mut lines = 0;
        while let Some(above) = at
            .prev_sibling()
            .filter(|n| n.kind() == "comment" && lines < 60)
        {
            let words = self.text(above).trim_start_matches('#').trim();
            let of = |words: &str| {
                let (_, rest) = words.split_once('[')?;
                Some(told(rest.split_once(']')?.0))
            };
            if let Some(rest) = words.strip_prefix("@param") {
                let name = rest.split_whitespace().find(|w| !w.starts_with('['));
                let slot = name.and_then(|n| self.names.last()?.get(n).copied());
                if let (Some(slot), Some(ty)) = (slot, of(rest)) {
                    self.put(slot, ty);
                }
            } else if let Some(rest) = words.strip_prefix("@return") {
                if let Some(ty) = of(rest) {
                    self.here().results.push(ty);
                }
            }
            at = above;
            lines += 1;
        }
    }

    fn parameters(&mut self, list: Node<'a>, of_method: bool) {
        for one in kids(list) {
            let (name, takes) = match one.kind() {
                "identifier" => (Some(one), Takes::One),
                "optional_parameter" => (field(one, "name"), Takes::One),
                "keyword_parameter" => (field(one, "name"), Takes::Named),
                "block_parameter" => (field(one, "name"), Takes::Block),
                "splat_parameter" => (field(one, "name"), Takes::Rest),
                "hash_splat_parameter" => (field(one, "name"), Takes::Options),
                "destructured_parameter" => {
                    let slot = self.new_slot("");
                    if of_method {
                        self.here().params.push((arc(""), Takes::One, slot));
                    }
                    for inner in kids(one).into_iter().filter(|n| n.kind() == "identifier") {
                        let name = self.text(inner);
                        self.new_slot(name);
                    }
                    continue;
                }
                _ => continue,
            };
            let name = name.map_or("", |n| self.text(n));
            let slot = self.new_slot(name);
            if of_method {
                self.here().params.push((arc(name), takes, slot));
            }
            match takes {
                Takes::Block if of_method => {
                    self.block = Some(name);
                    self.put(slot, Expr::Block);
                }
                Takes::Rest if one.kind() == "splat_parameter" => {
                    self.put(slot, Expr::List(Box::default()));
                }
                _ => {}
            }
            if let Some(value) = field(one, "value") {
                let value = self.go(value);
                self.put(slot, value);
            }
        }
    }

    // ---- values

    fn go(&mut self, node: Node<'a>) -> Expr {
        self.depth += 1;
        let out = match self.depth < MAX_DEPTH {
            true => self.value(node),
            false => Expr::Unknown,
        };
        self.depth -= 1;
        out
    }

    fn value(&mut self, node: Node<'a>) -> Expr {
        let part = |name: &str| field(node, name);
        match node.kind() {
            "class" | "module" => {
                self.class_node(node, node.kind() == "module");
                Expr::Unknown
            }
            "singleton_class" => {
                let before = std::mem::replace(&mut self.singleton, true);
                if let Some(body) = part("body") {
                    self.block(body);
                }
                self.singleton = before;
                Expr::Unknown
            }
            "method" => self.method(node, false),
            "singleton_method" => {
                let own = part("object").is_some_and(|o| {
                    let name = self.text(o);
                    let class = &self.decl.classes[self.class];
                    name == "self" || class.path.last().is_some_and(|p| &**p == name)
                });
                match own {
                    true => self.method(node, true),
                    // A method of one object.
                    false => {
                        let before = std::mem::replace(&mut self.names, vec![HashMap::new()]);
                        if let Some(body) = part("body") {
                            self.go(body);
                        }
                        self.names = before;
                        LITERAL
                    }
                }
            }
            "alias" => {
                if let (Some(new), Some(old)) = (part("name"), part("alias")) {
                    let plain = |n| arc(self.text(n).trim_start_matches(':'));
                    let pair = (plain(new), plain(old), self.singleton);
                    self.decl.classes[self.class].aliases.push(pair);
                }
                Expr::Unknown
            }
            "identifier" => {
                let name = self.text(node);
                if let Some(slot) = self.names.iter().rev().find_map(|n| n.get(name)) {
                    return Expr::Local(*slot);
                }
                if name == "module_function" {
                    self.module_function = true;
                }
                self.noted(node, Expr::Call(self.own(), arc(name), None), true)
            }
            "self" => self.me.clone().unwrap_or(Expr::This),
            "nil" => Expr::Unknown,
            "true" | "false" => Expr::Core("Boolean"),
            "constant" => Expr::Const(Arc::from([arc(self.text(node))])),
            "scope_resolution" => match part("scope") {
                Some(scope) if !matches!(scope.kind(), "constant" | "scope_resolution") => {
                    let on = self.go(scope);
                    let name = part("name").map_or("", |n| self.text(n));
                    Expr::Inside(Box::new(on), arc(name))
                }
                _ => Expr::Const(self.name_path(node).into()),
            },
            "instance_variable" | "class_variable" | "global_variable" => {
                Expr::Ivar(arc(self.text(node)))
            }
            "integer" => Expr::Core("Integer"),
            "float" => Expr::Core("Float"),
            "simple_symbol" => LITERAL,
            "regex" | "string" | "chained_string" | "heredoc_beginning" | "heredoc_body"
            | "subshell" | "delimited_symbol" => {
                self.parts(node);
                Expr::Core(if node.kind() == "regex" {
                    "Regexp"
                } else {
                    "String"
                })
            }
            "string_array" | "symbol_array" => Expr::List(Box::new(Expr::Core("String"))),
            "array" => {
                let items = kids(node).into_iter().map(|n| self.go(n)).collect();
                Expr::List(Box::new(any(items)))
            }
            "hash" => {
                let mut values = Vec::new();
                for one in kids(node) {
                    match one.kind() {
                        "pair" => values.push(self.pair(one)),
                        // `{ **defaults, name: "x" }`
                        _ => {
                            let whole = self.block(one);
                            values.push((Some(arc("**")), whole));
                        }
                    }
                }
                values.retain(|v| v.1 != Expr::Unknown);
                values.truncate(KEYS);
                Expr::Map(values)
            }
            "assignment" => {
                // `Broken = Class.new(…) do … end` is read as a class below.
                let class = part("left").is_some_and(|l| l.kind() == "constant");
                let class = class && part("right").is_some_and(|n| self.made(n).is_some());
                let value = match part("right") {
                    Some(right) if !class => self.go(right),
                    _ => Expr::Unknown,
                };
                match (part("left"), part("right")) {
                    (Some(left), Some(right)) if left.kind() == "constant" => {
                        self.constant(node, left, right, value.clone());
                    }
                    (Some(left), Some(right)) if left.kind() == "left_assignment_list" => {
                        self.several(left, right, &value);
                    }
                    (Some(left), _) => self.assign(left, value.clone()),
                    _ => {}
                }
                value
            }
            "operator_assignment" => {
                let value = part("right").map_or(Expr::Unknown, |n| self.go(n));
                let word = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                let Some(left) = part("left") else {
                    return value;
                };
                let own = self.go(left);
                if matches!(word, "||=" | "&&=") {
                    self.assign(left, value.clone());
                    return any(vec![own, value]);
                }
                own
            }
            "binary" => {
                let left = part("left").map_or(Expr::Unknown, |n| self.go(n));
                let right = part("right").map_or(Expr::Unknown, |n| self.go(n));
                let word = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                match word {
                    "||" | "or" => any(vec![left, right]),
                    "&&" | "and" => right,
                    "<<" => {
                        if let Some(target) = part("left") {
                            self.added(target, Expr::List(Box::new(right.clone())));
                        }
                        let call = Expr::Call(Some(Box::new(left)), arc(word), None);
                        self.here().passed.push(Passed {
                            call: call.clone(),
                            args: vec![(None, right)],
                        });
                        self.noted(node, call, true)
                    }
                    word => {
                        let call = Expr::Call(Some(Box::new(left)), arc(word), None);
                        if right != Expr::Unknown {
                            let args = vec![(None, right)];
                            self.here().passed.push(Passed {
                                call: call.clone(),
                                args,
                            });
                        }
                        self.noted(node, call, true)
                    }
                }
            }
            "unary" => {
                self.parts(node);
                match self.text(node).starts_with(['!', 'n', 'd']) {
                    true => Expr::Core("Boolean"),
                    false => Expr::Unknown,
                }
            }
            "conditional" | "if" | "unless" => {
                if let Some(condition) = part("condition") {
                    self.go(condition);
                }
                self.maybe += 1;
                let first = part("consequence").map(|n| self.go(n));
                let other = part("alternative").map(|n| self.go(n));
                self.maybe -= 1;
                any([first, other].into_iter().flatten().collect())
            }
            "if_modifier" | "unless_modifier" | "while_modifier" | "until_modifier"
            | "rescue_modifier" => {
                if let Some(condition) = part("condition") {
                    self.go(condition);
                }
                let own = part("body").map_or(Expr::Unknown, |n| self.go(n));
                if let Some(handler) = part("handler") {
                    let other = self.go(handler);
                    return any(vec![own, other]);
                }
                own
            }
            "elsif" => {
                if let Some(condition) = part("condition") {
                    self.go(condition);
                }
                let first = part("consequence").map(|n| self.go(n));
                let other = part("alternative").map(|n| self.go(n));
                any([first, other].into_iter().flatten().collect())
            }
            "case" => {
                let subject = part("value");
                let on = subject.map(|n| self.go(n));
                let mut all = Vec::new();
                for clause in kids(node).into_iter().filter(|n| Some(*n) != subject) {
                    if clause.kind() == "when" {
                        let mut patterns = clause.walk();
                        let patterns: Vec<Node> = clause
                            .children_by_field_name("pattern", &mut patterns)
                            .collect();
                        for pattern in patterns {
                            let of = self.block(pattern);
                            if let (Some(subject), Expr::Const(_)) = (subject, &of) {
                                self.shown(subject, of);
                            }
                        }
                        if let Some(body) = field(clause, "body") {
                            all.push(self.go(body));
                        }
                    } else {
                        all.push(self.go(clause));
                    }
                }
                let _ = on;
                any(all)
            }
            "begin"
            | "body_statement"
            | "block_body"
            | "do"
            | "then"
            | "else"
            | "parenthesized_statements" => {
                let mut last = Expr::Unknown;
                let mut also = Vec::new();
                for one in kids(node) {
                    match one.kind() {
                        "rescue" => also.push(self.rescue(one)),
                        "ensure" => _ = self.block(one),
                        "else" => last = self.go(one),
                        _ => last = self.go(one),
                    }
                }
                also.insert(0, last);
                any(also)
            }
            "return" | "break" | "next" => {
                let values: Vec<Expr> = kids(node)
                    .into_iter()
                    .flat_map(kids)
                    .map(|n| self.go(n))
                    .collect();
                let value = match values.len() {
                    0 | 1 => any(values),
                    _ => Expr::List(Box::new(any(values))),
                };
                if node.kind() == "return" {
                    self.here().results.push(value);
                }
                Expr::Unknown
            }
            "yield" => {
                let args = kids(node)
                    .into_iter()
                    .flat_map(kids)
                    .map(|n| self.go(n))
                    .collect();
                self.here().yields.push(args);
                Expr::Unknown
            }
            "super" => {
                let params = self.here().params.iter();
                let args = params.filter(|p| matches!(p.1, Takes::One | Takes::Named));
                let args =
                    args.map(|p| ((p.1 == Takes::Named).then(|| p.0.clone()), Expr::Local(p.2)));
                let args = args.collect();
                self.here().passed.push(Passed {
                    call: Expr::Super,
                    args,
                });
                self.noted(node, Expr::Super, false)
            }
            "call" => self.call(node),
            "element_reference" => {
                let on = part("object").map_or(Expr::Unknown, |n| self.go(n));
                let word = kids(node).get(1).and_then(|k| self.key(*k));
                let keys = kids(node)
                    .into_iter()
                    .skip(1)
                    .map(|n| (None, self.go(n)))
                    .collect();
                let call = Expr::Call(Some(Box::new(on.clone())), arc("[]"), None);
                self.here().passed.push(Passed {
                    call: call.clone(),
                    args: keys,
                });
                let whole = self.noted(node, call, true);
                match word {
                    Some(word) => Expr::Key(Box::new(on), word),
                    None => whole,
                }
            }
            "lambda" => {
                self.names.push(HashMap::new());
                if let Some(list) = part("parameters") {
                    self.parameters(list, false);
                }
                if let Some(body) = part("body") {
                    let body = field(body, "body").unwrap_or(body);
                    self.go(body);
                }
                self.names.pop();
                Expr::Core("Proc")
            }
            "while" | "until" | "for" => {
                if node.kind() == "for" {
                    let list = part("value").map_or(Expr::Unknown, |n| self.block(n));
                    if let Some(name) = part("pattern") {
                        let each = Expr::Call(Some(Box::new(list)), arc("each"), None);
                        self.assign(name, Expr::Handed(Box::new(each), 0, false));
                    }
                } else if let Some(condition) = part("condition") {
                    self.go(condition);
                }
                if let Some(body) = part("body") {
                    self.go(body);
                }
                Expr::Unknown
            }
            "comment" | "undef" | "hash_key_symbol" => Expr::Unknown,
            _ => {
                self.parts(node);
                Expr::Unknown
            }
        }
    }

    fn parts(&mut self, node: Node<'a>) {
        for part in kids(node) {
            self.go(part);
        }
    }

    fn rescue(&mut self, node: Node<'a>) -> Expr {
        let caught = field(node, "exceptions").map(kids).unwrap_or_default();
        let caught: Vec<Expr> = caught
            .into_iter()
            .map(|n| Expr::Of(Box::new(self.go(n))))
            .collect();
        if let Some(name) = field(node, "variable").and_then(|v| kids(v).into_iter().next()) {
            self.assign(name, any(caught));
        }
        field(node, "body").map_or(Expr::Unknown, |n| self.go(n))
    }

    fn assign(&mut self, left: Node<'a>, value: Expr) {
        match left.kind() {
            "identifier" => {
                let name = self.text(left);
                let slot = self.slot(name);
                self.put(slot, value);
            }
            "instance_variable" | "class_variable" | "global_variable" => {
                let name = self.text(left);
                self.put_ivar(name, value);
            }
            "element_reference" => {
                if let Some(target) = field(left, "object") {
                    let on = self.go(target);
                    let keys = kids(left).into_iter().skip(1).map(|n| (None, self.go(n)));
                    let args = keys
                        .collect::<Vec<_>>()
                        .into_iter()
                        .chain([(None, value.clone())])
                        .collect();
                    let call = Expr::Call(Some(Box::new(on)), arc("[]="), None);
                    let call = self.noted(left, call, true);
                    self.here().passed.push(Passed { call, args });
                    let key = kids(left).get(1).and_then(|k| self.key(*k));
                    self.added(target, Expr::Map(vec![(key, value)]));
                }
            }
            // `order.owner = owner` calls `owner=`.
            "call" => {
                let on = field(left, "receiver").map(|n| self.go(n));
                if let Some(name) = field(left, "method") {
                    let word = format!("{}=", self.text(name));
                    let call = Expr::Call(on.map(Box::new), arc(&word), None);
                    let call = self.noted(name, call, false);
                    self.here().passed.push(Passed {
                        call,
                        args: vec![(None, value)],
                    });
                }
            }
            _ => _ = self.go(left),
        }
    }

    /// `all << order`, `all[key] = order`: what a variable holds holds this.
    fn added(&mut self, target: Node<'a>, value: Expr) {
        let value = Expr::Added(Box::new(value));
        match target.kind() {
            "identifier" => {
                let name = self.text(target);
                if let Some(slot) = self.names.iter().rev().find_map(|n| n.get(name)).copied() {
                    self.put(slot, value);
                }
            }
            "instance_variable" | "class_variable" => {
                let name = self.text(target);
                self.put_ivar(name, value);
            }
            _ => {}
        }
    }

    fn several(&mut self, left: Node<'a>, right: Node<'a>, whole: &Expr) {
        let targets = kids(left);
        let values: Vec<Expr> = match right.kind() {
            "right_assignment_list" | "array" => {
                // Read already as a whole: only the values are wanted here.
                let count = self.calls.len();
                let values = kids(right).into_iter().map(|n| self.go(n)).collect();
                self.calls.truncate(count);
                values
            }
            _ => Vec::new(),
        };
        for (at, target) in targets.into_iter().enumerate() {
            let value = match values.get(at) {
                Some(value) => value.clone(),
                None => Expr::Call(Some(Box::new(whole.clone())), arc("first"), None),
            };
            self.assign(target, value);
        }
    }

    /// What a check says about a local: `x.is_a?(Order)`.
    fn shown(&mut self, subject: Node<'a>, class: Expr) {
        if subject.kind() == "identifier" {
            let name = self.text(subject);
            if let Some(slot) = self.names.iter().rev().find_map(|n| n.get(name)).copied() {
                self.put(slot, Expr::Of(Box::new(class)));
            }
        }
    }

    /// `Struct.new(…)`, which has fields, or `Class.new(…)`.
    fn made(&self, node: Node<'a>) -> Option<bool> {
        let on = field(node, "receiver").map(|n| self.text(n))?;
        let word = field(node, "method").map(|n| self.text(n))?;
        match (on, word) {
            ("Struct", "new") | ("Data", "define") => Some(true),
            ("Class" | "Module", "new") => Some(false),
            _ => None,
        }
    }

    /// `Point = Struct.new(:x, :y) do … end`, `Broken = Class.new(StandardError)`, `Shop = Store`.
    fn constant(&mut self, node: Node<'a>, left: Node<'a>, right: Node<'a>, value: Expr) {
        let name = arc(self.text(left));
        let Some(fields) = self.made(right) else {
            let body = self.body as u32;
            self.decl.classes[self.class]
                .consts
                .push((name, value, body));
            return;
        };
        self.new_class(node, right, name, fields);
    }

    /// `Class.new(Parent) do … end` that is put anywhere but into a constant.
    fn unnamed(&mut self, node: Node<'a>) -> Expr {
        let fields = self.made(node) == Some(true);
        let name = arc(&format!(
            "Class.new:{}:{}",
            line(node),
            node.start_position().column
        ));
        self.new_class(node, node, name.clone(), fields);
        Expr::Const(Arc::from([name]))
    }

    fn new_class(&mut self, node: Node<'a>, right: Node<'a>, name: Arc<str>, fields: bool) {
        let first = field(right, "arguments").and_then(|a| kids(a).into_iter().next());
        let parent = match fields {
            true => Some(Expr::Unknown),
            false => first.map(|n| self.go(n)),
        };
        let body = field(right, "block").and_then(|b| field(b, "body"));
        let at = self.within_class(node, vec![name], false, parent, body);
        if fields {
            self.fields(right, at);
        }
    }

    /// The accessors that `Struct.new(:x, :y)` makes.
    fn fields(&mut self, node: Node<'a>, class: usize) {
        let args = field(node, "arguments").map(kids).unwrap_or_default();
        let names = args.iter().filter(|n| n.kind() == "simple_symbol");
        let names: Vec<&str> = names
            .map(|n| self.text(*n).trim_start_matches(':'))
            .collect();
        let before = std::mem::replace(&mut self.class, class);
        for name in &names {
            self.accessor(name, node, false, Expr::Ivar(arc(&format!("@{name}"))));
            self.setter(name, node, false);
        }
        self.class = before;
        // How it is made is written nowhere; the values are followed all the same.
        let made = self.decl.bodies.len();
        self.decl.bodies.push(Body {
            name: arc("initialize"),
            class: Some(class as u32),
            params: (0..)
                .zip(&names)
                .map(|(at, n)| (arc(n), Takes::One, at))
                .collect(),
            slots: vec![Vec::new(); names.len()],
            ..Body::default()
        });
        self.decl.classes[class].methods.insert(0, made as u32);
        for (nth, name) in names.iter().enumerate() {
            let value = (
                arc(&format!("@{name}")),
                false,
                Expr::Local(nth as u32),
                made as u32,
            );
            self.decl.classes[class].ivars.push(value);
        }
    }

    fn noted(&mut self, node: Node<'a>, expr: Expr, bare: bool) -> Expr {
        let body = self.body as u32;
        self.calls.push(Call {
            line: line(node),
            body,
            expr: expr.clone(),
            bare,
            value: false,
        });
        expr
    }

    /// Names given as symbols: `attr_reader :name, "size"`.
    fn symbols(&self, args: &[Node<'a>]) -> Vec<&'a str> {
        let named = args
            .iter()
            .filter(|n| matches!(n.kind(), "simple_symbol" | "string"));
        named
            .map(|n| self.text(*n).trim_matches([':', '"', '\'']))
            .collect()
    }

    /// What a call without a receiver is called on.
    fn own(&self) -> Option<Box<Expr>> {
        self.me.clone().map(Box::new)
    }

    /// A key as it is written: `:owner`, `owner:`, `"owner"`.
    fn key(&self, node: Node<'a>) -> Option<Arc<str>> {
        let word = matches!(node.kind(), "hash_key_symbol" | "simple_symbol") || {
            let inner = kids(node);
            node.kind() == "string" && inner.len() == 1 && inner[0].kind() == "string_content"
        };
        word.then(|| arc(self.text(node).trim_matches([':', '"', '\''])))
    }

    fn pair(&mut self, node: Node<'a>) -> (Option<Arc<str>>, Expr) {
        let key = field(node, "key");
        let name = key.and_then(|k| self.key(k));
        if let Some(key) = key.filter(|_| name.is_none()) {
            self.go(key);
        }
        let value = match (field(node, "value"), &name) {
            (Some(value), _) => self.go(value),
            // `open(path:)`
            (None, Some(name)) => {
                let found = self.names.iter().rev().find_map(|n| n.get(&**name));
                found.map_or(Expr::Call(self.own(), name.clone(), None), |s| {
                    Expr::Local(*s)
                })
            }
            _ => Expr::Unknown,
        };
        (name, value)
    }

    fn call(&mut self, node: Node<'a>) -> Expr {
        let on = field(node, "receiver").map(|n| self.go(n));
        let place = field(node, "method");
        let word = place.map_or("call", |n| self.text(n));
        let args = field(node, "arguments").map(kids).unwrap_or_default();
        if self.made(node).is_some() && field(node, "block").is_some() {
            return self.unnamed(node);
        }
        let on_self = field(node, "receiver").is_some_and(|n| n.kind() == "self");
        let mixes = on_self && matches!(word, "extend" | "include");
        if (on.is_none() || mixes) && self.declares(node, word, &args) {
            return Expr::Unknown;
        }
        let written = on.is_some();
        let on = on.or_else(|| self.me.clone());
        let mut given = Vec::new();
        for one in &args {
            match one.kind() {
                "pair" => {
                    let (name, value) = self.pair(*one);
                    given.push((name.or(Some(arc(""))), value));
                }
                "block_argument" => {
                    let inner = kids(*one).into_iter().next();
                    match inner.filter(|n| n.kind() == "simple_symbol") {
                        // `all.each(&:save)` calls `save` on every item.
                        Some(symbol) => {
                            let name = self.text(symbol).trim_start_matches(':');
                            let call = Expr::Call(on.clone().map(Box::new), arc(word), None);
                            let item = Expr::Handed(Box::new(call), 0, false);
                            let body = self.body as u32;
                            self.calls.push(Call {
                                line: line(symbol),
                                body,
                                expr: Expr::Call(Some(Box::new(item)), arc(name), None),
                                bare: true,
                                value: true,
                            });
                        }
                        None => {
                            // `def each(&block) = @all.each(&block)` hands on what that call hands over.
                            let own = inner.is_some_and(|n| Some(self.text(n)) == self.block);
                            if let Some(value) = inner.map(|n| self.go(n)) {
                                given.push((Some(arc("&")), value));
                            }
                            if own || inner.is_none() {
                                let call = match word {
                                    "super" => Expr::Super,
                                    _ => Expr::Call(on.clone().map(Box::new), arc(word), None),
                                };
                                let given = (0..2)
                                    .map(|at| Expr::Handed(Box::new(call.clone()), at, false));
                                let given = given.collect();
                                self.here().yields.push(given);
                                self.here().selves.push(Expr::Moved(Box::new(call)));
                            }
                        }
                    }
                }
                "splat_argument" => {
                    let whole = self.block(*one);
                    given.push((Some(arc("*")), whole));
                }
                "hash_splat_argument" => {
                    let whole = self.block(*one);
                    given.push((Some(arc("**")), whole));
                }
                _ => {
                    let value = self.go(*one);
                    given.push((None, value));
                }
            }
        }
        let name = arc(word);
        let mut call = match word {
            "super" => Expr::Super,
            _ => Expr::Call(on.clone().map(Box::new), name.clone(), None),
        };
        if let Some(block) = field(node, "block") {
            self.names.push(HashMap::new());
            if let Some(list) = field(block, "parameters") {
                let from = self.here().slots.len() as u32;
                self.parameters(list, false);
                // Each parameter is what the method hands over at its place.
                let several = kids(list).len() > 1;
                for (at, one) in kids(list).into_iter().enumerate() {
                    if one.kind() == "identifier" {
                        let name = self.text(one);
                        let slot = self.names.last().and_then(|n| n.get(name)).copied();
                        if let Some(slot) = slot.filter(|s| *s >= from) {
                            self.put(
                                slot,
                                Expr::Handed(Box::new(call.clone()), at as u32, several),
                            );
                        }
                    }
                }
            }
            let inner = match (word, &on) {
                (
                    "instance_eval" | "instance_exec" | "class_eval" | "module_eval" | "class_exec",
                    Some(on),
                ) => on.clone(),
                _ => Expr::Within(Box::new(call.clone())),
            };
            let before = self.me.replace(inner);
            let made = field(block, "body").map_or(Expr::Unknown, |b| self.go(b));
            self.me = before;
            self.names.pop();
            if let Expr::Call(_, _, back) = &mut call {
                *back = Some(Box::new(made)).filter(|m| **m != Expr::Unknown);
            }
        }
        match (word, &on, &args[..]) {
            // What is called is a value that holds a function; the block of the method itself among them.
            ("call", Some(_), _) => {
                let on = field(node, "receiver").map(|n| self.text(n));
                if on.is_some() && on == self.block {
                    self.here()
                        .yields
                        .push(given.into_iter().map(|g| g.1).collect());
                    return Expr::Unknown;
                }
            }
            (
                "instance_eval" | "instance_exec" | "class_eval" | "module_eval" | "class_exec",
                Some(on),
                _,
            ) => {
                let blocks = args.iter().filter(|n| n.kind() == "block_argument");
                if blocks
                    .clone()
                    .any(|n| kids(*n).first().map(|n| self.text(*n)) == self.block)
                {
                    let on = on.clone();
                    self.here().selves.push(on);
                    let handed = given.iter().filter(|g| g.0.as_deref() != Some("&"));
                    let handed = handed.map(|g| g.1.clone()).collect();
                    self.here().yields.push(handed);
                }
            }
            ("is_a?" | "kind_of?" | "instance_of?", Some(_), [class]) => {
                let of = Expr::Const(self.name_path(*class).into());
                if let (Some(subject), "constant" | "scope_resolution") =
                    (field(node, "receiver"), class.kind())
                {
                    self.shown(subject, of);
                }
            }
            ("extend" | "include" | "send" | "prepend", Some(Expr::Local(0)), _)
                if self.here().on_class
                    && matches!(&*self.here().name, "included" | "extended" | "inherited") =>
            {
                let named = given.iter().filter(|g| matches!(g.1, Expr::Const(_)));
                let named: Vec<Expr> = named.map(|g| g.1.clone()).collect();
                self.decl.classes[self.class].gives.extend(named);
            }
            ("push" | "add" | "append" | "unshift" | "prepend", Some(_), _) => {
                if let (Some(target), Some((None, value))) =
                    (field(node, "receiver"), given.first())
                {
                    let value = value.clone();
                    self.added(target, Expr::List(Box::new(value)));
                }
            }
            ("assert_raise" | "assert_raises" | "assert_raise_with_message", _, _)
                if matches!(given.first(), Some((None, Expr::Const(_)))) =>
            {
                // Test libraries hand back what was raised.
                let raised = given.swap_remove(0).1;
                self.noted(place.unwrap_or(node), call, false);
                return Expr::Of(Box::new(raised));
            }
            ("define_method" | "define_singleton_method", _, _) => {
                let blocks = args.iter().filter(|n| n.kind() == "block_argument");
                if blocks
                    .clone()
                    .any(|n| kids(*n).first().map(|n| self.text(*n)) == self.block)
                {
                    let me = on.clone().unwrap_or(Expr::This);
                    self.here().selves.push(match word {
                        "define_method" => Expr::Of(Box::new(me)),
                        _ => me,
                    });
                }
            }
            ("send" | "public_send" | "__send__" | "method" | "respond_to?", _, [first, ..])
                if first.kind() == "simple_symbol" && word != "respond_to?" =>
            {
                let name = self.text(*first).trim_start_matches(':');
                let expr = Expr::Call(on.clone().map(Box::new), arc(name), None);
                let body = self.body as u32;
                self.calls.push(Call {
                    line: line(*first),
                    body,
                    expr: expr.clone(),
                    bare: false,
                    value: word == "method",
                });
                if word != "method" {
                    return expr;
                }
            }
            _ => {}
        }
        // `before_action :load` in a class body names a method of the class.
        if !written && self.here().def.is_none() {
            for one in args.iter().filter(|n| n.kind() == "simple_symbol") {
                let name = arc(self.text(*one).trim_start_matches(':'));
                let body = self.body as u32;
                let item = Expr::Of(Box::new(Expr::This));
                self.calls.push(Call {
                    line: line(*one),
                    body,
                    expr: Expr::Call(Some(Box::new(item)), name, None),
                    bare: true,
                    value: true,
                });
            }
        }
        if given.iter().any(|g| g.1 != Expr::Unknown) {
            let call = call.clone();
            self.here().passed.push(Passed {
                call,
                args: given.clone(),
            });
        }
        // `Hash.new { [] }`, `Set.new(orders)`
        if let ("new", Some(Expr::Const(path))) = (word, &on) {
            let made = match path.last().map_or("", |n| &**n) {
                "Hash" => {
                    let back = match &call {
                        Expr::Call(_, _, back) => back.clone(),
                        _ => None,
                    };
                    let first = given.iter().find(|g| g.0.is_none()).map(|g| g.1.clone());
                    Some(Expr::Map(vec![(
                        None,
                        any(back.map(|b| *b).into_iter().chain(first).collect()),
                    )]))
                }
                "Array" | "Set" => {
                    let first = given.first().map(|g| g.1.clone()).unwrap_or_default();
                    let each = Expr::Call(Some(Box::new(first)), arc("each"), None);
                    Some(Expr::List(Box::new(Expr::Handed(Box::new(each), 0, false))))
                }
                _ => None,
            };
            if let Some(made) = made {
                return made;
            }
        }
        let key = args.first().and_then(|k| self.key(*k));
        let whole = self.noted(place.unwrap_or(node), call, false);
        match (word, on, key) {
            ("fetch" | "delete" | "dig", Some(on), Some(key)) if written => {
                let found = Expr::Key(Box::new(on), key);
                // `fetch(:owner) { Owner.new }`
                match whole {
                    Expr::Call(_, _, Some(back)) => any(vec![found, *back]),
                    _ => found,
                }
            }
            _ => whole,
        }
    }

    /// Calls that define something. Says whether there is nothing more to read.
    fn declares(&mut self, node: Node<'a>, word: &str, args: &[Node<'a>]) -> bool {
        let on_class = self.singleton;
        match word {
            "attr_reader" | "attr_writer" | "attr_accessor" | "attr" | "mattr_accessor"
            | "cattr_accessor" | "class_attribute" => {
                let on_class = on_class || word.starts_with(['m', 'c']);
                if !word.starts_with("attr") {
                    // Unlike the others these are written by someone.
                    self.noted(node, Expr::Call(None, arc(word), None), true);
                }
                for name in self.symbols(args) {
                    if word != "attr_writer" {
                        self.accessor(name, node, on_class, Expr::Ivar(arc(&format!("@{name}"))));
                    }
                    if !matches!(word, "attr_reader" | "attr") {
                        self.setter(name, node, on_class);
                    }
                }
                true
            }
            "include" | "prepend" | "extend" => {
                let mut found = Vec::new();
                for one in args {
                    found.push(self.go(*one));
                }
                // Inside of a method `extend` adds to one value: near enough to all of its class.
                let of_value = self.here().def.is_some() && !self.here().on_class;
                let on_class = on_class || word == "extend" && !of_value;
                let class = &mut self.decl.classes[self.class];
                for one in found {
                    match (one, word) {
                        (Expr::This, "extend") => class.own = true,
                        (one, _) if on_class => class.extends.push(one),
                        (one, "prepend") => class.prepends.push(one),
                        (one, _) => class.includes.push(one),
                    }
                }
                true
            }
            "alias_method" => {
                if let [new, old] = self.symbols(args)[..] {
                    let pair = (arc(new), arc(old), on_class);
                    self.decl.classes[self.class].aliases.push(pair);
                }
                true
            }
            "module_function" => {
                match args.is_empty() {
                    true => self.module_function = true,
                    false => self.decl.classes[self.class].own = true,
                }
                false
            }
            "define_method" | "define_singleton_method" => {
                let Some(name) = self.symbols(args).first().copied() else {
                    return false;
                };
                let owner = self.owner();
                let def = self.define(name, owner, "method", node);
                let at = self.decl.bodies.len() as u32;
                let before = self.enter(Body {
                    def: Some(def),
                    name: arc(name),
                    class: Some(self.class as u32),
                    on_class: on_class || word != "define_method",
                    ..Body::default()
                });
                let names = std::mem::replace(&mut self.names, vec![HashMap::new()]);
                self.decl.classes[self.class].methods.push(at);
                if let Some(block) = field(node, "block") {
                    if let Some(list) = field(block, "parameters") {
                        self.parameters(list, true);
                    }
                    let result = field(block, "body").map_or(Expr::Unknown, |b| self.go(b));
                    self.here().results.push(result);
                }
                (self.body, self.names) = (before, names);
                true
            }
            "def_delegators"
            | "def_delegator"
            | "delegate"
            | "def_instance_delegators"
            | "def_instance_delegator" => {
                self.delegates(node, word, args);
                true
            }
            // `let(:order) { … }` of a specification.
            "let" | "let!" | "subject" if field(node, "block").is_some() && !args.is_empty() => {
                self.declares(node, "define_method", args)
            }
            // ActiveSupport: methods for the class that includes this.
            "class_methods" => {
                if let Some(body) = field(node, "block").and_then(|b| field(b, "body")) {
                    let at =
                        self.within_class(node, vec![arc("ClassMethods")], true, None, Some(body));
                    let _ = at;
                    let path = Expr::Const(Arc::from([arc("ClassMethods")]));
                    self.decl.classes[self.class].gives.push(path);
                }
                true
            }
            _ => false,
        }
    }

    /// `def_delegators :@items, :size, :each`, `delegate :name, to: :owner`.
    fn delegates(&mut self, node: Node<'a>, word: &str, args: &[Node<'a>]) {
        let mut names = self.symbols(args);
        let mut target = None;
        if word == "delegate" {
            for pair in args.iter().filter(|n| n.kind() == "pair") {
                if field(*pair, "key").is_some_and(|k| self.text(k) == "to") {
                    target =
                        field(*pair, "value").map(|v| self.text(v).trim_matches([':', '"', '\'']));
                }
            }
        } else if !names.is_empty() {
            target = Some(names.remove(0));
        }
        let Some(target) = target else { return };
        let on = match target.starts_with('@') {
            true => Expr::Ivar(arc(target)),
            false => Expr::Call(None, arc(target), None),
        };
        let pairs: Vec<(&str, &str)> = match word {
            "def_delegator" | "def_instance_delegator" => {
                let (Some(old), new) = (names.first(), names.get(1)) else {
                    return;
                };
                vec![(new.unwrap_or(old), old)]
            }
            _ => names.iter().map(|n| (*n, *n)).collect(),
        };
        for (new, old) in pairs {
            let result = Expr::Call(Some(Box::new(on.clone())), arc(old), None);
            self.accessor(new, node, self.singleton, result);
        }
    }
}
