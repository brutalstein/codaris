//! Binds the calls inside a PHP file: what every variable holds, one statement after another.

use super::super::{arc, field, kids, line, text, Bound, Id, Site, Use, MAX_DEPTH};
use super::doc::{self, Said};
use super::read::{comment, declared, low, variable, Reader};
use super::{join, Names, Php, Place, Ty};
use std::collections::HashMap;
use tree_sitter::Node;

/// What is known about variables, and about properties by how they are written: `$this->store`.
type Held<'a> = HashMap<&'a str, Ty>;

pub(super) struct Walk<'a> {
    all: &'a Php,
    file: u32,
    source: &'a str,
    reader: &'a Reader<'a>,
    pub sites: Vec<Site>,
    from: Option<u32>,
    held: Held<'a>,
    /// The type around, and what `$this` and `static` are.
    own: Option<Id>,
    this: Ty,
    names: Names,
    /// What the function around has handed back so far.
    given: Vec<Ty>,
    depth: u32,
}

/// An argument: its place in the source and its type. Functions written in place wait for what they receive.
struct Arg<'t> {
    node: Node<'t>,
    ty: Ty,
}

const CLOSURES: &[&str] = &["anonymous_function", "arrow_function"];

/// Functions of PHP that hand back the list they are given, and those that hand back one of its items.
fn same_list(name: &str) -> bool {
    matches!(
        name,
        "array_filter"
            | "array_values"
            | "array_reverse"
            | "array_merge"
            | "array_slice"
            | "array_unique"
            | "array_splice"
            | "iterator_to_array"
            | "array_replace"
            | "array_diff"
            | "array_diff_key"
            | "array_intersect_key"
            | "array_pad"
    )
}

fn one_item(name: &str) -> bool {
    matches!(
        name,
        "array_pop" | "array_shift" | "reset" | "current" | "end" | "next" | "prev" | "array_find"
    )
}

impl<'a> Walk<'a> {
    pub fn new(all: &'a Php, file: u32, source: &'a str, reader: &'a Reader<'a>) -> Self {
        Walk {
            all,
            file,
            source,
            reader,
            sites: Vec::new(),
            from: None,
            held: HashMap::new(),
            own: None,
            this: Ty::Unknown,
            names: Names::new(),
            given: Vec::new(),
            depth: 0,
        }
    }

    fn text(&self, node: Node) -> &'a str {
        text(node, self.source)
    }

    fn scope(&self, node: Node) -> u32 {
        let at = self
            .reader
            .scopes
            .partition_point(|(from, _)| *from <= node.start_byte());
        self.reader
            .scopes
            .get(at.saturating_sub(1))
            .map_or(0, |s| s.1)
    }

    fn mean(&self, said: &Said, node: Node) -> Ty {
        let place = Place {
            file: self.file,
            scope: self.scope(node),
            own: self.own,
            late: &self.this,
            names: &self.names,
        };
        self.all.mean(said, place, 0)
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

    /// Statements in a row. Says whether what follows them is never reached.
    pub fn block(&mut self, nodes: Vec<Node<'a>>) -> bool {
        let mut ends = false;
        for node in nodes {
            ends |= self.statement(node);
        }
        ends
    }

    /// Runs one branch and hands back what it knows at its end; nothing where it leaves.
    fn branch(
        &mut self,
        before: &Held<'a>,
        run: impl FnOnce(&mut Self) -> bool,
    ) -> Option<Held<'a>> {
        self.held = before.clone();
        let ends = run(self);
        let after = std::mem::take(&mut self.held);
        (!ends).then_some(after)
    }

    /// What holds after branches come together. Says whether none of them does.
    fn meet(&mut self, branches: Vec<Option<Held<'a>>>) -> bool {
        let mut open: Vec<Held<'a>> = branches.into_iter().flatten().collect();
        let Some(mut first) = open.pop() else {
            return true;
        };
        for other in open {
            for (name, ty) in other {
                let ty = match first.remove(name) {
                    Some(own) if own == ty => own,
                    Some(own) => join([ty, own]),
                    // Only put in one branch: that is what a later use means.
                    None => ty,
                };
                first.insert(name, ty);
            }
        }
        self.held = first;
        false
    }

    /// `/** @var Order $order */` above a statement.
    fn told(&mut self, node: Node<'a>) {
        let above = comment(node, self.source);
        if !above.contains("@var") {
            return;
        }
        let named = doc::named(above, &["var"]);
        for (name, said) in &named {
            let ty = self.mean(said, node);
            // The name as it stands in the source, to outlive the comment's copy.
            if let Some(at) = above.find(&format!("${name}")) {
                self.held.insert(&above[at + 1..at + 1 + name.len()], ty);
            }
        }
        if named.is_empty() {
            let assigned = kids(node)
                .into_iter()
                .next()
                .filter(|n| n.kind() == "assignment_expression");
            let left = assigned.and_then(|a| field(a, "left"));
            if let (Some(left), Some(said)) = (left, doc::tag(above, "var")) {
                let ty = self.mean(&said, node);
                self.put(left, ty);
            }
        }
    }

    fn statement(&mut self, node: Node<'a>) -> bool {
        self.depth += 1;
        let ends = self.depth < MAX_DEPTH && self.one(node);
        self.depth -= 1;
        ends
    }

    fn one(&mut self, node: Node<'a>) -> bool {
        match node.kind() {
            "compound_statement" | "colon_block" => return self.block(kids(node)),
            "expression_statement" => {
                self.told(node);
                let mut ends = false;
                for part in kids(node) {
                    self.expr(part);
                    ends |= matches!(part.kind(), "throw_expression" | "exit_statement");
                }
                self.told(node);
                return ends;
            }
            "return_statement" => {
                let ty = kids(node)
                    .into_iter()
                    .next()
                    .map_or(Ty::Plain, |v| self.expr(v));
                self.given.push(ty);
                return true;
            }
            "break_statement" | "continue_statement" | "exit_statement" | "goto_statement" => {
                return true
            }
            "if_statement" => return self.if_statement(node),
            "while_statement" | "do_statement" => {
                let before = self.held.clone();
                let condition = field(node, "condition");
                if let Some(condition) = condition {
                    self.expr(condition);
                    self.assume(condition, true);
                }
                let start = std::mem::take(&mut self.held);
                let body = field(node, "body");
                let after = self.branch(&start, |walk| {
                    if let Some(body) = body {
                        walk.statement(body);
                    }
                    false
                });
                self.meet(vec![Some(before), after]);
                if let Some(condition) = condition {
                    self.assume(condition, false);
                }
            }
            "for_statement" => {
                let body = field(node, "body");
                for part in kids(node).into_iter().filter(|n| Some(*n) != body) {
                    self.expr(part);
                }
                if let Some(body) = body {
                    self.statement(body);
                }
            }
            "foreach_statement" => {
                self.told(node);
                let body = field(node, "body");
                let mut parts = kids(node).into_iter().filter(|n| Some(*n) != body);
                let list = parts.next().map_or(Ty::Unknown, |n| self.expr(n));
                let item = self.all.item(&list);
                if let Some(into) = parts.next() {
                    let value = match into.kind() {
                        "pair" => kids(into).into_iter().last(),
                        _ => Some(into),
                    };
                    if let Some(value) = value {
                        self.put(value, item);
                    }
                }
                self.told(node);
                let before = self.held.clone();
                let after = self.branch(&before, |walk| {
                    if let Some(body) = body {
                        walk.statement(body);
                    }
                    false
                });
                self.meet(vec![Some(before), after]);
            }
            "switch_statement" => {
                if let Some(condition) = field(node, "condition") {
                    self.expr(condition);
                }
                let before = self.held.clone();
                let mut all = vec![Some(before.clone())];
                for case in field(node, "body").map(kids).unwrap_or_default() {
                    let mut parts = kids(case);
                    if let Some(value) = field(case, "value") {
                        self.expr(value);
                        parts.retain(|n| *n != value);
                    }
                    // `break` leaves the switch, not what follows it.
                    let leaves = parts.iter().any(|n| matches!(n.kind(), "return_statement"));
                    all.push(self.branch(&before, |walk| walk.block(parts) && leaves));
                }
                self.meet(all);
            }
            "try_statement" => {
                let before = self.held.clone();
                let mut all = Vec::new();
                let body = field(node, "body");
                all.push(self.branch(&before, |walk| body.is_some_and(|b| walk.statement(b))));
                let mut last = None;
                for clause in kids(node) {
                    let body = field(clause, "body").or_else(|| kids(clause).into_iter().last());
                    match clause.kind() {
                        "catch_clause" => {
                            let said = field(clause, "type").map(|t| declared(t, self.source));
                            let ty = said.map_or(Ty::Unknown, |s| self.mean(&s, clause));
                            all.push(self.branch(&before, |walk| {
                                if let Some(name) = field(clause, "name") {
                                    walk.put(name, ty);
                                }
                                body.is_some_and(|b| walk.statement(b))
                            }));
                        }
                        "finally_clause" => last = body,
                        _ => {}
                    }
                }
                let ends = self.meet(all);
                if ends {
                    self.held = before;
                }
                return last.is_some_and(|b| self.statement(b)) || ends;
            }
            "function_definition" => self.function(node),
            "class_declaration"
            | "interface_declaration"
            | "trait_declaration"
            | "enum_declaration" => {
                self.class(node);
            }
            "namespace_definition" => {
                if let Some(body) = field(node, "body") {
                    self.block(kids(body));
                }
            }
            "namespace_use_declaration" => {}
            "global_declaration" | "function_static_declaration" => {
                self.told(node);
                for one in kids(node) {
                    let value = field(one, "value").map(|v| self.expr(v));
                    if let (Some(name), Some(ty)) = (field(one, "name"), value) {
                        self.put(name, ty);
                    }
                }
            }
            "echo_statement" | "unset_statement" | "const_declaration" | "declare_statement" => {
                for part in kids(node) {
                    self.statement(part);
                }
            }
            _ => {
                self.expr(node);
            }
        }
        false
    }

    fn if_statement(&mut self, node: Node<'a>) -> bool {
        let mut all = Vec::new();
        let mut parts = vec![(field(node, "condition"), field(node, "body"))];
        let mut last = None;
        for clause in kids(node) {
            match clause.kind() {
                "else_if_clause" => parts.push((field(clause, "condition"), field(clause, "body"))),
                "else_clause" => last = field(clause, "body"),
                _ => {}
            }
        }
        for (condition, body) in parts {
            if let Some(condition) = condition {
                self.expr(condition);
            }
            let before = self.held.clone();
            all.push(self.branch(&before, |walk| {
                if let Some(condition) = condition {
                    walk.assume(condition, true);
                }
                body.is_some_and(|b| walk.statement(b))
            }));
            self.held = before;
            if let Some(condition) = condition {
                self.assume(condition, false);
            }
        }
        let before = std::mem::take(&mut self.held);
        all.push(self.branch(&before, |walk| last.is_some_and(|b| walk.statement(b))));
        let ends = self.meet(all);
        if ends {
            self.held = before;
        }
        ends
    }

    /// What a condition says about variables where it holds, or where it does not.
    fn assume(&mut self, node: Node<'a>, holds: bool) {
        match node.kind() {
            "parenthesized_expression" => {
                if let Some(inner) = kids(node).into_iter().next() {
                    self.assume(inner, holds);
                }
            }
            "unary_op_expression" => {
                if field(node, "operator").is_some_and(|o| self.text(o) == "!") {
                    if let Some(inner) = field(node, "argument") {
                        self.assume(inner, !holds);
                    }
                }
            }
            "binary_expression" => {
                let (Some(left), Some(right)) = (field(node, "left"), field(node, "right")) else {
                    return;
                };
                let word = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                match word.to_ascii_lowercase().as_str() {
                    "&&" | "and" if holds => {
                        self.assume(left, true);
                        self.assume(right, true);
                    }
                    "||" | "or" if !holds => {
                        self.assume(left, false);
                        self.assume(right, false);
                    }
                    "||" | "or" | "&&" | "and" => {
                        let before = self.held.clone();
                        self.assume(left, holds);
                        let first = std::mem::replace(&mut self.held, before);
                        self.assume(right, holds);
                        let second = std::mem::take(&mut self.held);
                        self.meet(vec![Some(first), Some(second)]);
                    }
                    "instanceof" => {
                        let ty = match right.kind() {
                            "name" | "qualified_name" | "relative_name" | "relative_scope" => {
                                self.mean(&declared_or_scope(right, self.source), right)
                            }
                            _ => match self.expr(right) {
                                Ty::Class(of) => *of,
                                ty => ty,
                            },
                        };
                        let target = match left.kind() {
                            "parenthesized_expression" => assigned(left),
                            "assignment_expression" => field(left, "left"),
                            _ => Some(left),
                        };
                        let Some(name) = target.and_then(|t| self.key(t)) else {
                            return;
                        };
                        if holds {
                            self.is(name, ty);
                        } else if let Some(Ty::Any(all)) = self.held.get(name) {
                            let rest: Vec<Ty> = all.iter().filter(|t| **t != ty).cloned().collect();
                            self.held.insert(name, join(rest));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// A variable turns out to be of a type as well. What was known of it stays where that says more.
    fn is(&mut self, name: &'a str, ty: Ty) {
        let known = match self.held.get(name) {
            Some(Ty::Any(all)) => {
                let own = all.iter().filter(|t| self.all.narrows(t, &ty));
                own.cloned().collect()
            }
            Some(own @ Ty::Own(..)) if self.all.narrows(own, &ty) => vec![own.clone()],
            _ => Vec::new(),
        };
        let ty = if known.is_empty() { ty } else { join(known) };
        self.held.insert(name, ty);
    }

    /// How a variable or a property of one is called in what is held.
    fn key(&self, node: Node<'a>) -> Option<&'a str> {
        match node.kind() {
            "variable_name" | "by_ref" => variable(node, self.source),
            "member_access_expression"
            | "nullsafe_member_access_expression"
            | "scoped_property_access_expression" => {
                let whole = self.text(node);
                let plain = whole.len() < 80 && !whole.contains(['(', '[', '\n', ' ']);
                plain.then_some(whole)
            }
            _ => None,
        }
    }

    /// What is held under a variable, or below one in a list: `$all[$key]`.
    fn kept(&self, node: Node<'a>) -> Option<Ty> {
        if node.kind() != "subscript_expression" {
            return self.held.get(self.key(node)?).cloned();
        }
        match self.kept(kids(node).into_iter().next()?)? {
            Ty::List(item) => Some(*item),
            Ty::Plain => None,
            _ => Some(Ty::Unknown),
        }
    }

    fn put(&mut self, node: Node<'a>, ty: Ty) {
        match node.kind() {
            "list_literal" | "array_creation_expression" => {
                let item = self.all.item(&ty);
                for part in kids(node) {
                    let part = match part.kind() {
                        "array_element_initializer" => kids(part).into_iter().last(),
                        _ => Some(part),
                    };
                    if let Some(part) = part {
                        self.put(part, item.clone());
                    }
                }
            }
            "subscript_expression" => {
                // `$all[] = new Order` says what the list holds.
                let Some(of) = kids(node).into_iter().next() else {
                    return;
                };
                let known = match self.kept(of) {
                    Some(Ty::List(item)) => *item,
                    Some(Ty::Plain) | None => Ty::Plain,
                    _ => return,
                };
                self.put(of, Ty::List(Box::new(join([known, ty]))));
            }
            _ => {
                if let Some(name) = self.key(node) {
                    // What was known of its properties holds no longer.
                    let below = format!("${name}->");
                    self.held.retain(|key, _| !key.starts_with(&below));
                    self.held.insert(name, ty);
                }
            }
        }
    }

    fn class(&mut self, node: Node<'a>) {
        let Some(at) = self.reader.types.get(&node.start_byte()) else {
            return;
        };
        let def = self.reader.decl.types[*at as usize].def;
        let id = (self.file, def);
        let names = self.all.given(id, &[]);
        let before = (
            self.own.replace(id),
            std::mem::replace(&mut self.this, self.all.itself(id, &names)),
            std::mem::replace(&mut self.names, names),
            self.from.replace(def),
            std::mem::take(&mut self.held),
        );
        for member in field(node, "body").map(kids).unwrap_or_default() {
            match member.kind() {
                "method_declaration" => self.function(member),
                "property_declaration" | "const_declaration" | "enum_case" => {
                    for part in kids(member) {
                        self.member(part);
                    }
                }
                _ => {}
            }
        }
        (self.own, self.this, self.names, self.from, self.held) = before;
    }

    fn member(&mut self, node: Node<'a>) {
        match node.kind() {
            "property_hook_list" => {
                for hook in kids(node) {
                    let before = std::mem::take(&mut self.held);
                    if let Some(body) = field(hook, "body") {
                        self.statement(body);
                    }
                    self.held = before;
                }
            }
            "property_element" | "const_element" => {
                for part in kids(node).into_iter().skip(1) {
                    self.expr(part);
                }
            }
            _ => {}
        }
    }

    /// A function or method of the file.
    fn function(&mut self, node: Node<'a>) {
        let Some(at) = self.reader.funcs.get(&node.start_byte()) else {
            return;
        };
        let func = &self.reader.decl.funcs[*at as usize];
        let before = (
            self.from.replace(func.def),
            std::mem::take(&mut self.held),
            self.names.clone(),
            std::mem::take(&mut self.given),
        );
        for (name, bound) in &func.templates {
            let ty = self.mean(bound, node);
            self.names.insert(name.clone(), ty);
        }
        let list = field(node, "parameters").map(kids).unwrap_or_default();
        for one in list {
            let name = field(one, "name").and_then(|n| variable(n, self.source));
            if let Some(value) = field(one, "default_value") {
                self.expr(value);
            }
            let Some(name) = name else { continue };
            if let Some(at) = func.params.iter().position(|p| &*p.0 == name) {
                let mut ty = self.mean(&func.params[at].1, node);
                if super::vague(&ty) {
                    ty = self
                        .all
                        .promised((self.file, func.def), at, &self.this)
                        .unwrap_or(ty);
                }
                self.held.insert(name, ty);
            }
        }
        if let Some(body) = field(node, "body") {
            self.statement(body);
        }
        (self.from, self.held, self.names, self.given) = before;
    }

    /// A function written in place. `receives` is what its parameters without a type are given.
    fn closure(&mut self, node: Node<'a>, receives: &[Ty]) -> Ty {
        let arrow = node.kind() == "arrow_function";
        let before = self.held.clone();
        if !arrow {
            let mut kept = HashMap::new();
            for clause in kids(node)
                .into_iter()
                .filter(|n| n.kind() == "anonymous_function_use_clause")
            {
                for one in kids(clause) {
                    if let Some(name) = variable(one, self.source) {
                        if let Some(ty) = self.held.get(name) {
                            kept.insert(name, ty.clone());
                        }
                    }
                }
            }
            // Properties of `$this` stay what they are.
            kept.extend(
                before
                    .iter()
                    .filter(|(k, _)| k.starts_with("$this->"))
                    .map(|(k, t)| (*k, t.clone())),
            );
            self.held = kept;
        }
        let told = doc::named(comment(node, self.source), &["param"]);
        for (at, one) in field(node, "parameters")
            .map(kids)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            let Some(name) = field(one, "name").and_then(|n| variable(n, self.source)) else {
                continue;
            };
            let own = field(one, "type").map(|t| declared(t, self.source));
            let own = own.or_else(|| told.iter().find(|t| &*t.0 == name).map(|t| t.1.clone()));
            let mut ty = own.map_or(Ty::Unknown, |s| self.mean(&s, node));
            if ty == Ty::Unknown {
                ty = receives.get(at).cloned().unwrap_or(Ty::Unknown);
            }
            if one.kind() == "variadic_parameter" {
                ty = Ty::List(Box::new(ty));
            }
            self.held.insert(name, ty);
        }
        let given = std::mem::take(&mut self.given);
        let mut result = Ty::Unknown;
        if let Some(body) = field(node, "body") {
            if arrow {
                result = self.expr(body);
            } else {
                self.statement(body);
                if !self.given.is_empty() {
                    result = join(std::mem::take(&mut self.given));
                }
            }
        }
        self.given = given;
        // `use (&$found)`: what is put into it there is there afterwards.
        let inside = std::mem::replace(&mut self.held, before);
        for clause in kids(node)
            .into_iter()
            .filter(|n| n.kind() == "anonymous_function_use_clause")
        {
            for one in kids(clause).into_iter().filter(|n| n.kind() == "by_ref") {
                if let Some((name, ty)) =
                    variable(one, self.source).and_then(|n| Some((n, inside.get(n)?)))
                {
                    self.held.insert(name, ty.clone());
                }
            }
        }
        if let Some(own) = field(node, "return_type") {
            let own = self.mean(&declared(own, self.source), node);
            if !matches!(own, Ty::Unknown | Ty::Plain) {
                result = own;
            }
        }
        Ty::Fn(Box::new(result))
    }

    fn arguments(&mut self, list: Option<Node<'a>>) -> Vec<Arg<'a>> {
        let mut out = Vec::new();
        for one in list.map(kids).unwrap_or_default() {
            let value = match one.kind() {
                "argument" => {
                    let name = field(one, "name");
                    kids(one).into_iter().rfind(|n| Some(*n) != name)
                }
                _ => None,
            };
            let Some(node) = value else { continue };
            let ty = match CLOSURES.contains(&node.kind()) {
                true => Ty::Fn(Box::new(Ty::Unknown)),
                false => self.expr(node),
            };
            out.push(Arg { node, ty });
        }
        out
    }

    /// Goes into the functions among the arguments. `receives` says what the one at a place is given.
    fn closures(&mut self, args: &mut [Arg<'a>], receives: impl Fn(usize, &[Ty]) -> Vec<Ty>) {
        let types: Vec<Ty> = args.iter().map(|a| a.ty.clone()).collect();
        for (at, arg) in args.iter_mut().enumerate() {
            if CLOSURES.contains(&arg.node.kind()) {
                let given = receives(at, &types);
                arg.ty = self.closure(arg.node, &given);
            }
        }
    }

    /// What a call to these hands back, once its arguments have been gone through.
    fn call(&mut self, to: &[Id], on: &[Ty], list: Option<Node<'a>>) -> Ty {
        let mut args = self.arguments(list);
        let all = self.all;
        let first = to.first().copied();
        let learn = |types: &[Ty], func: Id| {
            let mut found = Names::new();
            if let Some(info) = all.func(func) {
                for (at, ty) in types.iter().enumerate() {
                    let said = info.params.get(at).or(info.params.last()).map(|p| &p.1);
                    let said = match said {
                        Some(Said::List(item))
                            if at + 1 >= info.params.len() && !matches!(ty, Ty::List(_)) =>
                        {
                            Some(&**item)
                        }
                        said => said,
                    };
                    if let Some(said) = said {
                        Php::learn(said, ty, &info.templates, &mut found);
                    }
                }
            }
            found
        };
        self.closures(&mut args, |at, types| {
            let Some((func, info)) = first.and_then(|f| Some((f, all.func(f)?))) else {
                return Vec::new();
            };
            let Some(Said::Fn(takes, _)) = info.params.get(at).map(|p| &p.1) else {
                return Vec::new();
            };
            let mut names = learn(types, func);
            let on = on.first().cloned().unwrap_or(Ty::Unknown);
            let holder = all.holder(func);
            if let (Ty::Own(id, args), Some(holder)) = (&on, holder) {
                names.extend(all.names_at(*id, args, holder, 0).unwrap_or_default());
            }
            let place = Place {
                file: func.0,
                scope: info.scope,
                own: holder,
                late: &on,
                names: &names,
            };
            takes.iter().map(|said| all.mean(said, place, 0)).collect()
        });
        let types: Vec<Ty> = args.into_iter().map(|a| a.ty).collect();
        let results = to.iter().enumerate().map(|(at, func)| {
            let learned = learn(&types, *func);
            all.result(*func, on.get(at), &learned)
        });
        match to.len() {
            0 => Ty::Unknown,
            _ => join(results),
        }
    }

    fn method(&mut self, name: Node<'a>, on: &Ty, list: Option<Node<'a>>) -> Ty {
        let word = self.text(name);
        let reached = self.all.reach(on, word);
        self.site(name, word, reached.to.clone(), reached.bound(), Use::Call);
        let made = self.call(&reached.to, &reached.on, list);
        self.claimed(word, list);
        made
    }

    /// `$this->assertInstanceOf(Order::class, $order)` of a test.
    fn claimed(&mut self, name: &str, list: Option<Node<'a>>) {
        if name != "assertInstanceOf" {
            return;
        }
        let values = list.map(kids).unwrap_or_default().into_iter();
        let values: Vec<Node> = values.filter_map(|a| kids(a).into_iter().last()).collect();
        if let [class, value, ..] = values[..] {
            let named = kids(class)
                .into_iter()
                .next()
                .filter(|_| class.kind() == "class_constant_access_expression");
            if let (Some(named), Some(key)) = (named, self.key(value)) {
                let ty = self.mean(&declared_or_scope(named, self.source), named);
                self.is(key, ty);
            }
        }
    }

    /// `new Order(…)`: its constructor, or the class where it has none.
    fn construct(&mut self, node: Node<'a>, made: &Ty, list: Option<Node<'a>>) -> Ty {
        let written = self.text(node).rsplit('\\').next().unwrap_or_default();
        match made {
            Ty::Own(id, args) => {
                let maker = self
                    .all
                    .methods
                    .get(id)
                    .and_then(|m| m.get("__construct"))
                    .copied();
                let name = self.all.ty(*id).map_or(arc(written), |t| t.name.clone());
                self.site(
                    node,
                    &name,
                    vec![maker.unwrap_or(*id)],
                    Bound::Known,
                    Use::Call,
                );
                let to: Vec<Id> = maker.into_iter().collect();
                self.call(&to, std::slice::from_ref(made), list);
                Ty::Own(*id, args.clone())
            }
            Ty::Any(all) => {
                let makers = all.iter().filter_map(|t| match t {
                    Ty::Own(id, _) => Some(
                        self.all
                            .methods
                            .get(id)?
                            .get("__construct")
                            .copied()
                            .unwrap_or(*id),
                    ),
                    _ => None,
                });
                let to: Vec<Id> = makers.collect();
                let bound = if to.is_empty() {
                    Bound::Unknown
                } else {
                    Bound::Known
                };
                self.site(node, written, to, bound, Use::Call);
                self.arguments_in(list);
                made.clone()
            }
            ty => {
                let bound = if matches!(ty, Ty::Outside(..)) {
                    Bound::External
                } else {
                    Bound::Unknown
                };
                self.site(node, written, Vec::new(), bound, Use::Call);
                self.arguments_in(list);
                ty.clone()
            }
        }
    }

    fn arguments_in(&mut self, list: Option<Node<'a>>) -> Vec<Ty> {
        let mut args = self.arguments(list);
        self.closures(&mut args, |_, _| Vec::new());
        args.into_iter().map(|a| a.ty).collect()
    }

    fn function_call(&mut self, name: Node<'a>, list: Option<Node<'a>>) -> Ty {
        let written = self.text(name);
        let scope = self.scope(name);
        let last = low(written.rsplit('\\').next().unwrap_or(written));
        let whole = {
            let imported = self
                .all
                .scope(self.file, scope)
                .and_then(|s| s.funcs.get(&low(written)));
            imported
                .cloned()
                .unwrap_or_else(|| self.all.whole(written, self.file, scope))
        };
        let find = |path: &str| {
            self.all
                .funcs
                .get(path)
                .and_then(|all| self.all.nearest(all, self.file))
        };
        // A function that its namespace does not have is one of all.
        let found =
            find(&whole).or_else(|| (!written.contains('\\')).then(|| find(&last)).flatten());
        let shown = written.rsplit('\\').next().unwrap_or(written);
        if let Some(func) = found {
            self.site(name, shown, vec![func], Bound::Known, Use::Call);
            return self.call(&[func], &[], list);
        }
        let bound = if self.all.known_funcs.contains(&last) {
            Bound::Unknown
        } else {
            Bound::External
        };
        self.site(name, shown, Vec::new(), bound, Use::Call);
        let mut args = self.arguments(list);
        let all = self.all;
        // `array_map(fn ($order) => …, $orders)` and its like hand over the items.
        self.closures(&mut args, |at, types| {
            let lists: Vec<Ty> = match (&*last, at) {
                ("array_map", 0) => types.iter().skip(1).map(|t| all.item(t)).collect(),
                (
                    "array_filter" | "usort" | "uasort" | "array_walk" | "array_find" | "array_any"
                    | "array_all",
                    1,
                ) => types.first().map(|t| all.item(t)).into_iter().collect(),
                ("array_reduce", 1) => {
                    let start = types.get(2).cloned().unwrap_or(Ty::Unknown);
                    let item = types.first().map_or(Ty::Unknown, |t| all.item(t));
                    vec![start, item]
                }
                _ => Vec::new(),
            };
            match (&*last, lists.first()) {
                ("usort" | "uasort", Some(item)) => vec![item.clone(); 2],
                _ => lists,
            }
        });
        if let ("assert", Some(claim)) = (&*last, args.first()) {
            self.assume(claim.node, true);
        }
        let types: Vec<Ty> = args.into_iter().map(|a| a.ty).collect();
        let first = types.first().cloned().unwrap_or(Ty::Unknown);
        match &*last {
            "array_map" => match first {
                Ty::Fn(item) => Ty::List(item),
                _ => Ty::List(Box::new(Ty::Unknown)),
            },
            name if same_list(name) => match first {
                Ty::Plain if types.len() > 1 => types[1].clone(),
                Ty::List(item) if *item == Ty::Plain && types.len() > 1 => types[1].clone(),
                list => match self.all.item(&list) {
                    Ty::Unknown => list,
                    item => Ty::List(Box::new(item)),
                },
            },
            name if one_item(name) => self.all.item(&first),
            "get_class" => Ty::Class(Box::new(first)),
            _ => Ty::Unknown,
        }
    }

    /// The class before `::`.
    fn before(&mut self, node: Node<'a>) -> Ty {
        match node.kind() {
            "relative_scope" | "name" | "qualified_name" | "relative_name" => {
                self.mean(&declared_or_scope(node, self.source), node)
            }
            _ => match self.expr(node) {
                Ty::Class(of) => *of,
                ty => ty,
            },
        }
    }

    fn expr(&mut self, node: Node<'a>) -> Ty {
        self.depth += 1;
        let ty = match self.depth < MAX_DEPTH {
            true => self.value(node),
            false => Ty::Unknown,
        };
        self.depth -= 1;
        ty
    }

    fn all_of(&mut self, node: Node<'a>) {
        for part in kids(node) {
            self.expr(part);
        }
    }

    fn value(&mut self, node: Node<'a>) -> Ty {
        let part = |name: &str| field(node, name);
        match node.kind() {
            "variable_name" => match variable(node, self.source) {
                Some("this") => self.held.get("this").unwrap_or(&self.this).clone(),
                Some(name) => self.held.get(name).cloned().unwrap_or(Ty::Unknown),
                None => Ty::Unknown,
            },
            "parenthesized_expression" | "error_suppression_expression" | "by_ref" => kids(node)
                .into_iter()
                .next()
                .map_or(Ty::Unknown, |n| self.expr(n)),
            "clone_expression" => kids(node)
                .into_iter()
                .next()
                .map_or(Ty::Unknown, |n| self.expr(n)),
            "integer" | "float" | "boolean" | "null" | "string" => Ty::Plain,
            "encapsed_string" | "heredoc" | "shell_command_expression" => {
                self.all_of(node);
                Ty::Plain
            }
            "heredoc_body" => {
                self.all_of(node);
                Ty::Plain
            }
            "member_call_expression" | "nullsafe_member_call_expression" => {
                let on = part("object").map_or(Ty::Unknown, |n| self.expr(n));
                match part("name").filter(|n| n.kind() == "name") {
                    Some(name) => self.method(name, &on, part("arguments")),
                    None => {
                        if let Some(name) = part("name") {
                            self.expr(name);
                        }
                        self.arguments_in(part("arguments"));
                        Ty::Unknown
                    }
                }
            }
            "scoped_call_expression" => {
                let on = part("scope").map_or(Ty::Unknown, |n| self.before(n));
                // `parent::run()` still runs on this object.
                let late = part("scope").is_some_and(|n| n.kind() == "relative_scope");
                match part("name").filter(|n| n.kind() == "name") {
                    Some(name) => {
                        let word = self.text(name);
                        let mut reached = self.all.reach(&on, word);
                        self.site(name, word, reached.to.clone(), reached.bound(), Use::Call);
                        if late && matches!(self.this, Ty::Own(..)) {
                            for ty in &mut reached.on {
                                *ty = self.this.clone();
                            }
                        }
                        let made = self.call(&reached.to, &reached.on, part("arguments"));
                        self.claimed(word, part("arguments"));
                        // An enum's `from`, `tryFrom` and `cases` are written nowhere.
                        match (&on, &*low(word)) {
                            (Ty::Own(..), "from" | "tryfrom") if reached.to.is_empty() => on,
                            (Ty::Own(..), "cases") if reached.to.is_empty() => {
                                Ty::List(Box::new(on))
                            }
                            _ => made,
                        }
                    }
                    None => {
                        self.arguments_in(part("arguments"));
                        Ty::Unknown
                    }
                }
            }
            "function_call_expression" => match part("function") {
                Some(name)
                    if matches!(name.kind(), "name" | "qualified_name" | "relative_name") =>
                {
                    self.function_call(name, part("arguments"))
                }
                Some(called) => {
                    let on = self.expr(called);
                    self.arguments_in(part("arguments"));
                    match on {
                        Ty::Fn(gives) => *gives,
                        // `$handler($request)` runs `__invoke`.
                        on => match self.all.reach(&on, "__invoke").to.first() {
                            Some(func) => self.all.result(*func, Some(&on), &Names::new()),
                            None => Ty::Unknown,
                        },
                    }
                }
                None => Ty::Unknown,
            },
            "object_creation_expression" => {
                let parts = kids(node);
                let list = parts.iter().copied().find(|n| n.kind() == "arguments");
                match parts.first().copied() {
                    Some(class) if class.kind() == "anonymous_class" => {
                        let list = kids(class).into_iter().find(|n| n.kind() == "arguments");
                        self.arguments_in(list);
                        self.class(class);
                        let at = self.reader.types.get(&class.start_byte());
                        at.map_or(Ty::Unknown, |at| {
                            Ty::Own(
                                (self.file, self.reader.decl.types[*at as usize].def),
                                Vec::new(),
                            )
                        })
                    }
                    Some(class) if class.kind() != "arguments" => {
                        let made = match self.text(class) {
                            // The grammar reads these as names here.
                            "static" | "self" | "parent" => {
                                self.mean(&doc::read(self.text(class)).0, class)
                            }
                            _ => self.before(class),
                        };
                        match class.kind() {
                            "name" | "qualified_name" | "relative_name" | "relative_scope" => {
                                self.construct(class, &made, list)
                            }
                            _ => {
                                self.arguments_in(list);
                                made
                            }
                        }
                    }
                    _ => Ty::Unknown,
                }
            }
            "member_access_expression" | "nullsafe_member_access_expression" => {
                let on = part("object").map_or(Ty::Unknown, |n| self.expr(n));
                if let Some(ty) = self.key(node).and_then(|k| self.held.get(k)) {
                    return ty.clone();
                }
                match part("name").filter(|n| n.kind() == "name") {
                    Some(name) => self.all.property(&on, self.text(name), 0),
                    None => Ty::Unknown,
                }
            }
            "scoped_property_access_expression" => {
                let on = part("scope").map_or(Ty::Unknown, |n| self.before(n));
                if let Some(ty) = self.key(node).and_then(|k| self.held.get(k)) {
                    return ty.clone();
                }
                let name = part("name").and_then(|n| variable(n, self.source));
                name.map_or(Ty::Unknown, |name| self.all.property(&on, name, 0))
            }
            "class_constant_access_expression" => {
                let parts = kids(node);
                let on = parts.first().map_or(Ty::Unknown, |n| self.before(*n));
                match parts.last().map(|n| self.text(*n)) {
                    Some("class") => Ty::Class(Box::new(on)),
                    // A case of an enum is one of it.
                    _ => match &on {
                        Ty::Own(id, _)
                            if self
                                .all
                                .ty(*id)
                                .is_some_and(|t| t.kind == super::Kind::Enum) =>
                        {
                            on
                        }
                        _ => Ty::Unknown,
                    },
                }
            }
            "assignment_expression" | "reference_assignment_expression" => {
                let ty = part("right").map_or(Ty::Unknown, |n| self.expr(n));
                if let Some(left) = part("left") {
                    if self.key(left).is_none() || left.kind() != "variable_name" {
                        self.expr(left);
                    }
                    self.put(left, ty.clone());
                }
                ty
            }
            "augmented_assignment_expression" => {
                let ty = part("right").map_or(Ty::Unknown, |n| self.expr(n));
                let Some(left) = part("left") else { return ty };
                let own = self.expr(left);
                let word = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                match word {
                    "??=" => {
                        let ty = if own == Ty::Unknown { ty } else { own };
                        self.put(left, ty.clone());
                        ty
                    }
                    _ => Ty::Plain,
                }
            }
            "binary_expression" => {
                let left = part("left").map_or(Ty::Unknown, |n| self.expr(n));
                let word = node
                    .child_by_field_name("operator")
                    .map_or("", |o| self.text(o));
                let word = word.to_ascii_lowercase();
                // The right side runs only where the left one holds, or does not.
                let before =
                    matches!(&*word, "&&" | "and" | "||" | "or").then(|| self.held.clone());
                if let (Some(_), Some(left)) = (&before, part("left")) {
                    self.assume(left, matches!(&*word, "&&" | "and"));
                }
                let right = part("right").filter(|_| word != "instanceof");
                let right = right.map_or(Ty::Unknown, |n| self.expr(n));
                if let Some(before) = before {
                    self.held = before;
                }
                match &*word {
                    "??" => join([left, right].into_iter().filter(|t| *t != Ty::Unknown)),
                    "+" if matches!(left, Ty::List(_)) => left,
                    _ => Ty::Plain,
                }
            }
            "conditional_expression" => {
                let condition = part("condition");
                let first = condition.map_or(Ty::Unknown, |n| self.expr(n));
                let before = self.held.clone();
                if let Some(condition) = condition {
                    self.assume(condition, true);
                }
                let body = part("body").map_or(first, |n| self.expr(n));
                self.held = before.clone();
                if let Some(condition) = condition {
                    self.assume(condition, false);
                }
                let other = part("alternative").map_or(Ty::Unknown, |n| self.expr(n));
                self.held = before;
                join([body, other])
            }
            "match_expression" => {
                if let Some(condition) = part("condition") {
                    self.expr(condition);
                }
                let mut all = Vec::new();
                for arm in part("body").map(kids).unwrap_or_default() {
                    let before = self.held.clone();
                    for condition in field(arm, "conditional_expressions")
                        .map(kids)
                        .unwrap_or_default()
                    {
                        self.expr(condition);
                        // `match (true) { $x instanceof Order => … }`
                        self.assume(condition, true);
                    }
                    if let Some(value) = field(arm, "return_expression") {
                        let ty = self.expr(value);
                        if value.kind() != "throw_expression" {
                            all.push(ty);
                        }
                    }
                    self.held = before;
                }
                join(all)
            }
            "array_creation_expression" => self.array(node),
            "subscript_expression" => {
                let mut parts = kids(node).into_iter();
                let on = parts.next().map_or(Ty::Unknown, |n| self.expr(n));
                for part in parts {
                    self.expr(part);
                }
                match &on {
                    Ty::Own(..) => {
                        let get = self.all.reach(&on, "offsetget").to.first().copied();
                        let given = get.map(|func| self.all.result(func, Some(&on), &Names::new()));
                        given.unwrap_or_else(|| self.all.item(&on))
                    }
                    _ => self.all.item(&on),
                }
            }
            "anonymous_function" | "arrow_function" => self.closure(node, &[]),
            "cast_expression" => {
                let ty = part("value").map_or(Ty::Unknown, |n| self.expr(n));
                match (part("type").map(|t| self.text(t)), ty) {
                    (Some("array"), Ty::List(item)) => Ty::List(item),
                    (Some("object"), ty) => ty,
                    _ => Ty::Plain,
                }
            }
            "throw_expression" | "print_intrinsic" | "yield_expression" => {
                self.all_of(node);
                Ty::Unknown
            }
            "name" | "qualified_name" | "relative_name" | "relative_scope" | "comment" => {
                Ty::Unknown
            }
            "compound_statement"
            | "expression_statement"
            | "if_statement"
            | "foreach_statement" => {
                self.statement(node);
                Ty::Unknown
            }
            _ => {
                self.all_of(node);
                Ty::Unknown
            }
        }
    }

    fn array(&mut self, node: Node<'a>) -> Ty {
        let mut items = Vec::new();
        let mut words = Vec::new();
        for element in kids(node) {
            let Some(value) = kids(element).into_iter().last() else {
                continue;
            };
            if value.kind() == "string" {
                words.push(value);
            }
            for key in kids(element).into_iter().rev().skip(1) {
                self.expr(key);
            }
            items.push(self.expr(value));
        }
        // `[$this, 'run']` and `[Order::class, 'find']` name a method.
        if let ([on, Ty::Plain], [word]) = (&items[..], &words[..]) {
            let on = match on {
                Ty::Class(of) => (**of).clone(),
                on => on.clone(),
            };
            if matches!(on, Ty::Own(..)) {
                let name = self.text(*word).trim_matches(['\'', '"']);
                let reached = self.all.reach(&on, name);
                if !reached.to.is_empty() {
                    let gives = self.all.result(reached.to[0], Some(&on), &Names::new());
                    self.site(*word, name, reached.to, Bound::Known, Use::Value);
                    return Ty::Fn(Box::new(gives));
                }
            }
        }
        match items.is_empty() {
            true => Ty::List(Box::new(Ty::Plain)),
            false => Ty::List(Box::new(join(items))),
        }
    }
}

fn assigned(node: Node) -> Option<Node> {
    let inner = kids(node).into_iter().next()?;
    match inner.kind() {
        "parenthesized_expression" => assigned(inner),
        "assignment_expression" => field(inner, "left"),
        _ => Some(inner),
    }
}

/// `self`, `static`, `parent` or the name of a class.
fn declared_or_scope(node: Node, source: &str) -> Said {
    doc::read(text(node, source)).0
}
