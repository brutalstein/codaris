//! What the files of a project declare together: modules and crates, impls by type, and what a path or method stands for.

use super::super::{arc, text, unify, Bound, DefInfo, Id, Index, Names, Site, Span, Ty, Written};
use super::library::{ext, is_holder, is_list, is_map, is_primitive, is_range};
use super::walk::Walk;
use super::{
    last_name, macros, tree, Decl, Form, Func, Generics, Home, Impl, Reader, Shape, Type, BLOCK,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// Names, imports and aliases followed for one path.
const MAX_FOLLOWED: usize = 200;
const MAX_NESTED: u32 = 24;
/// `Box<Arc<T>>` and `Deref` impls looked through for one name.
const MAX_THROUGH: usize = 8;

/// The key impls are kept under.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Own(Id),
    Ext(Arc<str>),
    /// `impl<T: Bound> Trait for T`
    Any,
}

#[derive(Default)]
struct Scope {
    parent: Option<u32>,
    root: u32,
    file: u32,
    local: u32,
    children: HashMap<Arc<str>, u32>,
    types: HashMap<Arc<str>, Id>,
    funcs: HashMap<Arc<str>, Vec<Id>>,
    consts: HashMap<Arc<str>, u32>,
}

/// One impl block: file, position.
type ImplId = (u32, u32);

#[derive(Default)]
pub(in super::super) struct Rust {
    pub(super) files: Vec<Arc<Decl>>,
    modules: Vec<Scope>,
    /// First module of each file.
    first: Vec<u32>,
    crates: HashMap<Arc<str>, u32>,
    funcs: HashMap<Id, u32>,
    types: HashMap<Id, u32>,
    impls: HashMap<Key, Vec<ImplId>>,
    /// Methods by impl or trait, then name.
    of_impl: HashMap<ImplId, HashMap<Arc<str>, Id>>,
    of_trait: HashMap<Id, HashMap<Arc<str>, Id>>,
    /// The trait of this project an impl is for.
    trait_of: HashMap<ImplId, Id>,
    impls_of: HashMap<Id, Vec<ImplId>>,
    aliases: HashMap<Arc<str>, BTreeSet<Arc<str>>>,
    /// File, position.
    macros: HashMap<Arc<str>, Vec<(u32, u32)>>,
    /// Modules that take in the items of another file.
    included: HashMap<u32, Vec<u32>>,
}

/// `$crate` in the text of a macro, with the number of a module after it.
const HOME: &str = "__crate_";

#[derive(Clone, Debug)]
pub(super) enum Found {
    Module(u32),
    Type(Id),
    Funcs(Vec<Id>),
    /// File, position.
    Const(u32, u32),
    Variant(Id, usize),
    /// Something of a type: a function, or a constant.
    Member(Id, Arc<str>),
    /// Of a library: what holds it, and its name.
    Outside(Option<Arc<str>>, Arc<str>),
    Nothing,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Space {
    Type,
    Value,
}

/// Names that are being looked up, so that imports in a circle end, and how many were in all.
#[derive(Default)]
struct Seen {
    open: HashSet<(u32, Arc<str>, Space, bool)>,
    steps: usize,
}

/// Where a type is written: its module, type parameters and `Self`.
#[derive(Clone, Default)]
pub(super) struct Around {
    pub module: u32,
    pub names: Names,
    pub this: Option<Ty>,
    /// The trait of the impl around: its methods can be called without naming it.
    pub of: Option<Arc<str>>,
}

/// What a method call reaches.
pub(super) enum Method {
    /// The functions, and the type they were found on.
    Known(Vec<Id>, Ty),
    /// A library's method, with the type it was found on.
    Outside(Ty),
    /// Impls that only the form of the arguments tells apart: `From<&[u8]>` beside `From<Vec<u8>>`.
    Several(Vec<Id>, Ty),
    /// Several impls fit and the arguments do not tell them apart.
    Unknown,
}

impl Rust {
    pub(super) fn func(&self, id: Id) -> Option<&Func> {
        let at = *self.funcs.get(&id)?;
        self.files.get(id.0 as usize)?.funcs.get(at as usize)
    }

    pub(super) fn ty(&self, id: Id) -> Option<&Type> {
        let at = *self.types.get(&id)?;
        self.files.get(id.0 as usize)?.types.get(at as usize)
    }

    fn an_impl(&self, id: ImplId) -> Option<&Impl> {
        self.files.get(id.0 as usize)?.impls.get(id.1 as usize)
    }

    /// The definition of a macro as seen from a module, and what `$crate` is in it.
    pub(super) fn a_macro(&self, module: u32, name: &str) -> Option<(&str, String)> {
        let all = self.macros.get(name)?;
        let here = self.modules.get(module as usize)?;
        let root = |file: u32| {
            let first = self.first.get(file as usize);
            first
                .and_then(|m| self.modules.get(*m as usize))
                .map(|m| m.root)
        };
        let only = |fits: &dyn Fn(u32) -> bool| {
            let mut found = all.iter().filter(|m| fits(m.0));
            found.next().filter(|_| found.next().is_none())
        };
        let (file, at) = only(&|f| f == here.file)
            .or_else(|| only(&|f| root(f) == Some(here.root)))
            .or_else(|| only(&|_| true))?;
        let (_, text) = self.files.get(*file as usize)?.macros.get(*at as usize)?;
        Some((text, format!("{HOME}{}", root(*file)?)))
    }

    pub(super) fn module(&self, file: u32, local: u32) -> u32 {
        self.first.get(file as usize).map_or(0, |f| f + local)
    }

    fn look(
        &self,
        module: u32,
        name: &Arc<str>,
        space: Space,
        last: bool,
        seen: &mut Seen,
    ) -> Found {
        let step = (module, name.clone(), space, last);
        seen.steps += 1;
        if seen.steps > MAX_FOLLOWED || !seen.open.insert(step.clone()) {
            return Found::Nothing;
        }
        // `use crate::a::x` inside `a` passes by `a` again: only what is still open is a circle.
        let found = self.look_inside(module, name, space, last, seen);
        seen.open.remove(&step);
        found
    }

    fn look_inside(
        &self,
        module: u32,
        name: &Arc<str>,
        space: Space,
        last: bool,
        seen: &mut Seen,
    ) -> Found {
        let Some(own) = self.modules.get(module as usize) else {
            return Found::Nothing;
        };
        if last && space == Space::Value {
            if let Some(ids) = own.funcs.get(name) {
                return Found::Funcs(ids.clone());
            }
            if let Some(at) = own.consts.get(name) {
                return Found::Const(own.file, *at);
            }
        }
        let child = own.children.get(name).copied().map(Found::Module);
        let ty = own.types.get(name).copied().map(Found::Type);
        // `mod parse; use parse::parse;`: as a value the name is not the module.
        let value = last && space == Space::Value;
        let here = match (last, value) {
            (_, true) => ty,
            (true, _) => ty.or(child.clone()),
            _ => child.clone().or(ty),
        };
        if let Some(here) = here {
            return here;
        }
        let imports = &self.files[own.file as usize].modules[own.local as usize].imports;
        let wanted = if last { space } else { Space::Type };
        let mut outside = Found::Nothing;
        for import in imports.iter().filter(|i| i.name.as_ref() == Some(name)) {
            match self.follow(module, &import.path, wanted, seen) {
                Found::Nothing => {}
                found @ Found::Outside(..) => outside = found,
                found => return found,
            }
        }
        if !matches!(outside, Found::Nothing) {
            return outside;
        }
        for other in self.included.get(&module).into_iter().flatten() {
            let found = self.look(*other, name, space, last, seen);
            if !matches!(found, Found::Nothing) {
                return found;
            }
        }
        // `use shelf::Wood::*` does not say what `shelf` is; the same line in several functions is looked at once.
        let stars = imports.iter().filter(|i| i.name.is_none());
        let stars = stars.filter(|i| i.path.first() != Some(name));
        let mut passed: Vec<&[Arc<str>]> = Vec::new();
        for import in stars {
            if passed.contains(&&import.path[..]) {
                continue;
            }
            passed.push(&import.path);
            let found = match self.follow(module, &import.path, Space::Type, seen) {
                Found::Module(other) if other != module => {
                    self.look(other, name, space, last, seen)
                }
                Found::Type(id) => self.variant(id, name),
                _ => Found::Nothing,
            };
            if !matches!(found, Found::Nothing | Found::Outside(..)) {
                return found;
            }
        }
        if let Some(child) = child.filter(|_| value) {
            return child;
        }
        // What a block does not have is meant from around it.
        match own.parent.filter(|_| self.is_block(module)) {
            Some(around) => self.look(around, name, space, last, seen),
            None => Found::Nothing,
        }
    }

    fn is_block(&self, module: u32) -> bool {
        self.modules
            .get(module as usize)
            .is_some_and(|m| &*self.files[m.file as usize].modules[m.local as usize].name == BLOCK)
    }

    /// The module that is written as one: the nearest around a block.
    fn real_module(&self, mut module: u32) -> u32 {
        while self.is_block(module) {
            match self.modules[module as usize].parent {
                Some(around) => module = around,
                None => break,
            }
        }
        module
    }

    pub(super) fn variant(&self, id: Id, name: &str) -> Found {
        if let Some(Shape::Enum(all)) = self.ty(id).map(|t| &t.shape) {
            if let Some(at) = all.iter().position(|v| &*v.0 == name) {
                return Found::Variant(id, at);
            }
        }
        Found::Nothing
    }

    fn follow(&self, module: u32, path: &[Arc<str>], space: Space, seen: &mut Seen) -> Found {
        let Some(first) = path.first() else {
            return Found::Nothing;
        };
        let scope = self.modules.get(module as usize);
        let above = |module: u32| {
            let parent = self.modules.get(module as usize).and_then(|m| m.parent);
            parent.map_or(Found::Nothing, Found::Module)
        };
        let named = |name: &Arc<str>| {
            let own = self.crates.get(name).map(|c| Found::Module(*c));
            own.unwrap_or_else(|| Found::Outside(None, name.clone()))
        };
        let mut at = 1;
        let mut found = match &**first {
            "crate" => Found::Module(scope.map_or(0, |m| m.root)),
            "self" => Found::Module(self.real_module(module)),
            "super" => above(self.real_module(module)),
            "" => {
                at = 2;
                path.get(1).map_or(Found::Nothing, named)
            }
            home if home.starts_with(HOME) => {
                let root = home[HOME.len()..].parse().ok();
                root.map_or(Found::Nothing, Found::Module)
            }
            _ => match self.look(module, first, space, path.len() == 1, seen) {
                Found::Nothing => named(first),
                found => found,
            },
        };
        for (index, name) in path.iter().enumerate().skip(at) {
            let last = index + 1 == path.len();
            found = match found {
                Found::Module(here) if &**name == "super" => above(here),
                Found::Module(here) => self.look(here, name, space, last, seen),
                Found::Type(id) => self.of_type(id, name),
                Found::Outside(_, holder) => Found::Outside(Some(holder), name.clone()),
                _ => Found::Nothing,
            };
        }
        found
    }

    /// `Type::name`, also through `type Alias = Type`.
    fn of_type(&self, id: Id, name: &Arc<str>) -> Found {
        let found = self.variant(id, name);
        if !matches!(found, Found::Nothing) {
            return found;
        }
        let Some(ty) = self.ty(id) else {
            return Found::Nothing;
        };
        if !matches!(ty.shape, Shape::Alias(_)) {
            return Found::Member(id, name.clone());
        }
        let around = Around {
            module: self.home_module(id),
            ..Around::default()
        };
        let path = Written::Path(vec![ty.name.clone()], Vec::new());
        match self.resolve(&path, &around, 1) {
            Ty::Own(real, _) if real != id => match self.variant(real, name) {
                Found::Nothing => Found::Member(real, name.clone()),
                found => found,
            },
            Ty::Ext(real, _) => Found::Outside(Some(real), name.clone()),
            _ => Found::Nothing,
        }
    }

    fn home_module(&self, id: Id) -> u32 {
        self.ty(id).map_or(0, |t| self.module(id.0, t.module))
    }

    pub(super) fn find(&self, module: u32, path: &[Arc<str>], space: Space) -> Found {
        self.follow(module, path, space, &mut Seen::default())
    }

    /// Type parameters of which only the bounds are known.
    fn open(&self, generics: &Generics, around: &Around) -> Names {
        let mut inner = around.clone();
        for (name, _) in generics {
            let open = Ty::Param(name.clone(), Vec::new());
            inner.names.insert(name.clone(), open);
        }
        let mut out = Names::new();
        for (name, bounds) in generics {
            let bounds = bounds.iter().map(|b| self.resolve(b, &inner, 1));
            let bounds = bounds.filter(Ty::is_known).collect();
            out.insert(name.clone(), Ty::Param(name.clone(), bounds));
        }
        out
    }

    pub(super) fn resolve(&self, written: &Written, around: &Around, depth: u32) -> Ty {
        if depth > MAX_NESTED {
            return Ty::Unknown;
        }
        let next = |w: &Written| self.resolve(w, around, depth + 1);
        match written {
            Written::Path(path, args) => self.resolve_path(path, args, around, depth),
            Written::Tuple(all) => Ty::Tuple(all.iter().map(next).collect()),
            Written::Fn(params, result) => {
                Ty::Fn(params.iter().map(next).collect(), Box::new(next(result)))
            }
            Written::Traits(all) => {
                let mut all: Vec<Ty> = all.iter().map(next).filter(Ty::is_known).collect();
                if all.len() > 1 {
                    // These say nothing about methods.
                    let silent = |name: &str| {
                        matches!(name, "Send" | "Sync" | "Unpin" | "Sized" | "UnwindSafe")
                    };
                    all.retain(|t| !matches!(t, Ty::Ext(name, _) if silent(name)));
                }
                match all.len() {
                    1 => all.remove(0),
                    _ => Ty::Param(arc("impl"), all),
                }
            }
            Written::Assoc(this, of, name) => {
                let of = of.as_ref().map(|t| next(t));
                self.assoc(&next(this), of.as_ref(), name, depth + 1)
            }
            Written::Binding(..) | Written::Record(..) | Written::Unknown => Ty::Unknown,
        }
    }

    fn resolve_path(&self, path: &[Arc<str>], args: &[Written], around: &Around, depth: u32) -> Ty {
        let Some(first) = path.first() else {
            return Ty::Unknown;
        };
        let known = match &**first {
            "Self" => around.this.clone(),
            _ => around.names.get(first).cloned(),
        };
        if let Some(known) = known {
            return match &path[1..] {
                [] => known,
                [name] => self.assoc(&known, None, name, depth + 1),
                _ => Ty::Unknown,
            };
        }
        if path.len() == 1 && is_primitive(first) {
            return Ty::Ext(first.clone(), Vec::new());
        }
        let given = || -> Vec<Ty> {
            let all = args.iter().filter(|a| !matches!(a, Written::Binding(..)));
            all.map(|w| self.resolve(w, around, depth + 1)).collect()
        };
        let bound = |name: &str| {
            args.iter().find_map(|a| match a {
                Written::Binding(n, ty) if &**n == name => {
                    Some(self.resolve(ty, around, depth + 1))
                }
                _ => None,
            })
        };
        match self.find(around.module, path, Space::Type) {
            Found::Type(id) => {
                let Some(ty) = self.ty(id) else {
                    return Ty::Unknown;
                };
                let args = given();
                let Shape::Alias(real) = &ty.shape else {
                    return Ty::Own(id, args);
                };
                let mut args = args;
                let mut inner = Around {
                    module: self.home_module(id),
                    ..Around::default()
                };
                for left in ty.defaults.iter().skip(args.len()) {
                    inner.names = bind(&ty.generics, &args);
                    args.push(self.resolve(left, &inner, depth + 1));
                }
                inner.names = bind(&ty.generics, &args);
                self.resolve(real, &inner, depth + 1)
            }
            Found::Outside(_, name) => match &*name {
                "Iterator"
                | "IntoIterator"
                | "DoubleEndedIterator"
                | "ExactSizeIterator"
                | "Stream" => Ty::ext("Iterator", bound("Item").into_iter().collect()),
                "Future" => bound("Output").unwrap_or(Ty::Unknown),
                "Values" | "ValuesMut" | "IntoValues" => items(given().pop()),
                "Keys" | "IntoKeys" => items(given().into_iter().next()),
                "Iter" | "IterMut" | "IntoIter" | "Drain" => {
                    let mut all = given();
                    items(if all.len() > 1 {
                        Some(Ty::Tuple(all))
                    } else {
                        all.pop()
                    })
                }
                "Chars" => items(Some(ext("char"))),
                "CharIndices" => items(Some(Ty::Tuple(vec![ext("usize"), ext("char")]))),
                "Peekable" | "Skip" | "Take" | "Rev" | "Filter" | "Fuse" | "StepBy" | "Chain"
                | "Cloned" | "Copied" | "Cycle" | "SkipWhile" | "TakeWhile" | "Inspect" => {
                    items(given().first().map(|inner| self.item(inner)))
                }
                "Enumerate" => {
                    let inner = given().first().map(|inner| self.item(inner));
                    items(inner.map(|i| Ty::Tuple(vec![ext("usize"), i])))
                }
                "BoxFuture" | "LocalBoxFuture" => given().pop().unwrap_or(Ty::Unknown),
                _ => Ty::Ext(name, given()),
            },
            Found::Member(id, name) => self.assoc(&Ty::Own(id, Vec::new()), None, &name, depth + 1),
            _ => Ty::Unknown,
        }
    }

    /// `T::Name`: what an impl sets it to.
    pub(super) fn assoc(&self, this: &Ty, of: Option<&Ty>, name: &str, depth: u32) -> Ty {
        if depth > MAX_NESTED {
            return Ty::Unknown;
        }
        if name == "Item" {
            match this {
                Ty::Ext(own, args) if &**own == "Iterator" || is_range(own) => {
                    return args.first().cloned().unwrap_or(Ty::Unknown);
                }
                Ty::Param(_, bounds) => {
                    let mut items = bounds.iter().map(|b| self.assoc(b, None, name, depth + 1));
                    return items.find(Ty::is_known).unwrap_or(Ty::Unknown);
                }
                _ => {}
            }
        }
        for id in self.impls_for(this) {
            let Some(one) = self.an_impl(*id) else {
                continue;
            };
            let Some((_, ty)) = one.assoc.iter().find(|a| &*a.0 == name) else {
                continue;
            };
            let other = match of {
                Some(Ty::Own(wanted, _)) => self.trait_of.get(id) != Some(wanted),
                _ => false,
            };
            if !other {
                return self.resolve(ty, &self.around_impl(*id, Some(this)), depth + 1);
            }
        }
        Ty::Unknown
    }

    fn key(ty: &Ty) -> Option<Key> {
        Some(match ty {
            Ty::Own(id, _) => Key::Own(*id),
            Ty::Ext(name, _) => Key::Ext(name.clone()),
            Ty::Param(..) => Key::Any,
            Ty::Fn(..) => Key::Ext(arc("fn")),
            Ty::Tuple(_) => Key::Ext(arc("()")),
            Ty::Record(..) | Ty::Unknown => return None,
        })
    }

    fn impls_for(&self, ty: &Ty) -> &[ImplId] {
        let all = Self::key(ty).and_then(|k| self.impls.get(&k));
        all.map_or(&[], Vec::as_slice)
    }

    /// Where the parts of an impl are written, with its type parameters taken from the type it is used on.
    pub(super) fn around_impl(&self, id: ImplId, this: Option<&Ty>) -> Around {
        let Some(one) = self.an_impl(id) else {
            return Around::default();
        };
        let mut around = Around {
            module: self.module(id.0, one.module),
            ..Around::default()
        };
        around.names = self.open(&one.generics, &around);
        let own = self.resolve(&one.this, &around, 1);
        if let Some(this) = this {
            let mut found = Names::new();
            unify(&own, this, &mut found);
            around
                .names
                .extend(found.into_iter().filter(|(_, ty)| ty.is_known()));
            around.this = Some(this.clone());
        } else {
            around.this = Some(own);
        }
        around.of = one.of.as_ref().and_then(last_name);
        around
    }

    /// Where the signature of a function is written; `this` is what it is called on.
    pub(super) fn around(&self, id: Id, this: Option<&Ty>) -> Around {
        let Some(func) = self.func(id) else {
            return Around::default();
        };
        let mut around = match func.home {
            Home::Impl(at) => self.around_impl((id.0, at), this),
            Home::Trait(at) => {
                let own = (id.0, self.files[id.0 as usize].types[at as usize].def);
                let args = match this {
                    Some(Ty::Own(on, args)) if *on == own => args.as_slice(),
                    _ => &[],
                };
                let mut around = self.inside(own, args);
                if let Some(this) = this {
                    around.this = Some(this.clone());
                }
                around
            }
            Home::Module => Around {
                module: self.module(id.0, func.module),
                ..Around::default()
            },
        };
        let own = self.open(&func.generics, &around);
        around.names.extend(own);
        around
    }

    /// Methods of an own trait and those it builds on.
    pub(super) fn trait_method(&self, id: Id, name: &str, depth: u32) -> Option<Id> {
        if depth > 8 {
            return None;
        }
        if let Some(found) = self.of_trait.get(&id).and_then(|m| m.get(name)) {
            return Some(*found);
        }
        let Some(Shape::Trait(supers)) = self.ty(id).map(|t| &t.shape) else {
            return None;
        };
        let around = Around {
            module: self.home_module(id),
            ..Around::default()
        };
        supers
            .iter()
            .find_map(|s| match self.resolve(s, &around, 1) {
                Ty::Own(id, _) => self.trait_method(id, name, depth + 1),
                _ => None,
            })
    }

    pub(super) fn is_trait(&self, id: Id) -> bool {
        matches!(self.ty(id).map(|t| &t.shape), Some(Shape::Trait(_)))
    }

    /// A function of exactly this type, without looking through references and holders. With `of`, only of that trait.
    pub(super) fn on_type(
        &self,
        ty: &Ty,
        name: &str,
        args: &[Ty],
        of: Option<Id>,
        from: Option<&Around>,
    ) -> Option<Method> {
        let known = |found: Vec<Id>| Some(Method::Known(found, ty.clone()));
        let traits: &[Ty] = match ty {
            Ty::Record(..) | Ty::Unknown => return None,
            Ty::Own(..) => std::slice::from_ref(ty),
            Ty::Param(_, bounds) => bounds,
            _ => &[],
        };
        for bound in traits {
            if let Ty::Own(id, _) = bound {
                if self.is_trait(*id) {
                    if let Some(found) = self.trait_method(*id, name, 0) {
                        return known(vec![found]);
                    }
                }
            }
        }
        let mut impls = self.impls_for(ty);
        let same: Vec<ImplId>;
        if matches!(ty, Ty::Tuple(_)) {
            // `()` and `(A, B)` are kept together.
            let fits = |id: &&ImplId| {
                let of = self.around_impl(**id, None).this;
                of.is_none_or(|of| may_be(&of, ty))
            };
            same = impls.iter().filter(fits).copied().collect();
            impls = &same;
        }
        let (mut own, mut others) = (Vec::new(), Vec::new());
        for id in impls {
            if of.is_some() && self.trait_of.get(id) != of.as_ref() {
                continue;
            }
            let Some(found) = self.of_impl.get(id).and_then(|m| m.get(name)) else {
                continue;
            };
            let blanket = matches!(ty, Ty::Param(..));
            if blanket && !self.allows(*id, ty) {
                continue;
            }
            if self.an_impl(*id).is_some_and(|i| i.of.is_none()) {
                own.push(*found);
            } else {
                others.push(*found);
            }
        }
        let mut found = if own.is_empty() { others } else { own };
        // `From<&'static str>` beside `From<&&'static str>`: few values are behind two references.
        let twice = |f: &Id| self.func(*f).is_some_and(|f| f.twice);
        if found.len() > 1 && !found.iter().all(twice) {
            found.retain(|f| !twice(f));
        }
        if found.len() > 1 && !self.same_impl(&found) {
            if let Some(one) = from.and_then(|from| self.in_scope(&found, from)) {
                return known(vec![one]);
            }
            // `impl From<A>` beside `impl From<B>`, `impl Foo<A>` beside `impl Foo<B>`.
            found.retain(|f| self.fits(*f, ty, args));
            match found.len() {
                0 => return Some(Method::Unknown),
                1 => {}
                _ => return Some(Method::Several(found, ty.clone())),
            }
        }
        if let [only] = found.as_slice() {
            match self.takes(*only, ty, args) {
                Some(true) => {}
                Some(false) => return None,
                None => return Some(Method::Unknown),
            }
        }
        if !found.is_empty() {
            return known(found);
        }
        // What a trait does by itself, for types that implement it.
        let default = |id: &ImplId| {
            let of_trait = self.trait_of.get(id)?;
            let wanted = of.is_none_or(|o| o == *of_trait);
            let own = self.of_trait.get(of_trait).filter(|_| wanted)?;
            own.get(name).copied()
        };
        if let Some(found) = impls.iter().find_map(default) {
            return known(vec![found]);
        }
        for id in self.impls.get(&Key::Any).into_iter().flatten() {
            let found = self.of_impl.get(id).and_then(|m| m.get(name)).copied();
            let found = found.or_else(|| default(id));
            if let Some(found) = found.filter(|_| self.allows(*id, ty)) {
                return known(vec![found]);
            }
        }
        None
    }

    /// Can a blanket impl cover a type? Bounds on own traits are checked, those of libraries where that is possible.
    fn allows(&self, id: ImplId, ty: &Ty) -> bool {
        let Some(Ty::Param(_, bounds)) = self.around_impl(id, None).this else {
            return true;
        };
        bounds.iter().all(|bound| match (bound, ty) {
            (Ty::Own(wanted, _), Ty::Own(..) | Ty::Ext(..)) => self
                .impls_for(ty)
                .iter()
                .any(|i| self.trait_of.get(i) == Some(wanted)),
            (Ty::Own(wanted, _), Ty::Param(_, has)) => has
                .iter()
                .any(|h| matches!(h, Ty::Own(id, _) if id == wanted)),
            // Closures and functions only.
            (Ty::Fn(..), other) => matches!(other, Ty::Fn(..) | Ty::Param(..)),
            (Ty::Ext(wanted, _), Ty::Own(..)) => self.may_implement(ty, wanted),
            _ => true,
        })
    }

    /// Does an own type implement a library's trait? A derive could say so for some of them.
    fn may_implement(&self, ty: &Ty, name: &str) -> bool {
        let underived = [
            "Iterator", "Read", "Write", "BufRead", "Error", "Display", "Fn", "FnMut", "FnOnce",
        ];
        !underived.contains(&name)
            || self.impls_for(ty).iter().any(|i| {
                let of = self.an_impl(*i).and_then(|i| i.of.as_ref());
                of.and_then(last_name).as_deref() == Some(name)
            })
    }

    /// Of methods of several traits, the one whose trait can be used without naming it.
    fn in_scope(&self, found: &[Id], from: &Around) -> Option<Id> {
        let module = self.modules.get(from.module as usize)?;
        let imports = &self.files[module.file as usize].modules[module.local as usize].imports;
        let near = |id: &&Id| {
            let Some(Home::Impl(at)) = self.func(**id).map(|f| f.home) else {
                return false;
            };
            let of = self.an_impl((id.0, at)).and_then(|i| i.of.as_ref());
            of.and_then(last_name).is_some_and(|of| {
                from.of.as_ref() == Some(&of)
                    || module.types.contains_key(&of)
                    || imports.iter().any(|i| i.path.last() == Some(&of))
            })
        };
        let mut all = found.iter().filter(near);
        all.next().filter(|_| all.next().is_none()).copied()
    }

    /// The method of the impl that is for this trait of a library: `Trait::name(value)`.
    pub(super) fn of_library(&self, ty: &Ty, of: &str, name: &str) -> Option<Id> {
        let mut found = self.impls_for(ty).iter().filter_map(|id| {
            let one = self.an_impl(*id)?.of.as_ref().and_then(last_name)?;
            let method = self.of_impl.get(id)?.get(name).copied();
            method.filter(|_| &*one == of)
        });
        found.next().filter(|_| found.next().is_none())
    }

    /// What the type around a method is written as.
    pub(super) fn form_of_self(&self, id: Id) -> Option<Form> {
        match self.func(id)?.home {
            Home::Impl(at) => self.an_impl((id.0, at)).map(|i| i.form),
            _ => None,
        }
    }

    /// Of the same method for `Tape`, `&Tape` and `&mut Tape`, the one that a value written this way reaches first.
    pub(super) fn reached(&self, found: Vec<Id>, value: Form) -> Vec<Id> {
        let steps = |id: &Id| match self.func(*id).map(|f| f.home) {
            Some(Home::Impl(at)) => {
                let form = self.an_impl((id.0, at)).map(|i| i.form);
                form.map_or(u8::MAX, |form| form.steps_from(value))
            }
            _ => u8::MAX,
        };
        let least = found.iter().map(steps).min();
        let near = found.iter().copied();
        near.filter(|id| Some(steps(id)) == least).collect()
    }

    /// The same method under different `#[cfg]`s.
    fn same_impl(&self, found: &[Id]) -> bool {
        let shape = |id: &Id| {
            let func = self.func(*id)?;
            let Home::Impl(at) = func.home else {
                return None;
            };
            let one = self.an_impl((id.0, at))?;
            // A type implements a trait without arguments once.
            let once = matches!(&one.of, Some(Written::Path(_, args)) if args.is_empty())
                && !matches!(&one.this, Written::Path(_, args) if !args.is_empty());
            let trait_of = one.of.as_ref().and_then(last_name);
            Some((
                &one.this,
                trait_of,
                (!once).then_some((&one.of, &func.params, func.first)),
            ))
        };
        found.windows(2).all(|w| shape(&w[0]) == shape(&w[1]))
    }

    /// `impl From<A> for T` says nothing about `T::from(b)`: a library, or a macro, can have written that one.
    /// `None` where the types of the arguments are needed to tell.
    fn takes(&self, id: Id, this: &Ty, args: &[Ty]) -> Option<bool> {
        let Some((func, Home::Impl(at))) = self.func(id).map(|f| (f, f.home)) else {
            return Some(true);
        };
        let of = self.an_impl((id.0, at)).and_then(|i| i.of.as_ref());
        let many = matches!(of, Some(Written::Path(_, args)) if !args.is_empty());
        if !many || func.params.is_empty() || self.trait_of.contains_key(&(id.0, at)) {
            return Some(true);
        }
        if args.is_empty() {
            return None;
        }
        let around = self.around(id, None);
        let skip = usize::from(func.has_self && args.len() > func.params.len());
        let args = args.get(skip..).unwrap_or(args);
        let mut both = func.params.iter().zip(args);
        let own = matches!(this, Ty::Own(..));
        both.all(|(wanted, given)| match self.resolve(wanted, &around, 0) {
            Ty::Unknown | Ty::Param(..) => true,
            // Of a type of this project most impls are in sight.
            _ if !given.is_known() => own,
            wanted => !clash(&wanted, given),
        })
        .then_some(true)
        .or(if own { None } else { Some(false) })
    }

    fn fits(&self, id: Id, this: &Ty, args: &[Ty]) -> bool {
        let Some(func) = self.func(id) else {
            return false;
        };
        let around = self.around(id, None);
        if let (Some(Ty::Own(_, wanted)), Ty::Own(_, given)) = (&around.this, this) {
            if wanted.iter().zip(given).any(|(w, g)| !may_be(w, g)) {
                return false;
            }
        }
        let skip = usize::from(func.has_self && args.len() > func.params.len());
        let args = args.get(skip..).unwrap_or(args);
        func.params.iter().zip(args).all(|(wanted, given)| {
            given.is_known() && may_be(&self.resolve(wanted, &around, 0), given)
        })
    }

    /// What a type gives access to: `Box<T>` to `T`, an own type through its `Deref`.
    pub(super) fn deref(&self, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Ext(name, args) if is_holder(name) => args.first().cloned(),
            Ty::Ext(name, _) => match &**name {
                "String" => Some(ext("str")),
                "PathBuf" => Some(ext("Path")),
                "OsString" => Some(ext("OsStr")),
                "Utf8PathBuf" => Some(ext("Utf8Path")),
                _ => None,
            },
            Ty::Own(..) => {
                let target = self.assoc(ty, None, "Target", 0);
                target.is_known().then_some(target)
            }
            _ => None,
        }
    }

    /// What `value.await` gives where the type says so itself. An `async fn` is taken for what it makes.
    pub(super) fn awaited(&self, ty: Ty) -> Ty {
        let future = self.impls_for(&ty).iter().find_map(|id| {
            let one = self.an_impl(*id)?;
            let of = one.of.as_ref().and_then(last_name)?;
            let output = one.assoc.iter().find(|a| &*a.0 == "Output")?;
            matches!(&*of, "Future" | "IntoFuture").then_some((id, &output.1))
        });
        match future {
            Some((id, output)) => self.resolve(output, &self.around_impl(*id, Some(&ty)), 1),
            None => ty,
        }
    }

    /// Tries a type and everything it gives access to.
    pub(super) fn through<T>(&self, ty: &Ty, mut find: impl FnMut(&Ty) -> Option<T>) -> Option<T> {
        let mut ty = ty.clone();
        for _ in 0..MAX_THROUGH {
            if let Some(found) = find(&ty) {
                return Some(found);
            }
            ty = self.deref(&ty)?;
        }
        None
    }

    pub(super) fn method(&self, ty: &Ty, name: &str, args: &[Ty], from: &Around) -> Method {
        let found = self.through(ty, |ty| {
            if !ty.is_known() {
                return Some(Method::Unknown);
            }
            if matches!(ty, Ty::Ext(of, _) if super::library::has_itself(of, name)) {
                return Some(Method::Outside(ty.clone()));
            }
            // A holder's own methods come before those of what it holds.
            let own = matches!(
                name,
                "clone" | "as_ref" | "as_mut" | "borrow" | "borrow_mut"
            );
            self.on_type(ty, name, args, None, Some(from))
                .or_else(|| (own || self.deref(ty).is_none()).then(|| Method::Outside(ty.clone())))
        });
        found.unwrap_or(Method::Unknown)
    }

    /// The type of a field, with the holders around it looked through.
    pub(super) fn field(&self, ty: &Ty, name: &str) -> Ty {
        let found = self.through(ty, |ty| match ty {
            Ty::Tuple(all) => {
                let at = name.parse::<usize>().ok();
                Some(at.and_then(|i| all.get(i)).cloned().unwrap_or(Ty::Unknown))
            }
            Ty::Own(id, args) => {
                let Shape::Struct(all) = &self.ty(*id)?.shape else {
                    return None;
                };
                let (_, written) = all.iter().find(|f| &*f.0 == name)?;
                Some(self.resolve(written, &self.inside(*id, args), 0))
            }
            _ => None,
        });
        found.unwrap_or(Ty::Unknown)
    }

    /// Where the parts of a type are written.
    pub(super) fn inside(&self, id: Id, args: &[Ty]) -> Around {
        let mut around = Around {
            module: self.home_module(id),
            names: Names::new(),
            this: Some(Ty::Own(id, args.to_vec())),
            of: None,
        };
        if let Some(ty) = self.ty(id) {
            // Without arguments the bounds are what is known.
            around.names = self.open(&ty.generics, &around);
            for ((name, _), given) in ty.generics.iter().zip(args) {
                if given.is_known() {
                    around.names.insert(name.clone(), given.clone());
                }
            }
        }
        around
    }

    /// What going over a value yields.
    pub(super) fn item(&self, ty: &Ty) -> Ty {
        let found = self.through(ty, |ty| match ty {
            Ty::Ext(name, _) if is_map(name) => Some(Ty::Tuple(vec![ty.arg(0), ty.arg(1)])),
            Ty::Ext(name, _)
                if is_list(name) || is_range(name) || matches!(&**name, "Iterator" | "Option") =>
            {
                Some(ty.arg(0))
            }
            Ty::Param(_, bounds) => {
                let mut items = bounds.iter().map(|b| self.item(b));
                Some(items.find(Ty::is_known).unwrap_or(Ty::Unknown))
            }
            Ty::Own(..) => Some(self.assoc(ty, None, "Item", 0)).filter(Ty::is_known),
            _ => None,
        });
        found.unwrap_or(Ty::Unknown)
    }
}

fn items(item: Option<Ty>) -> Ty {
    Ty::ext("Iterator", item.into_iter().collect())
}

fn bind(generics: &Generics, args: &[Ty]) -> Names {
    let names = generics.iter().map(|g| g.0.clone());
    names
        .zip(args.iter().cloned().chain(std::iter::repeat(Ty::Unknown)))
        .collect()
}

fn may_be(wanted: &Ty, given: &Ty) -> bool {
    match (wanted, given) {
        (Ty::Own(a, _), Ty::Own(b, _)) => a == b,
        (Ty::Ext(a, _), Ty::Ext(b, _)) => a == b,
        (Ty::Tuple(a), Ty::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| may_be(a, b))
        }
        (Ty::Own(..) | Ty::Tuple(_), Ty::Ext(..))
        | (Ty::Ext(..) | Ty::Tuple(_), Ty::Own(..))
        | (Ty::Own(..) | Ty::Ext(..), Ty::Tuple(_)) => false,
        _ => true,
    }
}

/// Are these surely different types? Numbers, texts and what looks through to something else are not told apart.
fn clash(wanted: &Ty, given: &Ty) -> bool {
    let loose = |ty: &Ty| {
        matches!(ty, Ty::Ext(name, _) if is_primitive(name) || is_holder(name)
            || matches!(&**name, "String" | "Path" | "PathBuf" | "OsStr" | "OsString"))
    };
    !may_be(wanted, given) && !(loose(wanted) && loose(given))
}

impl Index for Rust {
    type Decl = Decl;

    fn read(_path: &str, source: &str) -> (Decl, Vec<DefInfo>, Vec<Span>) {
        let mut reader = Reader::new(source);
        if let Some(tree) = tree(source) {
            reader.items(tree.root_node(), false);
        }
        (reader.decl, reader.infos, reader.spans)
    }

    fn link(files: &[Arc<Decl>], paths: &[String], manifests: &BTreeMap<String, String>) -> Self {
        let mut rust = Rust {
            files: files.to_vec(),
            ..Rust::default()
        };
        for (file, decl) in files.iter().enumerate() {
            rust.take_in(file as u32, decl);
        }
        rust.hang(paths);
        rust.name_crates(paths, manifests);
        for (file, decl) in files.iter().enumerate() {
            for (at, one) in decl.impls.iter().enumerate() {
                let id = (file as u32, at as u32);
                let mut around = Around {
                    module: rust.module(file as u32, one.module),
                    ..Around::default()
                };
                around.names = rust.open(&one.generics, &around);
                let of = one.of.as_ref().map(|t| rust.resolve(t, &around, 0));
                if let Some(Ty::Own(of, _)) = of {
                    rust.trait_of.insert(id, of);
                    rust.impls_of.entry(of).or_default().push(id);
                }
                if let Some(key) = Self::key(&rust.resolve(&one.this, &around, 0)) {
                    rust.impls.entry(key).or_default().push(id);
                }
            }
        }
        rust
    }

    fn sites(&self, file: u32, source: &str) -> Vec<Site> {
        let Some(plain) = tree(source) else {
            return Vec::new();
        };
        // Definitions are numbered from the text as it is on disk; blanking keeps every place where it was.
        let mut reader = Reader::new(source);
        reader.items(plain.root_node(), false);
        let opened = macros::open(source, plain.root_node());
        let opened = opened.and_then(|(body, names)| {
            let tree = tree(&body)?;
            Some((body, names, tree))
        });
        match &opened {
            Some((body, names, tree)) => {
                Walk::new(self, file, (source, body), names.clone(), reader).run(tree.root_node())
            }
            None => Walk::new(self, file, (source, source), HashSet::new(), reader)
                .run(plain.root_node()),
        }
    }

    fn replaces(&self, id: Id) -> Vec<Id> {
        let method = || {
            let func = self.func(id)?;
            let Home::Impl(at) = func.home else {
                return None;
            };
            let of = self.trait_of.get(&(id.0, at))?;
            self.of_trait.get(of)?.get(&func.name).copied()
        };
        method().into_iter().collect()
    }

    fn replaced_by(&self, id: Id) -> Vec<Id> {
        let Some((func, Home::Trait(at))) = self.func(id).map(|f| (f, f.home)) else {
            return Vec::new();
        };
        let of = (id.0, self.files[id.0 as usize].types[at as usize].def);
        let impls = self.impls_of.get(&of).into_iter().flatten();
        impls
            .filter_map(|i| self.of_impl.get(i)?.get(&func.name).copied())
            .collect()
    }

    fn implementors(&self, id: Id) -> Vec<Id> {
        let impls = self.impls_of.get(&id).into_iter().flatten();
        let types = impls.filter_map(|i| match self.around_impl(*i, None).this {
            Some(Ty::Own(id, _)) => Some(id),
            _ => None,
        });
        let types: BTreeSet<Id> = types.collect();
        types.into_iter().collect()
    }

    fn called(&self, id: Id) -> Vec<Arc<str>> {
        let Some((func, Home::Impl(at))) = self.func(id).map(|f| (f, f.home)) else {
            return Vec::new();
        };
        let of = self.an_impl((id.0, at)).and_then(|i| i.of.as_ref());
        let written = match (of.and_then(last_name).as_deref(), &*func.name) {
            (Some("From"), "from") => "into",
            (Some("Display"), "fmt") => "to_string",
            (Some("FromStr"), "from_str") => "parse",
            _ => return Vec::new(),
        };
        vec![arc(written)]
    }

    fn aliases(&self, name: &str) -> Vec<Arc<str>> {
        let all = self.aliases.get(name).into_iter().flatten();
        all.cloned().collect()
    }
}

/// Follows a relative path from a folder.
fn joined(dir: &str, rest: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in rest.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn numbers(paths: &[String]) -> HashMap<&str, usize> {
    let numbered = paths.iter().enumerate();
    numbered.map(|(n, p)| (p.as_str(), n)).collect()
}

impl Rust {
    fn take_in(&mut self, file: u32, decl: &Decl) {
        let first = self.modules.len() as u32;
        self.first.push(first);
        for (local, module) in decl.modules.iter().enumerate() {
            self.modules.push(Scope {
                parent: module.parent.map(|p| first + p),
                file,
                local: local as u32,
                ..Scope::default()
            });
            if let Some(parent) = module.parent {
                let children = &mut self.modules[(first + parent) as usize].children;
                let own = first + local as u32;
                children.entry(module.name.clone()).or_insert(own);
            }
            for import in &module.imports {
                if let (Some(name), Some(last)) = (&import.name, import.path.last()) {
                    if name != last && &**name != "_" {
                        let names = self.aliases.entry(last.clone()).or_default();
                        names.insert(name.clone());
                    }
                }
            }
        }
        for (at, func) in decl.funcs.iter().enumerate() {
            let id = (file, func.def);
            self.funcs.insert(id, at as u32);
            let methods = match func.home {
                Home::Module => {
                    if !func.inner {
                        let funcs = &mut self.modules[(first + func.module) as usize].funcs;
                        funcs.entry(func.name.clone()).or_default().push(id);
                    }
                    continue;
                }
                Home::Impl(at) => self.of_impl.entry((file, at)).or_default(),
                Home::Trait(at) => {
                    let of = (file, decl.types[at as usize].def);
                    self.of_trait.entry(of).or_default()
                }
            };
            methods.entry(func.name.clone()).or_insert(id);
        }
        for (at, ty) in decl.types.iter().enumerate() {
            let id = (file, ty.def);
            self.types.insert(id, at as u32);
            let types = &mut self.modules[(first + ty.module) as usize].types;
            types.entry(ty.name.clone()).or_insert(id);
        }
        for (at, (name, _)) in decl.macros.iter().enumerate() {
            let all = self.macros.entry(name.clone()).or_default();
            all.push((file, at as u32));
        }
        for (at, (module, name, _)) in decl.consts.iter().enumerate() {
            let consts = &mut self.modules[(first + module) as usize].consts;
            consts.entry(name.clone()).or_insert(at as u32);
        }
    }

    /// Hangs the files under the modules that name them with `mod name;`.
    fn hang(&mut self, paths: &[String]) {
        let numbers = numbers(paths);
        let files = self.files.clone();
        for (file, decl) in files.iter().enumerate() {
            let dir = folder(&paths[file]);
            let stem = paths[file].rsplit('/').next().unwrap_or_default();
            let stem = stem.strip_suffix(".rs").unwrap_or(stem);
            for (module, path) in &decl.includes {
                if let Some(found) = numbers.get(joined(dir, path).as_str()) {
                    let own = self.included.entry(self.first[file] + module).or_default();
                    own.push(self.first[*found]);
                }
            }
            for (local, module) in decl.modules.iter().enumerate() {
                // Modules written out inside the file are folders below it.
                let mut inside = Vec::new();
                let mut at = local;
                while let Some(parent) = decl.modules[at].parent {
                    inside.push(&*decl.modules[at].name);
                    at = parent as usize;
                }
                inside.reverse();
                let inside = inside.join("/");
                let flat = joined(dir, &inside);
                for (name, given) in &module.files {
                    let mut tries = Vec::new();
                    // `mod r#match;` is in `match.rs`.
                    let plain = name.strip_prefix("r#").unwrap_or(name);
                    if let Some(given) = given {
                        tries.push(joined(&flat, given));
                        tries.push(joined(dir, given));
                    } else {
                        let own = joined(&joined(dir, stem), &inside);
                        // The root of a crate can have any name, so both places are looked at.
                        let order = if matches!(stem, "mod" | "lib" | "main") {
                            [&flat, &own]
                        } else {
                            [&own, &flat]
                        };
                        for base in order {
                            tries.push(joined(base, &format!("{plain}.rs")));
                            tries.push(joined(base, &format!("{plain}/mod.rs")));
                        }
                    }
                    let found = tries.iter().find_map(|t| numbers.get(t.as_str()));
                    let Some(found) = found.filter(|f| **f != file) else {
                        continue;
                    };
                    let parent = self.first[file] + local as u32;
                    let child = self.first[*found];
                    self.modules[child as usize].parent.get_or_insert(parent);
                    let children = &mut self.modules[parent as usize].children;
                    children.entry(name.clone()).or_insert(child);
                }
            }
        }
        for at in 0..self.modules.len() {
            let (mut root, mut steps) = (at, 0);
            while let Some(parent) = self.modules[root].parent {
                root = parent as usize;
                steps += 1;
                if steps > 100 {
                    // Two files that name each other: neither is a crate.
                    root = at;
                    break;
                }
            }
            self.modules[at].root = root as u32;
        }
    }

    /// Finds the library of each package, and the names it is used by.
    fn name_crates(&mut self, paths: &[String], manifests: &BTreeMap<String, String>) {
        let numbers = numbers(paths);
        let word = |w: &str| arc(&w.replace('-', "_"));
        let mut renamed: Vec<(Arc<str>, Arc<str>)> = Vec::new();
        for (path, body) in manifests.iter().filter(|(p, _)| p.ends_with("Cargo.toml")) {
            let (mut section, mut package, mut lib, mut root) = ("", None, None, None);
            for line in body.lines().map(str::trim) {
                if line.starts_with('[') {
                    section = line;
                    continue;
                }
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let quoted = value.split('"').nth(1);
                match (section, key.trim()) {
                    ("[package]", "name") => package = quoted,
                    ("[lib]", "name") => lib = quoted,
                    ("[lib]", "path") => root = quoted,
                    (section, alias) if section.contains("dependencies") => {
                        // `alias = { package = "real" }`
                        let real = value.split_once("package").map(|(_, rest)| rest);
                        let real = real.filter(|r| r.trim_start().starts_with('='));
                        if let Some(real) = real.and_then(|r| r.split('"').nth(1)) {
                            renamed.push((word(alias), word(real)));
                        }
                    }
                    _ => {}
                }
            }
            let Some(name) = lib.or(package) else {
                continue;
            };
            let file = joined(folder(path), root.unwrap_or("src/lib.rs"));
            if let Some(file) = numbers.get(file.as_str()) {
                self.crates.insert(word(name), self.first[*file]);
            }
        }
        for (alias, real) in renamed {
            if let Some(module) = self.crates.get(&real).copied() {
                self.crates.entry(alias).or_insert(module);
            }
        }
    }
}

/// Kept here so that the walk needs nothing of the shared module but these.
pub(super) fn site(
    node: tree_sitter::Node,
    from: Option<u32>,
    name: &str,
    to: Vec<Id>,
    bound: Bound,
    kind: super::super::Use,
) -> Site {
    Site {
        line: super::super::line(node),
        from,
        name: arc(name),
        to,
        bound,
        kind,
    }
}

pub(super) fn word<'a>(node: tree_sitter::Node, source: &'a str) -> &'a str {
    text(node, source)
}
