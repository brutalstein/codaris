//! PHP: classes, interfaces, traits, enums and functions by namespace and import; types from declarations, from the
//! comments above them, and from what is put into a variable.
//!
//! PHP has no overloads, so a class has one method of a name: its own, one of a trait it uses, or an inherited one.
//! Where a value can be of several classes, a call reaches the method of each.

mod doc;
mod read;
#[cfg(test)]
mod tests;
mod walk;

use super::{arc, kids, parse, Bound, DefInfo, Id, Index, Site, Span};
use doc::Said;
use read::{low, Func, Kind, Reader, Scope, Type};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

pub(super) use read::Decl;

thread_local! {
    static PARSER: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
}

fn tree(source: &str) -> Option<tree_sitter::Tree> {
    parse(&PARSER, tree_sitter_php::LANGUAGE_PHP.into(), source)
}

/// Types followed upwards from one.
const MAX_ABOVE: usize = 64;

/// What a value is.
#[derive(Clone, Debug, PartialEq)]
enum Ty {
    Unknown,
    /// Nothing with methods.
    Plain,
    Own(Id, Vec<Ty>),
    /// A class of a library, by its last name.
    Outside(Arc<str>, Vec<Ty>),
    List(Box<Ty>),
    Any(Vec<Ty>),
    /// The name of a class: `Order::class`.
    Class(Box<Ty>),
    /// Something to call, by what it hands back.
    Fn(Box<Ty>),
}

/// What templates stand for.
type Names = HashMap<Arc<str>, Ty>;

fn join(all: impl IntoIterator<Item = Ty>) -> Ty {
    let mut out: Vec<Ty> = Vec::new();
    for ty in all {
        let parts = match ty {
            Ty::Any(parts) => parts,
            Ty::Unknown => return Ty::Unknown,
            ty => vec![ty],
        };
        for part in parts {
            if part != Ty::Plain && !out.contains(&part) && out.len() < 12 {
                out.push(part);
            }
        }
    }
    match out.len() {
        0 => Ty::Plain,
        1 => out.swap_remove(0),
        _ => Ty::Any(out),
    }
}

/// Says nothing that a call could be followed by.
fn vague(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown => true,
        Ty::List(item) => **item == Ty::Unknown,
        _ => false,
    }
}

/// Where a type is written, and what stands for `self`, `static` and the templates there.
#[derive(Clone, Copy)]
struct Place<'a> {
    file: u32,
    scope: u32,
    own: Option<Id>,
    late: &'a Ty,
    names: &'a Names,
}

/// What a method call on a value reaches.
#[derive(Default)]
struct Reached {
    to: Vec<Id>,
    /// Each with the type it was found on.
    on: Vec<Ty>,
    outside: bool,
    unknown: bool,
}

impl Reached {
    fn bound(&self) -> Bound {
        if !self.to.is_empty() {
            Bound::Known
        } else if self.outside && !self.unknown {
            Bound::External
        } else {
            Bound::Unknown
        }
    }
}

#[derive(Default)]
pub(super) struct Php {
    files: Vec<Arc<Decl>>,
    paths: Vec<String>,
    /// By whole name in lower case. A name can be there twice: in tests, or one for each version of PHP.
    types: HashMap<Arc<str>, Vec<Id>>,
    funcs: HashMap<Arc<str>, Vec<Id>>,
    /// Position of a definition among the types or functions of its file.
    type_at: HashMap<Id, u32>,
    func_at: HashMap<Id, u32>,
    /// Last names, to tell a library's from one that was not found.
    known: HashSet<Arc<str>>,
    known_funcs: HashSet<Arc<str>>,
    /// All methods a type has, inherited ones too.
    methods: HashMap<Id, Arc<HashMap<Arc<str>, Id>>>,
    /// Types that a library's class or something not found stands above.
    open: HashSet<Id>,
    above: HashMap<Id, Vec<Id>>,
    below: HashMap<Id, Vec<Id>>,
    replaces: HashMap<Id, Vec<Id>>,
    replaced: HashMap<Id, Vec<Id>>,
}

impl Php {
    fn ty(&self, id: Id) -> Option<&Type> {
        let at = *self.type_at.get(&id)?;
        self.files.get(id.0 as usize)?.types.get(at as usize)
    }

    fn func(&self, id: Id) -> Option<&Func> {
        let at = *self.func_at.get(&id)?;
        self.files.get(id.0 as usize)?.funcs.get(at as usize)
    }

    /// The type a method is written in.
    fn holder(&self, id: Id) -> Option<Id> {
        let owner = self.func(id)?.owner?;
        let ty = self.files.get(id.0 as usize)?.types.get(owner as usize)?;
        Some((id.0, ty.def))
    }

    fn scope(&self, file: u32, scope: u32) -> Option<&Scope> {
        self.files.get(file as usize)?.scopes.get(scope as usize)
    }

    /// Of several with one name, the one written nearest.
    fn nearest(&self, all: &[Id], file: u32) -> Option<Id> {
        if let [one] = all {
            return Some(*one);
        }
        let from = self.paths.get(file as usize).map_or("", String::as_str);
        let shared = |id: &Id| {
            let other = self.paths.get(id.0 as usize).map_or("", String::as_str);
            let same = from
                .split('/')
                .zip(other.split('/'))
                .take_while(|(a, b)| a == b);
            (id.0 == file, same.count(), std::cmp::Reverse(*id))
        };
        all.iter().max_by_key(|id| shared(id)).copied()
    }

    /// The whole name in lower case that a name stands for where it is written.
    fn whole(&self, name: &str, file: u32, scope: u32) -> Arc<str> {
        let name = low(name);
        if let Some(whole) = name.strip_prefix('\\') {
            return arc(whole);
        }
        let Some(scope) = self.scope(file, scope) else {
            return name;
        };
        let under = |rest: &str| match scope.space.is_empty() {
            true => arc(rest),
            false => arc(&format!("{}\\{rest}", scope.space)),
        };
        if let Some(rest) = name.strip_prefix("namespace\\") {
            return under(rest);
        }
        let (first, rest) = name.split_once('\\').unwrap_or((&name, ""));
        match (scope.types.get(first), rest) {
            (Some(path), "") => path.clone(),
            (Some(path), rest) => arc(&format!("{path}\\{rest}")),
            (None, _) => under(&name),
        }
    }

    fn class(&self, name: &str, file: u32, scope: u32) -> Ty {
        let whole = self.whole(name, file, scope);
        if let Some(id) = self
            .types
            .get(&whole)
            .and_then(|all| self.nearest(all, file))
        {
            return Ty::Own(id, Vec::new());
        }
        let last = arc(whole.rsplit('\\').next().unwrap_or(&whole));
        // The name of a class of the project that is not in reach here is a riddle, not a library's.
        let imported = whole.contains('\\');
        match self.known.contains(&last) && !imported {
            true => Ty::Unknown,
            false => Ty::Outside(last, Vec::new()),
        }
    }

    fn mean(&self, said: &Said, place: Place, depth: u32) -> Ty {
        if depth > 12 {
            return Ty::Unknown;
        }
        let one = |said: &Said| self.mean(said, place, depth + 1);
        match said {
            Said::Nothing => Ty::Unknown,
            Said::Plain => Ty::Plain,
            Said::Name(name, args) => {
                if let Some(known) = place.names.get(name) {
                    return known.clone();
                }
                let args = || args.iter().map(one).collect();
                match self.class(name, place.file, place.scope) {
                    Ty::Own(id, _) => Ty::Own(id, args()),
                    Ty::Outside(name, _) => Ty::Outside(name, args()),
                    ty => ty,
                }
            }
            Said::Own => place
                .own
                .map_or(Ty::Unknown, |id| self.itself(id, place.names)),
            Said::Late => place.late.clone(),
            Said::Parent => place.own.map_or(Ty::Unknown, |id| self.parent(id)),
            Said::List(item) => Ty::List(Box::new(one(item))),
            Said::Any(all) => {
                // One part that is not known leaves the others: a comment names what can be called.
                let all = all.iter().map(one).filter(|t| *t != Ty::Unknown);
                match join(all) {
                    Ty::Plain => Ty::Unknown,
                    ty => ty,
                }
            }
            Said::ClassOf(of) => Ty::Class(Box::new(one(of))),
            Said::Fn(_, gives) => Ty::Fn(Box::new(one(gives))),
            Said::Property(name) => self.property(place.late, name, depth + 1),
            Said::Told(declared, told) => {
                let (declared, told) = (one(declared), one(told));
                match self.narrows(&told, &declared) {
                    true => told,
                    false => declared,
                }
            }
        }
    }

    /// Whether every value of the first type is one of the second, as far as can be seen.
    fn narrows(&self, ty: &Ty, wide: &Ty) -> bool {
        match (ty, wide) {
            (Ty::Unknown, _) => false,
            (_, Ty::Unknown | Ty::Outside(..)) => true,
            (Ty::Any(all), _) => all.iter().any(|t| self.narrows(t, wide)),
            (_, Ty::Any(all)) => all.iter().any(|t| self.narrows(ty, t)),
            (Ty::Own(id, _), Ty::Own(above, _)) => id == above || self.under(*id, *above),
            (Ty::List(item), Ty::List(wide)) => **wide == Ty::Unknown || self.narrows(item, wide),
            (Ty::Class(_), Ty::Plain) => true,
            (one, other) => std::mem::discriminant(one) == std::mem::discriminant(other),
        }
    }

    fn under(&self, id: Id, above: Id) -> bool {
        let mut queue = vec![id];
        let mut seen = HashSet::new();
        while let Some(at) = queue.pop() {
            for next in self.above.get(&at).into_iter().flatten() {
                if *next == above {
                    return true;
                }
                if seen.insert(*next) && seen.len() < MAX_ABOVE {
                    queue.push(*next);
                }
            }
        }
        false
    }

    fn itself(&self, id: Id, names: &Names) -> Ty {
        let own = self.ty(id).map(|t| &t.templates[..]).unwrap_or_default();
        let args = own
            .iter()
            .map(|(name, _)| names.get(name).cloned().unwrap_or(Ty::Unknown));
        Ty::Own(id, args.collect())
    }

    /// Templates of a class with what a value of it says about them.
    fn given(&self, id: Id, args: &[Ty]) -> Names {
        let Some(ty) = self.ty(id) else {
            return Names::new();
        };
        let none = Names::new();
        let place = Place {
            file: id.0,
            scope: ty.scope,
            own: Some(id),
            late: &Ty::Unknown,
            names: &none,
        };
        let each = ty.templates.iter().enumerate().map(|(at, (name, bound))| {
            let given = args.get(at).filter(|t| **t != Ty::Unknown).cloned();
            (
                name.clone(),
                given.unwrap_or_else(|| self.mean(bound, place, 8)),
            )
        });
        each.collect()
    }

    fn parent(&self, id: Id) -> Ty {
        let Some(ty) = self.ty(id).filter(|t| t.kind == Kind::Class) else {
            return Ty::Unknown;
        };
        let names = self.given(id, &[]);
        let place = Place {
            file: id.0,
            scope: ty.scope,
            own: Some(id),
            late: &Ty::Unknown,
            names: &names,
        };
        let first = ty
            .above
            .first()
            .map_or(Ty::Unknown, |said| self.mean(said, place, 0));
        match &first {
            // `class A implements B` extends nothing.
            Ty::Own(parent, _) if self.ty(*parent).is_some_and(|t| t.kind == Kind::Interface) => {
                Ty::Unknown
            }
            _ => first,
        }
    }

    /// What the templates of `holder` stand for in a value of a type below it.
    fn names_at(&self, id: Id, args: &[Ty], holder: Id, depth: u32) -> Option<Names> {
        let names = self.given(id, args);
        if id == holder {
            return Some(names);
        }
        if depth > 12 {
            return None;
        }
        let ty = self.ty(id)?;
        let place = Place {
            file: id.0,
            scope: ty.scope,
            own: Some(id),
            late: &Ty::Unknown,
            names: &names,
        };
        ty.traits
            .iter()
            .chain(&ty.above)
            .find_map(|said| match self.mean(said, place, 0) {
                Ty::Own(next, args) => self.names_at(next, &args, holder, depth + 1),
                _ => None,
            })
    }

    /// The methods of a name that a value has.
    fn reach(&self, on: &Ty, name: &str) -> Reached {
        let mut out = Reached::default();
        let all = match on {
            Ty::Any(all) => &all[..],
            one => std::slice::from_ref(one),
        };
        let name = low(name);
        for ty in all {
            match ty {
                Ty::Own(id, _) => {
                    let own = self.methods.get(id);
                    let within = own.and_then(|m| m.get(&name));
                    let in_trait = self.ty(*id).is_some_and(|t| t.kind == Kind::Trait);
                    // `abstract function run();` of a trait is what its users write.
                    let bare =
                        in_trait && within.is_some_and(|f| self.func(*f).is_some_and(|f| f.bare));
                    if let Some(found) = within.filter(|_| !bare) {
                        if !out.to.contains(found) {
                            out.to.push(*found);
                            out.on.push(ty.clone());
                        }
                        continue;
                    }
                    // In a trait `$this` is whatever uses it.
                    let users = self.below.get(id).filter(|_| in_trait);
                    let mut found = false;
                    for user in users.into_iter().flatten() {
                        if let Some(method) = self.methods.get(user).and_then(|m| m.get(&name)) {
                            if Some(method) == within {
                                continue;
                            }
                            found = true;
                            if !out.to.contains(method) {
                                out.to.push(*method);
                                out.on.push(Ty::Own(*user, Vec::new()));
                            }
                        }
                    }
                    if let Some(own) = within.filter(|_| !found) {
                        out.to.push(*own);
                        out.on.push(ty.clone());
                    } else if !found {
                        let magic = own.is_some_and(|m| {
                            m.contains_key("__call") || m.contains_key("__callstatic")
                        });
                        match self.open.contains(id) && !magic {
                            true => out.outside = true,
                            false => out.unknown = true,
                        }
                    }
                }
                Ty::Unknown => out.unknown = true,
                _ => out.outside = true,
            }
        }
        out
    }

    /// The type of a property of a value.
    fn property(&self, on: &Ty, name: &str, depth: u32) -> Ty {
        if depth > 12 {
            return Ty::Unknown;
        }
        match on {
            Ty::Any(all) => {
                let all = all.iter().map(|t| self.property(t, name, depth + 1));
                join(all.filter(|t| *t != Ty::Unknown))
            }
            Ty::Own(id, args) => {
                let mut queue = vec![*id];
                let mut seen = HashSet::new();
                while let Some(at) = queue.pop() {
                    if !seen.insert(at) || seen.len() > MAX_ABOVE {
                        continue;
                    }
                    let Some(ty) = self.ty(at) else { continue };
                    if let Some(said) = ty.props.get(name) {
                        let names = self.names_at(*id, args, at, 0).unwrap_or_default();
                        let place = Place {
                            file: at.0,
                            scope: ty.scope,
                            own: Some(at),
                            late: on,
                            names: &names,
                        };
                        return self.mean(said, place, depth + 1);
                    }
                    queue.extend(self.above.get(&at).into_iter().flatten().rev());
                }
                Ty::Unknown
            }
            _ => Ty::Unknown,
        }
    }

    /// What a call hands back. `learned` is what its arguments say about the templates of the function.
    fn result(&self, func: Id, on: Option<&Ty>, learned: &Names) -> Ty {
        let Some(info) = self.func(func) else {
            return Ty::Unknown;
        };
        let holder = self.holder(func);
        let mut names = match (on, holder) {
            (Some(Ty::Own(id, args)), Some(holder)) => {
                self.names_at(*id, args, holder, 0).unwrap_or_default()
            }
            _ => Names::new(),
        };
        for (name, bound) in &info.templates {
            let known = learned.get(name).cloned();
            let place = Place {
                file: func.0,
                scope: info.scope,
                own: holder,
                late: &Ty::Unknown,
                names: learned,
            };
            names.insert(
                name.clone(),
                known.unwrap_or_else(|| self.mean(bound, place, 8)),
            );
        }
        let late = on
            .cloned()
            .or(holder.map(|h| Ty::Own(h, Vec::new())))
            .unwrap_or(Ty::Unknown);
        // What a trait says of itself holds for the class that uses it.
        let own = match (&late, holder.and_then(|h| self.ty(h))) {
            (Ty::Own(id, _), Some(ty)) if ty.kind == Kind::Trait => Some(*id),
            _ => holder,
        };
        let place = Place {
            file: func.0,
            scope: info.scope,
            own,
            late: &late,
            names: &names,
        };
        let ty = self.mean(&info.result, place, 0);
        if !vague(&ty) {
            return ty;
        }
        // What a method leaves out, the one it replaces may say.
        let above = self.replaces.get(&func).into_iter().flatten();
        let told = above.filter(|a| self.func(**a).is_some_and(|f| f.result != Said::Nothing));
        told.map(|a| self.result(*a, on, learned))
            .find(|t| !vague(t))
            .unwrap_or(ty)
    }

    /// The type of a parameter by the method that this one replaces.
    fn promised(&self, func: Id, at: usize, on: &Ty) -> Option<Ty> {
        self.replaces.get(&func)?.iter().find_map(|above| {
            let info = self.func(*above)?;
            let holder = self.holder(*above)?;
            let names = match on {
                Ty::Own(id, args) => self.names_at(*id, args, holder, 0).unwrap_or_default(),
                _ => Names::new(),
            };
            let place = Place {
                file: above.0,
                scope: info.scope,
                own: Some(holder),
                late: on,
                names: &names,
            };
            Some(self.mean(&info.params.get(at)?.1, place, 0)).filter(|t| !vague(t))
        })
    }

    /// What a value hands out one by one.
    fn item(&self, of: &Ty) -> Ty {
        match of {
            Ty::List(item) => (**item).clone(),
            // `Collection<int, Order>` of a library: the last one is the value.
            Ty::Outside(_, args) => args.last().cloned().unwrap_or(Ty::Unknown),
            Ty::Any(all) => join(
                all.iter()
                    .map(|t| self.item(t))
                    .filter(|t| *t != Ty::Unknown),
            ),
            Ty::Own(id, args) => {
                if let Some(item) = self.listed(*id, args, 0) {
                    return item;
                }
                let none = Names::new();
                let first = |name: &str| self.reach(of, name).to.first().copied();
                if let Some(func) = first("getiterator") {
                    return match self.result(func, Some(of), &none) {
                        Ty::Own(next, _) if next == *id => Ty::Unknown,
                        given => self.item(&given),
                    };
                }
                first("current").map_or(Ty::Unknown, |func| self.result(func, Some(of), &none))
            }
            _ => Ty::Unknown,
        }
    }

    /// `@implements IteratorAggregate<int, Order>` of a class or one above it.
    fn listed(&self, id: Id, args: &[Ty], depth: u32) -> Option<Ty> {
        let ty = self.ty(id).filter(|_| depth < 8)?;
        let names = self.given(id, args);
        let place = Place {
            file: id.0,
            scope: ty.scope,
            own: Some(id),
            late: &Ty::Unknown,
            names: &names,
        };
        ty.above
            .iter()
            .find_map(|said| match self.mean(said, place, 0) {
                Ty::List(item) if *item != Ty::Unknown => Some(*item),
                Ty::Own(next, args) => self.listed(next, &args, depth + 1),
                _ => None,
            })
    }

    /// Lays the type of a parameter over that of an argument.
    fn learn(said: &Said, given: &Ty, templates: &[(Arc<str>, Said)], found: &mut Names) {
        match (said, given) {
            (_, Ty::Unknown) => {}
            (Said::Name(name, args), given) => {
                if templates.iter().any(|t| t.0 == *name) {
                    found.entry(name.clone()).or_insert_with(|| given.clone());
                } else if let Ty::Own(_, own) | Ty::Outside(_, own) = given {
                    for (said, given) in args.iter().zip(own) {
                        Self::learn(said, given, templates, found);
                    }
                }
            }
            (Said::ClassOf(said), Ty::Class(given)) | (Said::List(said), Ty::List(given)) => {
                Self::learn(said, given, templates, found);
            }
            (Said::Fn(_, said), Ty::Fn(given)) => Self::learn(said, given, templates, found),
            (Said::Any(all), given) => {
                for said in all {
                    Self::learn(said, given, templates, found);
                }
            }
            _ => {}
        }
    }

    /// Methods of a type and everything above it; each type once.
    fn gather(&mut self, id: Id, busy: &mut HashSet<Id>) -> Arc<HashMap<Arc<str>, Id>> {
        if let Some(done) = self.methods.get(&id) {
            return done.clone();
        }
        if !busy.insert(id) || busy.len() > 512 {
            return Arc::default();
        }
        let mut all: HashMap<Arc<str>, Id> = HashMap::new();
        let ty = self.ty(id).cloned();
        if let Some(ty) = ty {
            let file = id.0;
            for at in &ty.funcs {
                if let Some(func) = self.files[file as usize].funcs.get(*at as usize) {
                    all.entry(low(&func.name)).or_insert((file, func.def));
                }
            }
            let parents = self.above.get(&id).cloned().unwrap_or_default();
            let mut asked = Vec::new();
            for parent in parents {
                let theirs = self.gather(parent, busy);
                if self.open.contains(&parent) {
                    self.open.insert(id);
                }
                let from_trait = self.ty(parent).is_some_and(|t| t.kind == Kind::Trait);
                for (new, old) in ty.renamed.iter().filter(|_| from_trait) {
                    if let Some(method) = theirs.get(old) {
                        all.entry(new.clone()).or_insert(*method);
                    }
                }
                for (name, method) in theirs.iter() {
                    // What a trait only asks for stands behind what is inherited.
                    match from_trait && self.func(*method).is_some_and(|f| f.bare) {
                        true => asked.push((name.clone(), *method)),
                        false => _ = all.entry(name.clone()).or_insert(*method),
                    }
                }
            }
            for (name, method) in asked {
                all.entry(name).or_insert(method);
            }
        }
        busy.remove(&id);
        let all = Arc::new(all);
        self.methods.insert(id, all.clone());
        all
    }

    fn link_overrides(&mut self, ids: &[Id]) {
        let (mut down, mut up) = (
            BTreeMap::<Id, BTreeSet<Id>>::new(),
            BTreeMap::<Id, BTreeSet<Id>>::new(),
        );
        for id in ids {
            let Some(own) = self.methods.get(id) else {
                continue;
            };
            let mut queue: Vec<Id> = self.above.get(id).cloned().unwrap_or_default();
            let mut seen = HashSet::new();
            while let Some(parent) = queue.pop() {
                if !seen.insert(parent) || seen.len() > MAX_ABOVE {
                    continue;
                }
                queue.extend(self.above.get(&parent).into_iter().flatten());
                let Some(ty) = self.ty(parent) else { continue };
                for at in &ty.funcs {
                    let Some(func) = self.files[parent.0 as usize].funcs.get(*at as usize) else {
                        continue;
                    };
                    let method = (parent.0, func.def);
                    let name = low(&func.name);
                    if &*name == "__construct" {
                        continue;
                    }
                    if let Some(runs) = own.get(&name).filter(|r| **r != method) {
                        // What a parent only inherits from an interface is no method of its own.
                        let theirs = self.holder(*runs).and_then(|h| self.ty(h)).map(|t| t.kind);
                        if theirs != Some(Kind::Interface) || ty.kind == Kind::Interface {
                            down.entry(method).or_default().insert(*runs);
                            up.entry(*runs).or_default().insert(method);
                        }
                    }
                }
            }
        }
        let list = |map: BTreeMap<Id, BTreeSet<Id>>| {
            map.into_iter()
                .map(|(id, all)| (id, all.into_iter().collect()))
                .collect()
        };
        self.replaced = list(down);
        self.replaces = list(up);
    }
}

impl Index for Php {
    type Decl = Decl;

    fn read(_path: &str, source: &str) -> (Decl, Vec<DefInfo>, Vec<Span>) {
        let Some(tree) = tree(source) else {
            return (Decl::default(), Vec::new(), Vec::new());
        };
        let mut reader = Reader::new(source);
        reader.scan(tree.root_node());
        (reader.decl, reader.infos, reader.spans)
    }

    fn link(files: &[Arc<Decl>], paths: &[String], _: &BTreeMap<String, String>) -> Self {
        let mut own = Php {
            files: files.to_vec(),
            paths: paths.to_vec(),
            ..Php::default()
        };
        let mut ids = Vec::new();
        for (file, decl) in files.iter().enumerate() {
            let file = file as u32;
            let whole = |scope: u32, name: &str| {
                let space = decl.scopes.get(scope as usize).map_or("", |s| &s.space);
                match space.is_empty() {
                    true => low(name),
                    false => arc(&format!("{space}\\{}", low(name))),
                }
            };
            for (at, ty) in decl.types.iter().enumerate() {
                let id = (file, ty.def);
                ids.push(id);
                own.type_at.insert(id, at as u32);
                own.known.insert(low(&ty.name));
                own.types
                    .entry(whole(ty.scope, &ty.name))
                    .or_default()
                    .push(id);
            }
            for (at, func) in decl.funcs.iter().enumerate() {
                let id = (file, func.def);
                own.func_at.insert(id, at as u32);
                if func.owner.is_none() {
                    own.known_funcs.insert(low(&func.name));
                    own.funcs
                        .entry(whole(func.scope, &func.name))
                        .or_default()
                        .push(id);
                }
            }
        }
        for id in &ids {
            let Some(ty) = own.ty(*id) else { continue };
            let mut above = Vec::new();
            let mut open = false;
            // A trait's method goes before an inherited one.
            for said in ty.traits.iter().chain(&ty.above) {
                let Said::Name(name, _) = said else { continue };
                match own.class(name, id.0, ty.scope) {
                    Ty::Own(parent, _) if parent != *id => above.push(parent),
                    _ => open = true,
                }
            }
            for parent in &above {
                let below = own.below.entry(*parent).or_default();
                if !below.contains(id) {
                    below.push(*id);
                }
            }
            if open {
                own.open.insert(*id);
            }
            own.above.insert(*id, above);
        }
        for id in &ids {
            own.gather(*id, &mut HashSet::new());
        }
        own.link_overrides(&ids);
        own
    }

    fn sites(&self, file: u32, source: &str) -> Vec<Site> {
        let Some(tree) = tree(source) else {
            return Vec::new();
        };
        let mut reader = Reader::new(source);
        reader.scan(tree.root_node());
        let mut walk = walk::Walk::new(self, file, source, &reader);
        walk.block(kids(tree.root_node()));
        walk.sites
    }

    fn leads(&self, file: u32, name: &[&str]) -> Vec<Id> {
        let scopes = self.files.get(file as usize).map_or(0, |f| f.scopes.len());
        let name = name.join("\\");
        let found =
            (0..scopes as u32)
                .rev()
                .find_map(|scope| match self.class(&name, file, scope) {
                    Ty::Own(id, _) => Some(id),
                    _ => None,
                });
        found.into_iter().collect()
    }

    fn replaces(&self, id: Id) -> Vec<Id> {
        self.replaces.get(&id).cloned().unwrap_or_default()
    }

    fn replaced_by(&self, id: Id) -> Vec<Id> {
        self.replaced.get(&id).cloned().unwrap_or_default()
    }

    fn implementors(&self, id: Id) -> Vec<Id> {
        let mut out = BTreeSet::new();
        let mut queue = vec![id];
        while let Some(id) = queue.pop() {
            for next in self.below.get(&id).into_iter().flatten() {
                if out.insert(*next) {
                    queue.push(*next);
                }
            }
        }
        out.into_iter().collect()
    }

    fn aliases(&self, name: &str) -> Vec<Arc<str>> {
        // `use App\Store as Shop;`
        let name = low(name);
        let mut out = BTreeSet::new();
        for scope in self.files.iter().flat_map(|f| &f.scopes) {
            let named = scope.aliases.iter().filter(|(_, last)| *last == name);
            out.extend(named.map(|(alias, _)| alias.clone()));
        }
        out.into_iter().collect()
    }

    /// A constructor is called by the names of its class and of those that inherit it.
    fn called(&self, id: Id) -> Vec<Arc<str>> {
        let Some(holder) = self.holder(id).filter(|_| {
            self.func(id)
                .is_some_and(|f| &*low(&f.name) == "__construct")
        }) else {
            return Vec::new();
        };
        let mut out = vec![holder];
        out.extend(self.implementors(holder));
        let inherits = |t: &Id| self.methods.get(t).and_then(|m| m.get("__construct")) == Some(&id);
        let names = out.into_iter().filter(inherits).filter_map(|t| self.ty(t));
        names.map(|t| t.name.clone()).collect()
    }
}
