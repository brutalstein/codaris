//! Java and C#: types from packages, namespaces and imports, members through inheritance, overloads by the arguments
//! given. The two languages declare and look up names alike enough to share everything but a few rules.
//!
//! A call bound to a method that others override is known for that method; `replaced_by` says what can run in its place.

pub(super) mod choose;
mod kotlin;
mod library;
mod read;
mod walk;

use super::{
    arc, kids, parse, unify, Bound, DefInfo, Id, Index, Names, Site, Span, Ty, Written, MAX_ALIKE,
};
use read::{Func, Import, Reader, Type};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

pub(super) use read::Decl;

thread_local! {
    static JAVA: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
    static SHARP: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
}

/// Types followed upwards from one.
const MAX_ABOVE: usize = 128;

pub(super) type Java = Classes<false>;
pub(super) type Sharp = Classes<true>;

fn tree(sharp: bool, source: &str) -> Option<tree_sitter::Tree> {
    match sharp {
        true => {
            let whole = parse(&SHARP, tree_sitter_c_sharp::LANGUAGE.into(), source)?;
            if !whole.root_node().has_error() || !source.contains("#if") {
                return Some(whole);
            }
            match super::first_branches(source, &whole) {
                Some(first) => parse(&SHARP, tree_sitter_c_sharp::LANGUAGE.into(), &first),
                None => Some(whole),
            }
        }
        false => parse(&JAVA, tree_sitter_java::LANGUAGE.into(), source),
    }
}

/// Where a name is written: its file, and the type around it.
#[derive(Clone, Copy)]
struct At {
    file: u32,
    inside: Option<Id>,
}

enum Named {
    Own(Id),
    Outside,
    Unknown,
}

/// Methods of one name that a value has.
#[derive(Default)]
struct Methods {
    /// With what the type parameters of their type stand for.
    found: Vec<(Id, Names)>,
    /// A type from a library is among those looked through.
    outside: bool,
    /// Something above the value could not be worked out.
    unknown: bool,
}

/// `typealias` of a package, by name: file, place.
type Aliases = HashMap<Arc<str>, (u32, u32)>;

#[derive(Default)]
pub(super) struct Classes<const SHARP: bool> {
    files: Vec<Arc<Decl>>,
    paths: Vec<String>,
    /// Position of a type or function among those of its file, by definition.
    types: HashMap<Id, u32>,
    funcs: HashMap<Id, u32>,
    /// A C# type can be written in several parts: all of them, by the first.
    parts: HashMap<Id, Vec<Id>>,
    whole: HashMap<Id, Id>,
    /// Types of a package or namespace.
    spaces: HashMap<Arc<str>, HashMap<Arc<str>, Id>>,
    inner: HashMap<Id, HashMap<Arc<str>, Id>>,
    outer: HashMap<Id, Id>,
    /// Names of all types, to tell a library's from one that was not found.
    known: HashSet<Arc<str>>,
    /// C#: types whose name no other has, for a namespace that the project file brings in and no source does.
    alone: HashMap<Arc<str>, Id>,
    everywhere: Vec<Import>,
    /// Namespaces that some file names in a `using`.
    used: HashSet<Arc<str>>,
    methods: HashMap<Id, HashMap<Arc<str>, Vec<Id>>>,
    above: HashMap<Id, Vec<Ty>>,
    /// Arguments that cannot be left out, where a method takes that from the one it replaces.
    shorter: HashMap<Id, usize>,
    below: HashMap<Id, Vec<Id>>,
    extensions: HashMap<Arc<str>, Vec<Id>>,
    replaces: HashMap<Id, Vec<Id>>,
    replaced: HashMap<Id, Vec<Id>>,
    /// Kotlin: what stands outside all classes, and other names of types, by package.
    free: HashMap<Arc<str>, HashMap<Arc<str>, Vec<Id>>>,
    facades: HashMap<Arc<str>, Vec<Id>>,
    aliases: HashMap<Arc<str>, Aliases>,
    companions: HashMap<Id, Id>,
    /// Names of extensions, and of all that stands outside classes.
    extending: HashSet<Arc<str>>,
    outside_names: HashSet<Arc<str>>,
    /// Types that no declaration writes, worked out once from the values.
    inferred: kotlin::Inferred,
}

/// C# tells `Token` from `Token<T>` by the number of type parameters.
fn keyed<const SHARP: bool>(name: &Arc<str>, parameters: usize) -> Arc<str> {
    match SHARP && parameters > 0 {
        true => arc(&format!("{name}`{parameters}")),
        false => name.clone(),
    }
}

fn space_of(path: &[Arc<str>]) -> Arc<str> {
    arc(&path.join("."))
}

impl<const SHARP: bool> Classes<SHARP> {
    fn ty(&self, id: Id) -> Option<&Type> {
        let at = *self.types.get(&id)?;
        self.files.get(id.0 as usize)?.types.get(at as usize)
    }

    fn func(&self, id: Id) -> Option<&Func> {
        let at = *self.funcs.get(&id)?;
        self.files.get(id.0 as usize)?.funcs.get(at as usize)
    }

    /// The type a method belongs to.
    fn holder(&self, id: Id) -> Option<Id> {
        let owner = self.func(id)?.owner;
        let def = self
            .files
            .get(id.0 as usize)?
            .types
            .get(owner as usize)?
            .def;
        Some(self.first((id.0, def)))
    }

    fn first(&self, id: Id) -> Id {
        self.whole.get(&id).copied().unwrap_or(id)
    }

    fn pieces(&self, id: Id) -> Vec<Id> {
        let id = self.first(id);
        self.parts.get(&id).cloned().unwrap_or_else(|| vec![id])
    }

    fn is_interface(&self, id: Id) -> bool {
        self.ty(id).is_some_and(|t| t.interface)
    }

    /// A type nested in one, or in what that one extends.
    fn nested(&self, id: Id, name: &str, depth: u32) -> Option<Id> {
        let mut queue = VecDeque::from([self.first(id)]);
        let mut seen = HashSet::new();
        while let Some(id) = queue.pop_front() {
            if seen.len() > MAX_ABOVE || !seen.insert(id) {
                continue;
            }
            if let Some(found) = self.inner.get(&id).and_then(|i| i.get(name)) {
                // What a parent keeps to itself is not handed down.
                if seen.len() == 1 || !self.ty(*found).is_some_and(|t| t.private) {
                    return Some(*found);
                }
            }
            if let Some(above) = self.above.get(&id) {
                queue.extend(above.iter().filter_map(|t| match t {
                    Ty::Own(id, _) => Some(*id),
                    _ => None,
                }));
            } else if depth < 3 {
                // While inheritance itself is worked out.
                for piece in self.pieces(id) {
                    let Some(ty) = self.ty(piece) else { continue };
                    let around = self.outer.get(&id).copied();
                    let at = At {
                        file: piece.0,
                        inside: around,
                    };
                    for parent in &ty.supers {
                        if let Written::Path(path, _) = parent {
                            if let Named::Own(id) = self.find(path, at, depth + 1) {
                                queue.push_back(id);
                            }
                        }
                    }
                }
            }
        }
        None
    }

    fn walk_in(&self, mut id: Id, rest: &[Arc<str>], depth: u32) -> Named {
        for name in rest {
            match self.nested(id, name, depth) {
                Some(next) => id = next,
                None => return Named::Unknown,
            }
        }
        Named::Own(id)
    }

    /// A whole name such as `a.b.C.D`: the longest package that has a type of the next name.
    fn qualified(&self, path: &[Arc<str>], depth: u32) -> Option<Named> {
        (1..path.len()).rev().find_map(|cut| {
            let space = self.spaces.get(&*space_of(&path[..cut]))?;
            let first = space.get(&path[cut])?;
            Some(self.walk_in(*first, &path[cut + 1..], depth))
        })
    }

    /// The type a name means where it is written.
    fn find(&self, path: &[Arc<str>], at: At, depth: u32) -> Named {
        let Some((name, rest)) = path.split_first() else {
            return Named::Unknown;
        };
        let mut around = at.inside;
        for _ in 0..32 {
            let Some(id) = around else { break };
            let own = self.ty(id);
            if own.is_some_and(|t| keyed::<SHARP>(&t.name, t.generics.len()) == *name) {
                return self.walk_in(id, rest, depth);
            }
            if let Some(found) = self.nested(id, name, depth) {
                return self.walk_in(found, rest, depth);
            }
            around = self.outer.get(&id).copied();
        }
        let Some(decl) = self.files.get(at.file as usize) else {
            return Named::Unknown;
        };
        let imports = || decl.imports.iter().chain(&self.everywhere);
        for import in imports().filter(|i| !i.all) {
            let called = import.alias.as_ref().or_else(|| import.path.last());
            if called != Some(name) || import.fixed && !SHARP && self.known.contains(name) {
                continue;
            }
            let mut whole = import.path.clone();
            whole.extend(rest.iter().cloned());
            if let Some(found) = self.qualified(&whole, depth) {
                return found;
            }
            if SHARP {
                // `using Alias = Name;` of a type without a namespace.
                if let Some(id) = self.spaces.get("").and_then(|s| s.get(import.path.last()?)) {
                    return self.walk_in(*id, rest, depth);
                }
            }
            return Named::Outside;
        }
        let spaces = self.spaces_around(at);
        for space in &spaces {
            if let Some(id) = self.spaces.get(space).and_then(|s| s.get(name)) {
                return self.walk_in(*id, rest, depth);
            }
            if SHARP && !rest.is_empty() {
                // `Inner.Type` from within `Outer`.
                let mut whole: Vec<Arc<str>> = space.split('.').map(arc).collect();
                whole.extend(path.iter().cloned());
                if let Some(found) = self.qualified(&whole, depth) {
                    return found;
                }
            }
        }
        for import in imports().filter(|i| i.all && !i.fixed) {
            let space = space_of(&import.path);
            let id = self.spaces.get(&space).and_then(|s| s.get(name));
            if let Some(id) = id {
                return self.walk_in(*id, rest, depth);
            }
            // `import a.Outer.*`, or a namespace named from within another.
            if !SHARP {
                if let Some(Named::Own(outer)) = self.qualified(&import.path, depth) {
                    if let Some(id) = self.nested(outer, name, depth) {
                        return self.walk_in(id, rest, depth);
                    }
                }
            }
        }
        // `using static A.B;` and `import static a.B.*;` bring in nested types too.
        for import in imports().filter(|i| i.fixed) {
            let owner = match import.all && !SHARP || SHARP {
                true => &import.path[..],
                false => &import.path[..import.path.len().saturating_sub(1)],
            };
            if let Some(Named::Own(outer)) = self.qualified(owner, depth) {
                if let Some(id) = self.nested(outer, name, depth) {
                    return self.walk_in(id, rest, depth);
                }
            }
        }
        if let Some(found) = self.qualified(path, depth) {
            return found;
        }
        if let Some(id) = self.alone.get(name) {
            return self.walk_in(*id, rest, depth);
        }
        // The name of a type of the project that is not in reach here is a riddle, not a library's.
        // Kotlin says where each name comes from, or it is one that needs no import.
        let strict = decl.kotlin || !SHARP && path.len() == 1 && library::everywhere(name);
        match !strict && path.last().is_some_and(|last| self.known.contains(last)) {
            true => Named::Unknown,
            false => Named::Outside,
        }
    }

    /// Whether the extension methods of a class can be called here: its namespace is around, or a `using` names it. One that no file at all names
    /// comes in through the project file.
    fn reached(&self, func: Id, at: At, around: &[Arc<str>]) -> bool {
        let Some(space) = self.holder(func).and_then(|h| self.ty(h)).map(|t| &t.space) else {
            return true;
        };
        let decl = self.files.get(at.file as usize);
        let own = decl.iter().flat_map(|d| &d.imports);
        around.contains(space)
            || !self.used.contains(space)
            || own.chain(&self.everywhere).any(|i| {
                let named = space_of(&i.path);
                // `using static` names the class itself.
                named == *space || i.fixed && named.starts_with(&**space)
                    // `using Inner;` inside `namespace Outer`.
                    || space.ends_with(&*named)
            })
    }

    /// The packages whose types need no import: its own, and in C# those around it.
    fn spaces_around(&self, at: At) -> Vec<Arc<str>> {
        let own = at
            .inside
            .and_then(|id| self.ty(id))
            .map(|t| t.space.clone());
        let own = own.or_else(|| {
            let decl = self.files.get(at.file as usize)?;
            let first = decl.types.first().map(|t| t.space.clone());
            decl.space.clone().or(first)
        });
        let own = own.unwrap_or_else(|| arc(""));
        if !SHARP {
            return vec![own];
        }
        let mut out = vec![own.clone()];
        let mut rest = &*own;
        while let Some((before, _)) = rest.rsplit_once('.') {
            out.push(arc(before));
            rest = before;
        }
        if !own.is_empty() {
            out.push(arc(""));
        }
        out
    }

    /// `names` says what type parameters stand for.
    fn resolve(&self, written: &Written, at: At, names: &Names, depth: u32) -> Ty {
        if depth > 24 {
            return Ty::Unknown;
        }
        let one = |w: &Written| self.resolve(w, at, names, depth + 1);
        match written {
            Written::Path(path, args) => {
                if let [name] = &path[..] {
                    if let Some(known) = names.get(name) {
                        return known.clone();
                    }
                    if let (library::MAYBE, [inner]) = (&**name, &args[..]) {
                        return self.maybe(one(inner));
                    }
                    if matches!(&**name, "[]" | library::BOXED | library::VALUE)
                        || library::is_fun(name)
                        || library::is_basic(name)
                    {
                        return Ty::Ext(name.clone(), args.iter().map(one).collect());
                    }
                }
                let found = match path.split_last() {
                    Some((last, before)) if SHARP && !args.is_empty() => {
                        let mut path = before.to_vec();
                        path.push(keyed::<SHARP>(last, args.len()));
                        self.find(&path, at, 0)
                    }
                    _ => self.find(path, at, 0),
                };
                let args = || args.iter().map(one).collect();
                if !SHARP && !matches!(found, Named::Own(_)) && !self.aliases.is_empty() {
                    if let Some(ty) = self.other_name(path, args(), at, depth) {
                        return ty;
                    }
                }
                match found {
                    Named::Own(id) => Ty::Own(id, args()),
                    Named::Outside => match path.last() {
                        Some(last) if !SHARP && library::boxes(last) && !self.kotlin(at.file) => {
                            Ty::ext(read::plain(last), vec![Ty::ext(library::BOXED, Vec::new())])
                        }
                        Some(last) => Ty::Ext(arc(read::plain(last)), args()),
                        None => Ty::Unknown,
                    },
                    Named::Unknown => Ty::Unknown,
                }
            }
            Written::Record(fields, _) => Ty::Record(
                fields.iter().map(|(n, t)| (n.clone(), one(t))).collect(),
                Vec::new(),
            ),
            Written::Tuple(all) => Ty::Tuple(all.iter().map(one).collect()),
            Written::Binding(name, or) if !SHARP => self.named_value(name, or, at, names),
            Written::Assoc(on, called, name) if !SHARP => {
                self.member_value(on, name, called.is_some(), at, names)
            }
            _ => Ty::Unknown,
        }
    }

    /// `X?` in C#: another type than `X` where that is a value, and the same one where it is a class.
    fn maybe(&self, ty: Ty) -> Ty {
        let value = |t: &Ty| matches!(t, Ty::Ext(name, _) if &**name == library::VALUE);
        match &ty {
            Ty::Ext(name, args) if args.is_empty() => {
                let plain = library::is_basic(name) && !matches!(&**name, "string" | "object");
                match plain || library::is_closed(name) {
                    true => Ty::Ext(name.clone(), vec![Ty::ext(library::BOXED, Vec::new())]),
                    false => ty,
                }
            }
            Ty::Own(id, _) if self.ty(*id).is_some_and(|t| t.value) => {
                Ty::ext(library::MAYBE, vec![ty])
            }
            Ty::Param(_, bounds) if bounds.iter().any(value) => Ty::ext(library::MAYBE, vec![ty]),
            _ => ty,
        }
    }

    /// Whether one of two type arguments can be missing and the other cannot, `Box<int?>` and `Box<int>`.
    fn apart(given: &Ty, wanted: &Ty) -> bool {
        let maybe = |ty: &Ty| match ty {
            Ty::Ext(name, args) => &**name == library::MAYBE || library::is_boxed(args),
            _ => false,
        };
        given.is_known()
            && wanted.is_known()
            && maybe(given) != maybe(wanted)
            && (maybe(wanted)
                || !matches!(wanted, Ty::Param(_, bounds) if !bounds.iter().any(|b| matches!(b, Ty::Ext(n, _) if &**n == library::VALUE))))
    }

    /// Does a type meet `where T : struct` or `where T : Enum`? `None` for every other bound.
    fn meets(&self, given: &Ty, name: &str) -> Option<Option<u32>> {
        let choice = match name {
            library::VALUE => false,
            "Enum" if SHARP => true,
            _ => return None,
        };
        Some(match given {
            Ty::Own(id, _) => self
                .ty(*id)
                .is_some_and(|t| if choice { t.choice } else { t.value })
                .then_some(3),
            Ty::Ext(name, _) if &**name == library::VALUE => (!choice).then_some(3),
            Ty::Ext(name, args) => {
                let classes = matches!(&**name, "string" | "object" | "[]");
                let known = library::is_basic(name) || library::is_closed(name);
                match classes
                    || library::is_boxed(args)
                    || &**name == library::MAYBE
                    || known && choice
                {
                    true => None,
                    false => Some(u32::from(known)),
                }
            }
            Ty::Param(_, bounds) => {
                let own = bounds
                    .iter()
                    .map(|b| self.fits(b, &Ty::ext(name, Vec::new())));
                own.max().unwrap_or(Some(0))
            }
            _ => Some(0),
        })
    }

    fn kotlin(&self, file: u32) -> bool {
        self.files.get(file as usize).is_some_and(|d| d.kotlin)
    }

    /// Type parameters as they are inside what declares them.
    fn open(&self, generics: &[(Arc<str>, Vec<Written>)], at: At, names: &mut Names) {
        for (name, _) in generics {
            names.insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
        }
        // Bounds can name the parameters themselves.
        let plain = names.clone();
        for (name, bounds) in generics {
            let bounds = bounds.iter().map(|b| self.resolve(b, at, &plain, 0));
            let bounds = bounds.filter(Ty::is_known).collect();
            names.insert(name.clone(), Ty::Param(name.clone(), bounds));
        }
    }

    fn given(&self, id: Id, args: &[Ty]) -> Names {
        let generics = self.ty(id).map(|t| &t.generics[..]).unwrap_or_default();
        let names = generics.iter().map(|g| g.0.clone());
        names
            .zip(args.iter().cloned().chain(std::iter::repeat(Ty::Unknown)))
            .collect()
    }

    /// The type as its own methods see it, and the type parameters in reach.
    fn this(&self, id: Id) -> (Ty, Names) {
        let mut chain = vec![id];
        while let Some(outer) = chain.last().and_then(|id| self.outer.get(id)) {
            if chain.len() > 32 {
                break;
            }
            chain.push(*outer);
        }
        let mut names = Names::new();
        for id in chain.into_iter().rev() {
            if let Some(ty) = self.ty(id) {
                let at = At {
                    file: id.0,
                    inside: Some(id),
                };
                self.open(&ty.generics, at, &mut names);
            }
        }
        let own = self.ty(id).map(|t| &t.generics[..]).unwrap_or_default();
        let args = own.iter().filter_map(|g| names.get(&g.0).cloned());
        (Ty::Own(id, args.collect()), names)
    }

    /// Direct parents of a type, with its type arguments put in.
    fn parents(&self, ty: &Ty) -> Vec<Ty> {
        match ty {
            Ty::Own(id, args) => {
                let id = self.first(*id);
                let names = self.given(id, args);
                let above = self.above.get(&id).into_iter().flatten();
                above.map(|t| put(t, &names, 0)).collect()
            }
            Ty::Param(_, bounds) => bounds.clone(),
            _ => Vec::new(),
        }
    }

    /// A type and everything above it, the nearest first.
    fn line(&self, ty: &Ty) -> Vec<Ty> {
        let mut out: Vec<Ty> = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([ty.clone()]);
        while let Some(ty) = queue.pop_front() {
            if out.len() >= MAX_ABOVE {
                break;
            }
            if let Ty::Own(id, _) = &ty {
                if !seen.insert(self.first(*id)) {
                    continue;
                }
            }
            queue.extend(self.parents(&ty));
            out.push(ty);
        }
        out
    }

    /// Everything of a name that can be called on a value.
    fn methods(&self, ty: &Ty, name: &str) -> Methods {
        let mut out = self.own_methods(ty, name);
        if out.found.is_empty() && !self.companions.is_empty() {
            let (own, beside) = self.beside(ty, |on| {
                let methods = self.own_methods(on, name);
                (!methods.found.is_empty()).then_some(methods)
            });
            if let Some(own) = own {
                return own;
            }
            out.outside |= beside;
        }
        out
    }

    /// The same without what stands beside a type.
    fn own_methods(&self, ty: &Ty, name: &str) -> Methods {
        let mut out = Methods::default();
        for one in self.line(ty) {
            match &one {
                Ty::Own(id, args) => {
                    let id = self.first(*id);
                    let names = self.given(id, args);
                    let own = self.methods.get(&id).and_then(|m| m.get(name));
                    let nearer = out.found.len();
                    for id in own.into_iter().flatten() {
                        // What a nearer type overrides is not a choice of its own.
                        let hidden = out.found[..nearer].iter().any(|(near, _)| {
                            self.replaces.get(near).is_some_and(|r| r.contains(id))
                                || self.same_shape(*near, *id)
                        });
                        if !hidden {
                            out.found.push((*id, names.clone()));
                        }
                    }
                }
                Ty::Ext(..) => out.outside = true,
                // Without a bound it is an object of the library.
                Ty::Param(_, bounds) => out.outside |= bounds.is_empty(),
                Ty::Record(..) | Ty::Tuple(_) | Ty::Fn(..) => out.outside = true,
                Ty::Unknown => out.unknown = true,
            }
        }
        out
    }

    /// A companion can be one of the types it stands in, so what is beside is looked at once and no further.
    fn field(&self, ty: &Ty, name: &str) -> Option<Ty> {
        self.own_field(ty, name)
            .or_else(|| self.beside(ty, |on| self.own_field(on, name)).0)
    }

    fn own_field(&self, ty: &Ty, name: &str) -> Option<Ty> {
        if let Ty::Ext(maybe, inner) = ty {
            if &**maybe == library::MAYBE {
                return match name {
                    "Value" => inner.first().cloned(),
                    "HasValue" => Some(Ty::ext("bool", Vec::new())),
                    _ => None,
                };
            }
        }
        for one in self.line(ty) {
            match &one {
                Ty::Own(id, args) => {
                    let id = self.first(*id);
                    let names = self.given(id, args);
                    for piece in self.pieces(id) {
                        let own = self.ty(piece)?;
                        let found = own.fields.iter().position(|f| &*f.0 == name);
                        if let Some(nth) = found {
                            let at = At {
                                file: piece.0,
                                inside: Some(id),
                            };
                            let ty = &own.fields[nth].1;
                            let key = (piece.0, piece.1, nth as u32 + 1);
                            return Some(self.worked_out(key, ty, at, &names));
                        }
                    }
                }
                Ty::Record(fields, _) => {
                    if let Some((_, ty)) = fields.iter().find(|f| &*f.0 == name) {
                        return Some(ty.clone());
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The type of a parameter as it is written.
    fn whole(&self, func: Id, index: usize, names: &Names) -> Ty {
        let at = At {
            file: func.0,
            inside: self.holder(func),
        };
        let ty = self.func(func).and_then(|own| own.params.get(index));
        ty.map_or(Ty::Unknown, |w| self.resolve(w, at, names, 0))
    }

    /// The type an argument at a place has to be of.
    fn param(&self, func: Id, index: usize, names: &Names) -> Ty {
        let Some(own) = self.func(func) else {
            return Ty::Unknown;
        };
        let last = own.params.len().saturating_sub(1 + own.behind);
        let ty = self.whole(func, index.min(last), names);
        match (own.open && index >= last, &ty) {
            // Handed over one by one, or as the array itself.
            (true, Ty::Ext(array, item)) if &**array == "[]" => {
                item.first().cloned().unwrap_or(Ty::Unknown)
            }
            _ => ty,
        }
    }

    /// How well the type arguments of one type go together. `IRule<int?>` is an `IRule<T>`, and better an `IRule<T?>`.
    fn alike(&self, left: &[Ty], right: &[Ty]) -> Option<u32> {
        // Kotlin knows at run time what Java forgets: `Column<String>` is no `Column<out EntityID<T>>`.
        if library::numbers_are_strict() && left.len() == right.len() {
            let apart = |l: &Ty, r: &Ty| match (l, r) {
                (Ty::Own(..) | Ty::Ext(..), Ty::Param(_, bounds)) => {
                    bounds.iter().any(|b| self.fits(l, b).is_none())
                }
                (Ty::Own(..) | Ty::Ext(..), Ty::Own(..) | Ty::Ext(..)) => {
                    self.fits(l, r).is_none() && self.fits(r, l).is_none()
                }
                _ => false,
            };
            let any = left.iter().zip(right).any(|(l, r)| apart(l, r));
            return (!any).then_some(4);
        }
        if !SHARP || left.len() != right.len() {
            return Some(4);
        }
        let mut pairs = left.iter().zip(right);
        if pairs.clone().any(|(l, r)| Self::apart(l, r)) {
            return None;
        }
        let maybe = |t: &Ty| matches!(t, Ty::Ext(name, args) if &**name == library::MAYBE || library::is_boxed(args));
        Some(match pairs.any(|(l, r)| maybe(l) && !maybe(r)) {
            true => 3,
            false => 4,
        })
    }

    /// How well an argument fits a parameter; `None` where it cannot.
    fn fits(&self, given: &Ty, wanted: &Ty) -> Option<u32> {
        let plain = self.fits_as_is(given, wanted);
        match plain {
            None if SHARP && self.turned(given, wanted) => Some(2),
            plain => plain,
        }
    }

    /// Does an `implicit operator` of one of the two types turn it into the other?
    fn turned(&self, given: &Ty, wanted: &Ty) -> bool {
        [wanted, given].into_iter().any(|side| {
            let Ty::Own(id, args) = side else {
                return false;
            };
            let first = self.first(*id);
            let names = self.given(first, args);
            self.pieces(first).into_iter().any(|piece| {
                let at = At {
                    file: piece.0,
                    inside: Some(first),
                };
                let turns = self.ty(piece).map(|t| &t.turns[..]).unwrap_or_default();
                turns.iter().any(|(from, to)| {
                    let one = |w: &Written| self.resolve(w, at, &names, 0);
                    self.fits_as_is(given, &one(from)).is_some_and(|n| n > 0)
                        && self.fits_as_is(&one(to), wanted).is_some_and(|n| n > 0)
                })
            })
        })
    }

    fn fits_as_is(&self, given: &Ty, wanted: &Ty) -> Option<u32> {
        if let Ty::Ext(name, _) = wanted {
            if let (true, Some(met)) = (SHARP, self.meets(given, name)) {
                return met;
            }
        }
        match (given, wanted) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => Some(0),
            (Ty::Ext(a, left), Ty::Ext(b, right)) if &**a == library::MAYBE && a == b => {
                self.fits(left.first()?, right.first()?)
            }
            (Ty::Ext(name, inner), Ty::Ext(b, right)) if &**b == library::MAYBE => {
                let plain = Ty::Ext(name.clone(), Vec::new());
                let given = if library::is_boxed(inner) {
                    &plain
                } else {
                    given
                };
                self.fits(given, right.first()?)
            }
            (_, Ty::Ext(b, right)) if &**b == library::MAYBE => {
                self.fits(given, right.first()?).map(|n| n.min(2))
            }
            (Ty::Ext(a, left), _) if &**a == library::MAYBE => match wanted {
                Ty::Ext(name, _) => (&**name == "object").then_some(1),
                Ty::Param(..) => self.fits(left.first()?, wanted),
                _ => None,
            },
            (Ty::Ext(null, _), Ty::Ext(name, args)) if &**null == NULL => {
                let value = library::is_basic(name) && !matches!(&**name, "string" | "object")
                    || SHARP && library::is_closed(name);
                (!value || library::is_boxed(args)).then_some(1)
            }
            (Ty::Ext(null, _), _) if &**null == NULL => Some(1),
            (Ty::Ext(any, hint), wanted) if &**any == "?" => {
                let name = match wanted {
                    Ty::Ext(name, _) => name.clone(),
                    Ty::Own(id, _) => self.ty(*id).map_or(any.clone(), |t| t.name.clone()),
                    _ => return Some(0),
                };
                let said = hint.first().map_or("", |h| match h {
                    Ty::Ext(name, _) => name,
                    _ => "",
                });
                Some(match &*name {
                    _ if said.is_empty() => u32::from(&*name == "object"),
                    name if name == said => 3,
                    name if last_word(name) == last_word(said) => 2,
                    "object" => 1,
                    _ => 0,
                })
            }
            (Ty::Ext(name, args), _) if &**name == kotlin::LAMBDA => {
                self.stands_for(args.len(), wanted)
            }
            (Ty::Own(a, left), Ty::Own(b, right)) if self.first(*a) == self.first(*b) => {
                self.alike(left, right)
            }
            (_, Ty::Param(_, bounds)) => {
                let all = bounds.iter().map(|b| self.fits(given, b));
                let all = all.min().unwrap_or(Some(4));
                // In C# a type parameter becomes the very type that is given.
                let taken = SHARP && !matches!(given, Ty::Fn(..)) && given.is_known();
                all.map(|n| if taken { n.max(1) * 4 } else { n }.min(if taken { 4 } else { 1 }))
            }
            (Ty::Param(_, bounds), _) => {
                let any = bounds.iter().filter_map(|b| self.fits(b, wanted));
                any.max().or(match wanted {
                    Ty::Ext(name, _) if library::is_basic(name) && &**name != "object" => None,
                    _ => Some(0),
                })
            }
            (Ty::Own(..), Ty::Own(b, right)) => {
                let (mut found, mut open) = (false, false);
                for one in self.line(given) {
                    match one {
                        Ty::Own(id, left) if self.first(id) == self.first(*b) => {
                            match self.alike(&left, right) {
                                Some(4) => found = true,
                                Some(_) => return Some(2),
                                None => return None,
                            }
                        }
                        Ty::Unknown => open = true,
                        _ => {}
                    }
                }
                if found {
                    Some(3)
                } else {
                    open.then_some(0)
                }
            }
            (Ty::Own(..), Ty::Ext(name, _)) => {
                if &**name == "object" {
                    return Some(1);
                }
                if library::is_closed(name) || library::handed(name, &[]).is_some() && SHARP {
                    return None;
                }
                let line = self.line(given);
                if line.iter().any(|t| matches!(t, Ty::Ext(n, _) if n == name)) {
                    return Some(3);
                }
                // A parent from a library may itself be one of these.
                let open = line.iter().any(|t| matches!(t, Ty::Ext(..) | Ty::Unknown));
                (open && !library::is_basic(name)).then_some(0)
            }
            // The library knows nothing of the project's types.
            (Ty::Ext(..), Ty::Own(..)) => None,
            (Ty::Ext(a, left), Ty::Ext(b, right)) => {
                if library::is_fun(a) && library::is_fun(b) {
                    return self.fits_function((a, left), (b, right));
                }
                let (boxed, asked) = (library::is_boxed(left), library::is_boxed(right));
                if boxed != asked {
                    // `int?` has to be unpacked by hand in C#; a value is packed only where nothing takes it as it is.
                    return match boxed {
                        true if SHARP && library::is_basic(b) && &**b != "object" => None,
                        // Java unpacks an `Integer` only where nothing takes it as it is.
                        true if library::is_basic(b) && &**b != "object" => Some(0),
                        _ if a == b => Some(2),
                        _ => {
                            library::converts(a, b).map(|n| n.saturating_sub(u32::from(asked) * 2))
                        }
                    };
                }
                if a == b {
                    // A `Task` that brings nothing is no `Task<int>`; the other way round one is.
                    if SHARP && left.len() != right.len() {
                        match (&**a, left.is_empty()) {
                            ("Task" | "ValueTask", true) | ("ValueTask", _) => return None,
                            ("Task", false) => return Some(2),
                            _ => {}
                        }
                    }
                    let inner = left.iter().zip(right).map(|(l, r)| self.fits(l, r));
                    return match &**a {
                        // `int[]` is no `long[]`.
                        "[]" if left.iter().zip(right).any(|(l, r)| match (l, r) {
                            (Ty::Ext(l, _), Ty::Ext(r, _)) => {
                                l != r
                                    && [l, r].iter().any(|n| {
                                        library::is_basic(n)
                                            && !matches!(&***n, "object" | "string")
                                    })
                            }
                            _ => false,
                        }) =>
                        {
                            None
                        }
                        "[]" => inner.min().unwrap_or(Some(4)).map(|n| n.min(4)),
                        _ if left == right => Some(4),
                        // `Func<int>` is no `Func<int, string>`; `Action` comes in one type to each number of arguments.
                        _ if left.len() != right.len()
                            && (SHARP || library::handed(a, left).is_some())
                            && (!left.is_empty()
                                || SHARP && library::handed(a, left).is_some())
                            && (!right.is_empty() || SHARP) =>
                        {
                            None
                        }
                        _ => {
                            let apart = left.iter().zip(right).any(|(l, r)| {
                                self.fits(l, r).is_none() && self.fits(r, l).is_none()
                            });
                            // A type parameter becomes what is given, which then is the very type.
                            let taken = |(l, r): (&Ty, &Ty)| {
                                l == r || l.is_known() && matches!(r, Ty::Param(..))
                            };
                            let same = SHARP
                                && left.len() == right.len()
                                && left.iter().zip(right).all(taken);
                            (!apart).then_some(3 + u32::from(same))
                        }
                    };
                }
                if let ([l], [r], true) = (&left[..], &right[..], SHARP) {
                    let items = library::holds_items(a) && library::holds_items(b);
                    if items && self.fits(l, r).is_none() && self.fits(r, l).is_none() {
                        return None;
                    }
                }
                library::converts(a, b)
            }
            (Ty::Fn(params, _), Ty::Own(id, _)) => {
                let asked = self.only_method(*id)?;
                (self.func(asked)?.params.len() == params.len()).then_some(3)
            }
            (Ty::Fn(params, result), Ty::Ext(name, args)) => {
                let asked = library::handed(name, args);
                match asked {
                    Some(asked) => {
                        let same = asked.len() == params.len();
                        // `(string text) => …`
                        let said = params.iter().zip(&asked).all(|(given, asked)| {
                            !given.is_known()
                                || self.fits(asked, given).is_some()
                                || matches!(asked, Ty::Param(..))
                                    && self.fits(given, asked).is_some()
                        });
                        let made = library::handed_back(name, args)
                            .filter(|_| library::is_fun(name))
                            .is_none_or(|asked| {
                                self.fits(result, &asked).is_some()
                                    || asked == Ty::ext("void", Vec::new())
                            });
                        (same && said && made).then_some(3 - u32::from(name.ends_with('!')))
                    }
                    None => {
                        let closed = library::is_basic(name) || library::is_closed(name);
                        (!closed || &**name == "object").then_some(0)
                    }
                }
            }
            (Ty::Fn(..), _) | (_, Ty::Fn(..)) => Some(0),
            _ => Some(0),
        }
    }

    /// One function type of Kotlin given where another is asked for. A `suspend` one is no other, and any other can be one.
    fn fits_function(&self, given: (&str, &[Ty]), wanted: (&str, &[Ty])) -> Option<u32> {
        let ((a, left), (b, right)) = (given, wanted);
        let (waits, may) = (a.ends_with('!'), b.ends_with('!'));
        if left.len() != right.len() || waits && !may {
            return None;
        }
        let mut most = 3;
        for (l, r) in left.iter().zip(right) {
            match self.fits(l, r).or_else(|| self.fits(r, l)) {
                // A function that hands back another goes with a type that says so.
                Some(n) if matches!(l, Ty::Ext(name, _) if library::is_fun(name)) => {
                    most = most.min(n.max(1))
                }
                Some(_) => {}
                None => return None,
            }
        }
        Some(most.saturating_sub(u32::from(waits != may)).max(1))
    }

    /// The method a lambda stands for: the one its interface leaves to be filled in.
    fn only_method(&self, id: Id) -> Option<Id> {
        let mut found = None;
        for one in self.line(&Ty::Own(id, Vec::new())) {
            let Ty::Own(id, _) = one else { continue };
            if !self.is_interface(id) {
                return None;
            }
            let own = self.methods.get(&self.first(id)).into_iter().flatten();
            let to_fill = own.flat_map(|(_, ids)| ids).copied().filter(|m| {
                self.func(*m).is_some_and(|f| {
                    // Every object has these; an interface that names them asks for nothing more.
                    let given = matches!(&*f.name, "equals" | "hashCode" | "toString");
                    !f.marks.fixed && !f.marks.body && !given
                })
            });
            // The first as they are written, whatever order the map has them in.
            found = to_fill.min();
            if found.is_some() {
                break;
            }
        }
        found
    }

    /// The result of a call, with type parameters worked out from the arguments.
    fn returned(&self, id: Id, names: &Names, explicit: &[Ty], args: &[Ty], skip: usize) -> Ty {
        let Some(func) = self.func(id) else {
            return Ty::Unknown;
        };
        let at = At {
            file: id.0,
            inside: self.holder(id),
        };
        if func.marks.makes {
            return at.inside.map_or(Ty::Unknown, |holder| {
                let own = self.ty(holder).map(|t| &t.generics[..]).unwrap_or_default();
                let args = own.iter().map(|g| names.get(&g.0).cloned());
                Ty::Own(holder, args.map(|a| a.unwrap_or(Ty::Unknown)).collect())
            });
        }
        let mut names = names.clone();
        if !func.generics.is_empty() {
            let mut open = names.clone();
            for (name, _) in &func.generics {
                open.insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
            }
            let mut found = Names::new();
            for ((name, _), given) in func.generics.iter().zip(explicit) {
                found.insert(name.clone(), given.clone());
            }
            for (index, given) in args.iter().enumerate() {
                let wanted = self.param(id, index + skip, &open);
                self.learn(&wanted, given, &mut found);
            }
            for (name, _) in &func.generics {
                let ty = found.remove(name).unwrap_or(Ty::Unknown);
                names.insert(name.clone(), ty);
            }
        }
        self.worked_out((id.0, id.1, 0), &func.result, at, &names)
    }

    /// Lays a parameter's type over an argument's: also through parents, and through what a lambda returns.
    fn learn(&self, wanted: &Ty, given: &Ty, found: &mut Names) {
        match (wanted, given) {
            (Ty::Ext(name, args), Ty::Fn(_, result)) => {
                if let Some(place) = library::handed_back(name, args) {
                    self.learn(&place, result, found);
                }
            }
            (Ty::Own(id, args), Ty::Fn(_, result)) => {
                let names = self.given(*id, args);
                let Some(method) = self.only_method(*id) else {
                    return;
                };
                let Some(func) = self.func(method) else {
                    return;
                };
                let at = At {
                    file: method.0,
                    inside: self.holder(method),
                };
                let place = self.resolve(&func.result, at, &names, 0);
                self.learn(&place, result, found);
            }
            (Ty::Own(id, _), Ty::Own(other, _)) if self.first(*id) != self.first(*other) => {
                let same = |t: &Ty| matches!(t, Ty::Own(o, _) if self.first(*o) == self.first(*id));
                if let Some(parent) = self.line(given).into_iter().find(same) {
                    unify(wanted, &parent, found);
                }
            }
            (Ty::Ext(name, args), Ty::Ext(other, given)) if name != other => {
                // `Collection<T>` given a `List<Order>`: one item type each.
                if let ([wanted], [given]) = (&args[..], &given[..]) {
                    if library::holds_items(name) && library::holds_items(other) {
                        self.learn(wanted, given, found);
                    }
                }
            }
            _ => unify(wanted, given, found),
        }
    }

    fn same_shape(&self, a: Id, b: Id) -> bool {
        let (Some(left), Some(right)) = (self.func(a), self.func(b)) else {
            return false;
        };
        // The name a parameter's type is written with, or nothing where it is a type parameter.
        let head = |file: u32, func: &Func, ty: &Written| {
            let (mut ty, mut arrays) = (ty, 0);
            loop {
                let Written::Path(path, args) = ty else {
                    return None;
                };
                let last = path.last()?.clone();
                if let ("[]", [item]) = (&*last, &args[..]) {
                    (ty, arrays) = (item, arrays + 1);
                    continue;
                }
                let owner = self.files[file as usize].types.get(func.owner as usize);
                let mut open = func.generics.iter();
                let mut around = owner.into_iter().flat_map(|t| &t.generics);
                let open = open.any(|g| g.0 == last) || around.any(|g| g.0 == last);
                return (!open).then_some((last, arrays));
            }
        };
        left.params.len() == right.params.len()
            && left.marks.fixed == right.marks.fixed
            && !left.marks.makes
            && !right.marks.makes
            && left.params.iter().zip(&right.params).all(|(l, r)| {
                let (l, r) = (head(a.0, left, l), head(b.0, right, r));
                // A type parameter can stand for anything.
                l.is_none() || r.is_none() || l == r
            })
    }

    /// Which method runs where one of a parent is called, for every type of the project.
    fn link_overrides(&mut self) {
        let mut ids: Vec<Id> = self.above.keys().copied().collect();
        ids.sort_unstable();
        let mut shorter: HashMap<Id, usize> = HashMap::new();
        let (mut down, mut up) = (
            BTreeMap::<Id, BTreeSet<Id>>::new(),
            BTreeMap::<Id, BTreeSet<Id>>::new(),
        );
        for id in ids {
            let line = self.line(&Ty::Own(id, Vec::new()));
            let line: Vec<Id> = line
                .iter()
                .filter_map(|t| match t {
                    Ty::Own(id, _) => Some(self.first(*id)),
                    _ => None,
                })
                .collect();
            for (nth, parent) in line.iter().enumerate().skip(1) {
                let Some(asked) = self.methods.get(parent) else {
                    continue;
                };
                for (name, theirs) in asked {
                    for method in theirs {
                        let open = self
                            .func(*method)
                            .is_some_and(|f| !f.marks.fixed && !f.marks.private && !f.marks.makes);
                        if !open {
                            continue;
                        }
                        // The nearest one with the same parameters is what runs in this type.
                        let near = line[..nth].iter().find_map(|t| {
                            let own = self.methods.get(t)?.get(name)?;
                            let same = own.iter().find(|m| self.same_shape(**m, *method))?;
                            // A method of an interface does not run in place of a class's.
                            (!self.is_interface(*t) || self.is_interface(*parent)).then_some(*same)
                        });
                        if let Some(near) = near {
                            // Kotlin says what may be left out where a method is first declared.
                            let least = |id: Id| self.func(id).map_or(usize::MAX, |f| f.least);
                            if !SHARP && near != *method && least(*method) < least(near) {
                                let held = shorter.entry(near).or_insert(usize::MAX);
                                *held = (*held).min(least(*method));
                            }
                            down.entry(*method).or_default().insert(near);
                            up.entry(near).or_default().insert(*method);
                        }
                    }
                }
            }
        }
        self.shorter = shorter;
        let list = |map: BTreeMap<Id, BTreeSet<Id>>| {
            let each = map.into_iter();
            each.map(|(id, all)| (id, all.into_iter().collect()))
                .collect()
        };
        self.replaced = list(down);
        self.replaces = list(up);
    }
}

/// Puts types in the place of type parameters.
fn put(ty: &Ty, names: &Names, depth: u32) -> Ty {
    if depth > 16 {
        return Ty::Unknown;
    }
    let all = |list: &[Ty]| list.iter().map(|t| put(t, names, depth + 1)).collect();
    match ty {
        Ty::Param(name, _) => names.get(name).cloned().unwrap_or_else(|| ty.clone()),
        Ty::Own(id, args) => Ty::Own(*id, all(args)),
        Ty::Ext(name, args) => Ty::Ext(name.clone(), all(args)),
        Ty::Tuple(args) => Ty::Tuple(all(args)),
        Ty::Fn(params, result) => Ty::Fn(all(params), Box::new(put(result, names, depth + 1))),
        _ => ty.clone(),
    }
}

/// A value of a library, of which nothing more is known.
fn outside() -> Ty {
    Ty::ext("?", Vec::new())
}

fn is_outside(ty: &Ty) -> bool {
    matches!(ty, Ty::Ext(name, _) if &**name == "?")
}

/// A value of a library whose type its name suggests: `JsonToken.END` is likely a `JsonToken`, `reader.nextToken()` some token.
fn hinted(name: &str) -> Ty {
    Ty::ext("?", vec![Ty::ext(name, Vec::new())])
}

/// `null`, where it is written as an argument.
const NULL: &str = "null@";

/// The last word of a name in humps: `Token` of `nextToken`.
fn last_word(name: &str) -> &str {
    let at = name.rfind(|c: char| c.is_ascii_uppercase()).unwrap_or(0);
    &name[at..]
}

impl<const SHARP: bool> Index for Classes<SHARP> {
    type Decl = Decl;

    fn read(path: &str, source: &str) -> (Decl, Vec<DefInfo>, Vec<Span>) {
        if kotlin::is_kotlin(path) {
            return kotlin::read(path, source);
        }
        let Some(tree) = tree(SHARP, source) else {
            return (Decl::default(), Vec::new(), Vec::new());
        };
        let mut reader = Reader::new(source, SHARP);
        reader.scan(tree.root_node(), None);
        (reader.decl, reader.infos, reader.spans)
    }

    fn link(files: &[Arc<Decl>], paths: &[String], _: &BTreeMap<String, String>) -> Self {
        let mut own = Self {
            files: files.to_vec(),
            ..Self::default()
        };
        // Types with type parameters are also found by their bare name where no other has it.
        type Bare = (Option<Id>, Arc<str>, Arc<str>, Id);
        let mut bare: Vec<Bare> = Vec::new();
        for (file, decl) in files.iter().enumerate() {
            let file = file as u32;
            own.everywhere
                .extend(decl.imports.iter().filter(|i| i.everywhere).cloned());
            if SHARP {
                let used = decl.imports.iter().map(|i| space_of(&i.path));
                own.used.extend(used);
            }
            for (position, ty) in decl.types.iter().enumerate() {
                let id = (file, ty.def);
                own.types.insert(id, position as u32);
                own.known.insert(ty.name.clone());
                let outer = ty
                    .outer
                    .map(|o| own.first((file, decl.types[o as usize].def)));
                let before = match outer {
                    Some(outer) => {
                        own.outer.insert(id, outer);
                        own.inner.entry(outer).or_default()
                    }
                    None => own.spaces.entry(ty.space.clone()).or_default(),
                };
                let key = keyed::<SHARP>(&ty.name, ty.generics.len());
                let first = *before.entry(key).or_insert(id);
                if SHARP && !ty.generics.is_empty() {
                    bare.push((outer, ty.space.clone(), ty.name.clone(), first));
                }
                if first != id && SHARP {
                    // Another part of a partial type.
                    own.whole.insert(id, first);
                    own.parts
                        .entry(first)
                        .or_insert_with(|| vec![first])
                        .push(id);
                }
            }
            for (position, func) in decl.funcs.iter().enumerate() {
                own.funcs.insert((file, func.def), position as u32);
            }
        }
        for (outer, space, name, id) in bare {
            let types = match outer {
                Some(outer) => own.inner.entry(outer).or_default(),
                None => own.spaces.entry(space).or_default(),
            };
            types.entry(name).or_insert(id);
        }
        if SHARP {
            let mut several = HashSet::new();
            for (name, id) in own.spaces.values().flatten() {
                if own
                    .alone
                    .insert(name.clone(), *id)
                    .is_some_and(|o| o != *id)
                {
                    several.insert(name.clone());
                }
            }
            own.alone.retain(|name, _| !several.contains(name));
        }
        for (file, decl) in files.iter().enumerate() {
            for func in &decl.funcs {
                let id = (file as u32, func.def);
                let Some(holder) = own.holder(id) else {
                    continue;
                };
                if func.marks.near {
                    continue;
                }
                let methods = own.methods.entry(holder).or_default();
                methods.entry(func.name.clone()).or_default().push(id);
                if func.marks.extends {
                    own.extensions
                        .entry(func.name.clone())
                        .or_default()
                        .push(id);
                }
            }
        }
        own.link_kotlin(paths);
        let mut above: Vec<(Id, Vec<Ty>)> = Vec::new();
        let firsts = own.types.keys().filter(|id| own.first(**id) == **id);
        for id in firsts {
            let (_, names) = own.this(*id);
            let mut parents = Vec::new();
            for piece in own.pieces(*id) {
                let at = At {
                    file: piece.0,
                    // A type is not in reach of its own parents' names while they are read.
                    inside: own.outer.get(id).copied().or(Some(*id)),
                };
                let supers = own.ty(piece).map(|t| &t.supers[..]).unwrap_or_default();
                for parent in supers {
                    let parent = own.resolve(parent, at, &names, 0);
                    if !matches!(&parent, Ty::Own(p, _) if p == id) && !parents.contains(&parent) {
                        parents.push(parent);
                    }
                }
            }
            above.push((*id, parents));
        }
        above.sort_unstable_by_key(|(id, _)| *id);
        for (id, parents) in &above {
            for parent in parents {
                if let Ty::Own(parent, _) = parent {
                    own.below.entry(own.first(*parent)).or_default().push(*id);
                }
            }
        }
        own.above = above.into_iter().collect();
        own.link_overrides();
        own.infer();
        own
    }

    fn sites(&self, file: u32, source: &str) -> Vec<Site> {
        if self.files.get(file as usize).is_some_and(|f| f.kotlin) {
            return kotlin::sites(self, file, source);
        }
        let Some(tree) = tree(SHARP, source) else {
            return Vec::new();
        };
        let mut reader = Reader::new(source, SHARP);
        reader.scan(tree.root_node(), None);
        let mut walk = walk::Walk::new(self, file, source, &reader);
        // Statements at the top of a C# file are the body of its program.
        for node in kids(tree.root_node()) {
            for child in kids(node) {
                if node.kind() == "global_statement" {
                    walk.announce(child);
                }
            }
        }
        for node in kids(tree.root_node()) {
            walk.top(node);
        }
        walk.sites
    }

    fn leads(&self, file: u32, name: &[&str]) -> Vec<Id> {
        let (Some(decl), Some(plain)) = (self.files.get(file as usize), name.last()) else {
            return Vec::new();
        };
        if !plain.starts_with(char::is_uppercase) {
            if !decl.kotlin {
                return Vec::new();
            }
            let tiers = self.free_functions(file, plain).into_iter();
            return tiers.take(2).find(|t| !t.is_empty()).unwrap_or_default();
        }
        let mut path: Vec<Arc<str>> = name.iter().map(|n| arc(n)).collect();
        // Names of nothing in the project are most of them.
        if !self.known.contains(*plain) && !decl.kotlin {
            return Vec::new();
        }
        let kinds = 0..=if SHARP { 3 } else { 0 };
        let kinds: Vec<Arc<str>> = kinds.map(|n| keyed::<SHARP>(&arc(plain), n)).collect();
        let types = decl.types.iter().map(|t| Some((file, t.def)));
        for inside in std::iter::once(None).chain(types) {
            let at = At { file, inside };
            for kind in &kinds {
                if let Some(last) = path.last_mut() {
                    *last = kind.clone();
                }
                let Named::Own(id) = self.find(&path, at, 0) else {
                    continue;
                };
                // Of a type in several parts, the one that is in the file with its name.
                let named = |id: &Id| {
                    let path = self.paths.get(id.0 as usize).map_or("", String::as_str);
                    let stem = path.rsplit('/').next().and_then(|f| f.rsplit_once('.'));
                    let stem = stem.map_or("", |(stem, _)| stem);
                    let last = stem.rsplit('.').next().unwrap_or(stem);
                    (stem != *plain, last != *plain, stem.len())
                };
                let part = self.pieces(id).into_iter().min_by_key(named);
                return vec![part.unwrap_or(id)];
            }
        }
        Vec::new()
    }

    fn replaces(&self, id: Id) -> Vec<Id> {
        self.replaces.get(&id).cloned().unwrap_or_default()
    }

    fn replaced_by(&self, id: Id) -> Vec<Id> {
        self.replaced.get(&id).cloned().unwrap_or_default()
    }

    fn implementors(&self, id: Id) -> Vec<Id> {
        let mut out = BTreeSet::new();
        let mut queue = VecDeque::from([self.first(id)]);
        while let Some(id) = queue.pop_front() {
            for next in self.below.get(&id).into_iter().flatten() {
                if out.insert(*next) {
                    queue.push_back(*next);
                }
            }
        }
        out.into_iter().collect()
    }

    fn aliases(&self, name: &str) -> Vec<Arc<str>> {
        self.other_names(name)
    }
}

/// How a call that reaches nothing of the project is told apart.
fn missing(methods: &Methods) -> Bound {
    if methods.outside && !methods.unknown {
        Bound::External
    } else {
        Bound::Unknown
    }
}
