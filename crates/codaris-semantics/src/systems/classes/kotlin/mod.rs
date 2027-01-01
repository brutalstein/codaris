//! Kotlin shares its types with Java: a project that has both calls across. What is its own is said here: functions
//! outside classes, extensions, companions, other names of types, and types that are only seen from a value.

mod library;
mod read;
#[cfg(test)]
mod tests;
mod walk;

use super::super::{arc, parse, DefInfo, Id, Names, Site, Span, Ty, Written};
use super::read::Decl;
use super::{At, Classes, Named};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, RwLock};

/// A function written in place whose parameters are not looked at yet, by how many it names.
pub(super) const LAMBDA: &str = "lambda";
/// The argument behind the brackets.
pub(super) const LAST: &str = "{}";

/// Values followed from one to the next to find the type of the first.
const MAX_VALUES: u32 = 40;

/// A function by its definition and 0, a property by that of its type and its place, counted from 1.
type Value = (u32, u32, u32);

/// Types worked out from values. All of them are filled in while the files are joined, one after another, so that the
/// answers do not depend on which file is asked about first.
#[derive(Default)]
pub(super) struct Inferred {
    types: RwLock<HashMap<Value, Option<Ty>>>,
}

thread_local! {
    static PARSER: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
    static VALUES: Cell<u32> = const { Cell::new(0) };
}

pub(super) fn is_kotlin(path: &str) -> bool {
    path.ends_with(".kt") || path.ends_with(".kts")
}

fn tree(source: &str) -> Option<tree_sitter::Tree> {
    parse(&PARSER, tree_sitter_kotlin_ng::LANGUAGE.into(), source)
}

pub(super) fn read(path: &str, source: &str) -> (Decl, Vec<DefInfo>, Vec<Span>) {
    let plain = codaris_syntax::plain_kotlin(source);
    let Some(tree) = tree(&plain) else {
        return (Decl::default(), Vec::new(), Vec::new());
    };
    let mut reader = read::Reader::new(source, path);
    reader.file(tree.root_node());
    (reader.decl, reader.infos, reader.spans)
}

pub(super) fn sites<const SHARP: bool>(all: &Classes<SHARP>, file: u32, source: &str) -> Vec<Site> {
    let plain = codaris_syntax::plain_kotlin(source);
    let Some(tree) = tree(&plain) else {
        return Vec::new();
    };
    let path = all.paths.get(file as usize).map_or("", String::as_str);
    let mut reader = read::Reader::new(source, path);
    reader.file(tree.root_node());
    super::library::with_strict_numbers(|| {
        let mut walk = walk::Walk::new(all, file, source, &reader);
        walk.file(tree.root_node());
        walk.sites
    })
}

/// What a function in a property gives.
fn handed_back(held: &Ty) -> Ty {
    match held {
        Ty::Fn(_, result) => (**result).clone(),
        Ty::Ext(name, args) if super::library::is_fun(name) => {
            args.last().cloned().unwrap_or(Ty::Unknown)
        }
        _ => Ty::Unknown,
    }
}

/// Runs a look-up that can come back to itself: `val a = b` and `val b = a`.
fn within_reach(look: impl FnOnce() -> Ty) -> Ty {
    let depth = VALUES.with(Cell::get);
    if depth >= MAX_VALUES {
        return Ty::Unknown;
    }
    VALUES.with(|v| v.set(depth + 1));
    let ty = look();
    VALUES.with(|v| v.set(depth));
    ty
}

impl<const SHARP: bool> Classes<SHARP> {
    /// The type of a function's result or of a property.
    pub(super) fn worked_out(&self, key: Value, written: &Written, at: At, names: &Names) -> Ty {
        if SHARP || !matches!(written, Written::Binding(..) | Written::Assoc(..)) {
            return self.resolve(written, at, names, 0);
        }
        let known = |all: &Inferred| all.types.read().ok()?.get(&key).cloned();
        let ty = match known(&self.inferred) {
            Some(known) => known.unwrap_or(Ty::Unknown),
            None => {
                let set = |ty: Option<Ty>| {
                    if let Ok(mut all) = self.inferred.types.write() {
                        all.insert(key, ty);
                    }
                };
                // Unknown while it is worked out: a value can lead back to itself.
                set(None);
                let open = at.inside.map(|id| self.this(id).1).unwrap_or_default();
                let ty = self.resolve(written, at, &open, 0);
                set(Some(ty.clone()));
                ty
            }
        };
        super::put(&ty, names, 0)
    }

    /// Works out every type that is only seen from a value.
    /// What `expect fun open(size: Int = 3)` lets a call leave out, its `actual` lets it leave out as well.
    fn share_defaults(&mut self) {
        let mut twins: HashMap<(&str, &str, &str), Vec<Id>> = HashMap::new();
        for (file, decl) in self.files.iter().enumerate().filter(|(_, d)| d.kotlin) {
            for func in decl.funcs.iter().filter(|f| !f.params.is_empty()) {
                let Some(ty) = decl.types.get(func.owner as usize) else {
                    continue;
                };
                let holder = if ty.facade { "" } else { &*ty.name };
                let key = (&*ty.space, holder, &*func.name);
                twins.entry(key).or_default().push((file as u32, func.def));
            }
        }
        let mut shorter: Vec<(Id, usize)> = Vec::new();
        for all in twins.values().filter(|all| (2..32).contains(&all.len())) {
            for one in all {
                let Some(own) = self.func(*one) else { continue };
                let same = all.iter().filter(|other| other.0 != one.0);
                let same = same.filter_map(|other| self.func(*other));
                let least = same.filter(|f| f.params == own.params).map(|f| f.least);
                if let Some(least) = least.min().filter(|n| *n < own.least) {
                    shorter.push((*one, least));
                }
            }
        }
        self.shorter.extend(shorter);
    }

    pub(super) fn infer(&mut self) {
        self.share_defaults();
        super::library::with_strict_numbers(|| self.infer_all());
    }

    fn infer_all(&self) {
        for (file, decl) in self.files.iter().enumerate().filter(|(_, d)| d.kotlin) {
            let file = file as u32;
            for ty in &decl.types {
                let id = (file, ty.def);
                let at = At {
                    file,
                    inside: Some(id),
                };
                for (nth, (_, written)) in ty.fields.iter().enumerate() {
                    self.worked_out((file, ty.def, nth as u32 + 1), written, at, &Names::new());
                }
            }
            for func in &decl.funcs {
                let id = (file, func.def);
                let at = At {
                    file,
                    inside: self.holder(id),
                };
                self.worked_out((file, func.def, 0), &func.result, at, &Names::new());
            }
        }
    }

    pub(super) fn link_kotlin(&mut self, paths: &[String]) {
        self.paths = paths.to_vec();
        for (file, decl) in self.files.iter().enumerate().filter(|(_, d)| d.kotlin) {
            let file = file as u32;
            for func in decl.funcs.iter().filter(|f| f.marks.extends) {
                self.extending.insert(func.name.clone());
            }
            for (at, alias) in decl.aliases.iter().enumerate() {
                let own = self.aliases.entry(alias.space.clone()).or_default();
                own.entry(alias.name.clone()).or_insert((file, at as u32));
            }
            for ty in &decl.types {
                let id = (file, ty.def);
                if ty.companion {
                    if let Some(outer) = self.outer.get(&id) {
                        self.companions.insert(*outer, id);
                    }
                }
            }
            let space = decl.space.clone().unwrap_or_else(|| arc(""));
            for (at, ty) in decl.types.iter().enumerate() {
                // The class of a file is the one that holds functions without being an owner of theirs.
                if !ty.facade {
                    continue;
                }
                self.facades
                    .entry(space.clone())
                    .or_default()
                    .push((file, ty.def));
                let free = self.free.entry(space.clone()).or_default();
                for func in decl
                    .funcs
                    .iter()
                    .filter(|f| f.owner == at as u32 && !f.marks.near)
                {
                    self.outside_names.insert(func.name.clone());
                    free.entry(func.name.clone())
                        .or_default()
                        .push((file, func.def));
                }
            }
        }
    }

    /// Looks beside a type: in its companion, and in those of the types above it.
    pub(super) fn beside<T>(&self, ty: &Ty, look: impl Fn(&Ty) -> Option<T>) -> (Option<T>, bool) {
        if !matches!(ty, Ty::Own(..)) || self.companions.is_empty() {
            return (None, false);
        }
        let mut outside = false;
        for one in self.line(ty) {
            let Ty::Own(id, _) = one else { continue };
            let Some(companion) = self.companions.get(&id).filter(|c| **c != id) else {
                continue;
            };
            let companion = Ty::Own(*companion, Vec::new());
            if let Some(found) = look(&companion) {
                return (Some(found), false);
            }
            outside |= self
                .line(&companion)
                .iter()
                .any(|t| matches!(t, Ty::Ext(..)));
        }
        (None, outside)
    }

    /// How well a function written in place, with so many parameters named, fits what is asked for.
    pub(super) fn stands_for(&self, named: usize, wanted: &Ty) -> Option<u32> {
        // Without a name for it, one parameter is `it`.
        let fits = |asked: usize| asked == named || named == 0 && asked == 1;
        match wanted {
            Ty::Own(id, _) => {
                let asked = self.only_method(*id)?;
                fits(self.func(asked)?.params.len()).then_some(3)
            }
            Ty::Ext(name, args) => match (super::library::handed(name, args), &**name) {
                (Some(asked), "fun@" | "fun@!") => fits(asked.len() - 1).then_some(3),
                (Some(asked), _) => fits(asked.len()).then_some(3),
                (None, "object") => Some(1),
                (None, name) => (!super::library::is_basic(name) && name != "[]").then_some(0),
            },
            Ty::Param(..) => Some(1),
            _ => Some(0),
        }
    }

    /// The type that another name for it means where it is written.
    pub(super) fn other_name(
        &self,
        path: &[Arc<str>],
        args: Vec<Ty>,
        at: At,
        depth: u32,
    ) -> Option<Ty> {
        let [name] = path else { return None };
        let decl = self.files.get(at.file as usize).filter(|d| d.kotlin)?;
        let of = |space: &str, name: &str| self.aliases.get(space)?.get(name).copied();
        let explicit = decl.imports.iter().filter(|i| !i.all).find_map(|i| {
            let (last, before) = i.path.split_last()?;
            let called = i.alias.as_ref().unwrap_or(last);
            (called == name)
                .then(|| of(&before.join("."), last))
                .flatten()
        });
        let own = || of(decl.space.as_deref()?, name);
        let all = || {
            let mut open = decl.imports.iter().filter(|i| i.all);
            open.find_map(|i| of(&i.path.join("."), name))
        };
        let (file, position) = explicit.or_else(own).or_else(all)?;
        let alias = self
            .files
            .get(file as usize)?
            .aliases
            .get(position as usize)?;
        let names: Names = alias.generics.iter().cloned().zip(args).collect();
        let there = At { file, inside: None };
        Some(self.resolve(&alias.ty, there, &names, depth + 1))
    }

    pub(super) fn other_names(&self, name: &str) -> Vec<Arc<str>> {
        let mut out = BTreeSet::new();
        for decl in self.files.iter().filter(|d| d.kotlin) {
            let named = decl
                .imports
                .iter()
                .filter(|i| i.path.last().is_some_and(|l| &**l == name));
            out.extend(named.filter_map(|i| i.alias.clone()));
            for alias in &decl.aliases {
                if matches!(&alias.ty, Written::Path(path, _) if path.last().is_some_and(|l| &**l == name))
                {
                    out.insert(alias.name.clone());
                }
            }
        }
        out.into_iter().collect()
    }

    /// Functions of a name that stand outside classes, or in an object that is imported from, the nearest first: what
    /// is imported by name, what is of the same package, what comes with everything of a package.
    pub(super) fn free_functions(&self, file: u32, name: &str) -> [Vec<Id>; 3] {
        let mut out = [Vec::new(), Vec::new(), Vec::new()];
        let Some(decl) = self.files.get(file as usize) else {
            return out;
        };
        let of = |space: &str, name: &str, into: &mut Vec<Id>| {
            let found = self.free.get(space).and_then(|s| s.get(name));
            for id in found.into_iter().flatten() {
                let hidden = id.0 != file && self.func(*id).is_some_and(|f| f.marks.private);
                if !hidden && !into.contains(id) {
                    into.push(*id);
                }
            }
        };
        // `import a.b.Rules.check` out of an object, or out of a class of Java.
        let member = |path: &[Arc<str>], name: &str, into: &mut Vec<Id>| {
            if let Some(Named::Own(id)) = self.qualified(path, 0) {
                into.extend(
                    self.methods(&Ty::Own(id, Vec::new()), name)
                        .found
                        .into_iter()
                        .map(|f| f.0),
                );
            }
        };
        let plain = name.trim_start_matches('=');
        for import in decl.imports.iter() {
            if import.all {
                of(&import.path.join("."), name, &mut out[2]);
                member(&import.path, name, &mut out[2]);
                continue;
            }
            let Some((last, before)) = import.path.split_last() else {
                continue;
            };
            if &**import.alias.as_ref().unwrap_or(last) == plain {
                let real = match name.starts_with('=') {
                    true => format!("={last}"),
                    false => last.to_string(),
                };
                of(&before.join("."), &real, &mut out[0]);
                member(before, &real, &mut out[0]);
            }
        }
        of(decl.space.as_deref().unwrap_or(""), name, &mut out[1]);
        for tier in &mut out {
            self.own_module(file, tier);
        }
        out
    }

    /// Several modules of a project can each have a function of one package, name and shape: the caller's own is meant.
    fn own_module(&self, file: u32, all: &mut Vec<Id>) {
        let module = |file: u32| {
            let path = self.paths.get(file as usize).map_or("", String::as_str);
            path.find("/src/").map_or("", |at| &path[..at])
        };
        if all.len() < 2 {
            return;
        }
        let here = module(file);
        let (own, other): (Vec<Id>, Vec<Id>) = all.iter().partition(|id| module(id.0) == here);
        if own.is_empty() || other.is_empty() {
            return;
        }
        // The tests of one module know nothing of those of another.
        let tests = |file: u32| {
            let path = self.paths.get(file as usize).map_or("", String::as_str);
            let set = path.split("/src/").nth(1).and_then(|p| p.split('/').next());
            set.is_some_and(|s| s.to_ascii_lowercase().ends_with("test"))
        };
        all.retain(|id| {
            !other.contains(id) || !tests(id.0) && !own.iter().any(|o| self.same_shape(*o, *id))
        });
    }

    /// The type of a value that stands outside classes.
    fn free_value(&self, file: u32, name: &str) -> Option<Ty> {
        let decl = self.files.get(file as usize)?;
        let of = |space: &str, name: &str| {
            let facades = self.facades.get(space)?.iter();
            facades.copied().find_map(|id| {
                let has = self.ty(id)?.fields.iter().any(|f| &*f.0 == name);
                has.then(|| self.field(&Ty::Own(id, Vec::new()), name))?
            })
        };
        let member = |path: &[Arc<str>], name: &str| match self.qualified(path, 0) {
            Some(Named::Own(id)) => self.field(&Ty::Own(id, Vec::new()), name),
            _ => None,
        };
        let named = decl.imports.iter().filter(|i| !i.all).find_map(|i| {
            let (last, before) = i.path.split_last()?;
            let called = i.alias.as_ref().unwrap_or(last);
            (**called == *name)
                .then(|| of(&before.join("."), last).or_else(|| member(before, last)))?
        });
        named
            .or_else(|| of(decl.space.as_deref()?, name))
            .or_else(|| {
                let mut open = decl.imports.iter().filter(|i| i.all);
                open.find_map(|i| of(&i.path.join("."), name).or_else(|| member(&i.path, name)))
            })
    }

    /// `name` or `name(…)` as the value of a property or the result of a function.
    pub(super) fn named_value(&self, name: &str, or: &Written, at: At, names: &Names) -> Ty {
        within_reach(|| {
            let called = *or != Written::Unknown;
            let mut around = at.inside;
            for _ in 0..16 {
                let Some(id) = around else { break };
                let (this, _) = self.this(id);
                if name == "this" {
                    return this;
                }
                if called && matches!(name, "apply" | "also") {
                    return this;
                }
                let ty = self.member(&this, name, called);
                if ty.is_known() {
                    return ty;
                }
                around = self.outer.get(&id).copied();
            }
            if let Some(ty) = self.free_value(at.file, name) {
                return ty;
            }
            let free = self
                .free_functions(at.file, name)
                .into_iter()
                .find(|t| !t.is_empty());
            if let Some(ids) = free {
                return self.same_result(ids.iter().map(|id| (*id, Names::new())));
            }
            match self.find(&[arc(name)], at, 0) {
                Named::Own(id) => match or {
                    Written::Unknown => Ty::Own(id, Vec::new()),
                    _ => self.resolve(or, at, names, 1),
                },
                _ => match library::made(name, &[], None) {
                    Ty::Unknown => self
                        .other_name(&[arc(name)], Vec::new(), at, 1)
                        .unwrap_or(Ty::Unknown),
                    ty => ty,
                },
            }
        })
    }

    pub(super) fn member_value(
        &self,
        on: &Written,
        name: &str,
        called: bool,
        at: At,
        names: &Names,
    ) -> Ty {
        within_reach(|| {
            let on = self.resolve(on, at, names, 1);
            let ty = self.member(&on, name, called);
            if ty.is_known() || !on.is_known() {
                return ty;
            }
            if let Ty::Own(id, _) = &on {
                if let Some(inner) = self.nested(*id, name, 0) {
                    return Ty::Own(inner, Vec::new());
                }
            }
            for free in [format!("={name}"), name.to_owned()] {
                let tiers = self.free_functions(at.file, &free).into_iter();
                let fits = tiers
                    .flatten()
                    .filter(|id| self.extends(*id, &on))
                    .map(|id| {
                        let mut found = Names::new();
                        self.learn(&self.param(id, 0, &self.unset(id)), &on, &mut found);
                        (id, found)
                    });
                let ty = self.same_result(fits);
                if ty.is_known() {
                    return ty;
                }
            }
            library::call(&on, name, &[], None)
        })
    }

    /// Does a class of the project have a method of this name?
    fn has_method(&self, name: &str) -> bool {
        self.methods
            .iter()
            .any(|(id, own)| !self.ty(*id).is_some_and(|t| t.facade) && own.contains_key(name))
    }

    /// Type parameters of a function while nothing is known of them.
    fn unset(&self, id: Id) -> Names {
        let own = self.func(id).map(|f| &f.generics[..]).unwrap_or_default();
        let each = own
            .iter()
            .map(|(n, _)| (n.clone(), Ty::Param(n.clone(), Vec::new())));
        each.collect()
    }

    /// Can an extension be called on a value?
    fn extends(&self, id: Id, on: &Ty) -> bool {
        let Some(func) = self.func(id).filter(|f| f.marks.extends) else {
            return false;
        };
        let holder = self.holder(id);
        let at = At {
            file: id.0,
            inside: holder,
        };
        let mut names = holder.map(|h| self.this(h).1).unwrap_or_default();
        self.open(&func.generics, at, &mut names);
        on.is_known() && self.fits(on, &self.param(id, 0, &names)).is_some()
    }

    fn same_result(&self, all: impl Iterator<Item = (Id, Names)>) -> Ty {
        let mut out: Option<Ty> = None;
        for (id, names) in all {
            let ty = self.returned(id, &names, &[], &[], 0);
            match &out {
                Some(own) if *own != ty => return Ty::Unknown,
                _ => out = Some(ty),
            }
        }
        out.unwrap_or(Ty::Unknown)
    }

    /// A property of a value, what a method without arguments gives, or what Java wrote a getter for.
    /// `called`: it stands with brackets behind it, so a function goes first.
    fn member(&self, on: &Ty, name: &str, called: bool) -> Ty {
        let methods = self.methods(on, name).found;
        if !called || methods.is_empty() {
            if let Some(ty) = self.field(on, name) {
                return match called {
                    true => handed_back(&ty),
                    false => ty,
                };
            }
        }
        let methods = match methods.is_empty() {
            true => self.getter(on, name),
            false => methods
                .into_iter()
                .filter(|(id, _)| self.func(*id).is_some_and(|f| !f.marks.extends))
                .collect(),
        };
        self.same_result(methods.into_iter())
    }

    /// `getName` and `isOpen` of a class of Java, for `name` and `isOpen`.
    fn getter(&self, on: &Ty, name: &str) -> Vec<(Id, Names)> {
        let mut letters = name.chars();
        let Some(first) = letters.next() else {
            return Vec::new();
        };
        let getter = format!("get{}{}", first.to_uppercase(), letters.as_str());
        let found = self.methods(on, &getter).found;
        match found.is_empty() && name.starts_with("is") {
            true => self.methods(on, name).found,
            false => found,
        }
    }
}
