//! C and C++: names through includes, namespaces, types and their bases, overloads by the arguments given.
//!
//! Macros are not expanded and templates not instantiated. What hides behind either is left open or, where the
//! project has no function of the name, taken for a library's.

mod library;
mod read;
mod walk;
mod ways;

use super::{
    arc, kids, parse, unify, Bound, DefInfo, Id, Index, Names, Site, Span, Ty, Written, MAX_ALIKE,
};
use read::{join, Func, Reader, Type};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use ways::{weigh, By, Held, Way};

pub(super) use read::Decl;

thread_local! {
    static C: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
    static CPP: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
}

const MAX_ABOVE: usize = 64;

/// A header does not say which of the two languages it is in.
fn is_cpp(path: &str, source: &str) -> bool {
    match path.rsplit_once('.').map(|(_, end)| end) {
        Some("c") => false,
        Some("h") => {
            let words = [
                "class ",
                "namespace",
                "template",
                "::",
                "public:",
                "virtual ",
            ];
            source.lines().any(|line| {
                let line = line.trim_start();
                !line.starts_with("//")
                    && !line.starts_with('*')
                    && words.iter().any(|w| line.contains(w))
            })
        }
        _ => true,
    }
}

fn tree(path: &str, source: &str) -> Option<tree_sitter::Tree> {
    let source = &codaris_syntax::plain_c(source);
    let read = |cpp: bool| match cpp {
        true => parse(&CPP, tree_sitter_cpp::LANGUAGE.into(), source),
        false => parse(&C, tree_sitter_c::LANGUAGE.into(), source),
    };
    let cpp = is_cpp(path, source);
    let first = read(cpp)?;
    // A C header with a `const char *template` reads better as what it is.
    if cpp && path.ends_with(".h") && first.root_node().has_error() {
        let other = read(false).filter(|other| unread(other) < unread(&first));
        return other.or(Some(first));
    }
    Some(first)
}

/// Bytes that a grammar could make nothing of, and tokens it had to add.
fn unread(tree: &tree_sitter::Tree) -> usize {
    let (mut sum, mut pending) = (0, vec![tree.root_node()]);
    while let Some(node) = pending.pop() {
        if node.is_error() || node.is_missing() {
            sum += 1 + node.end_byte() - node.start_byte();
        } else if node.has_error() {
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
    }
    sum
}

/// A function by its file and its place among those of the file: one that is only declared has no definition.
type Ref = (u32, u32);

/// Where a name is written: its file, and the namespace or type around it.
#[derive(Clone, Default)]
struct At {
    file: u32,
    space: Arc<str>,
    near: Arc<Vec<Near>>,
}

/// A `using` or a short name for a namespace that is written in a function, and counts only there.
#[derive(Clone)]
enum Near {
    /// `using namespace shelf;`
    All(Arc<str>),
    /// `using shelf::Book;`: the name, and the namespace or type it comes from.
    One(Arc<str>, Arc<str>),
    /// `namespace s = shelf;`
    Short(Arc<str>, Arc<str>),
}

enum Named {
    Own(Id),
    /// Another name for something that is no type of its own.
    Stands(Ty),
    Outside,
    Unknown,
}

#[derive(Default)]
struct Space {
    types: HashMap<Arc<str>, Vec<Id>>,
    funcs: HashMap<Arc<str>, Vec<Ref>>,
    aliases: HashMap<Arc<str>, Vec<Ref>>,
    values: HashMap<Arc<str>, Vec<Ref>>,
}

/// The arguments of a call.
#[derive(Clone, Debug, Default)]
struct Given {
    types: Vec<Ty>,
    held: Vec<Held>,
    /// `{1, 2}`: fills a type that has no constructor, without a call.
    braces: bool,
}

/// Functions of one name that can be meant, with what type parameters stand for.
#[derive(Default)]
struct Found {
    all: Vec<(Ref, Names)>,
    outside: bool,
    unknown: bool,
}

#[derive(Default)]
pub(super) struct Native {
    files: Vec<Arc<Decl>>,
    /// Names such as `const_reference`, where all types that have one mean the same by it.
    ways: HashMap<Arc<str>, Option<Way>>,
    paths: Vec<String>,
    edges: Vec<Vec<u32>>,
    /// Includes a header in quotes that is not there: the build makes it.
    short: Vec<bool>,
    /// Files that a file takes in, itself among them; worked out when first asked for.
    reach: Vec<OnceLock<Arc<HashSet<u32>>>>,
    types: HashMap<Id, u32>,
    by_def: HashMap<Id, Ref>,
    spaces: HashMap<Arc<str>, Space>,
    opened: HashMap<Arc<str>, Vec<(u32, Arc<str>)>>,
    /// Methods of a type, those written outside its braces too.
    members: HashMap<Id, HashMap<Arc<str>, Vec<Ref>>>,
    /// The type a function belongs to.
    holder: HashMap<Ref, Id>,
    /// The namespace of a function written as `shelf::open() {`, outside its braces.
    stands_in: HashMap<Ref, Arc<str>>,
    /// Where a function that is declared here is written out.
    written: HashMap<Ref, Ref>,
    /// Beside a function: the same one, written for other systems.
    twins: HashMap<Ref, Vec<Ref>>,
    declared: HashMap<Ref, Ref>,
    known_types: HashSet<Arc<str>>,
    known_funcs: HashSet<Arc<str>>,
    macros: HashSet<Arc<str>>,
    words: HashSet<Arc<str>>,
    /// Namespaces that a macro opens: what stands in them reads as if it stood outside.
    hidden: HashSet<Arc<str>>,
    above: HashMap<Id, Vec<Ty>>,
    below: HashMap<Id, Vec<Id>>,
    replaces: HashMap<Id, Vec<Id>>,
    replaced: HashMap<Id, Vec<Id>>,
}

/// `a::b::c`, `a::b`, `a`, and the global one.
fn around(space: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = space;
    while !rest.is_empty() {
        out.push(rest);
        rest = rest.rsplit_once("::").map_or("", |(before, _)| before);
    }
    out.push("");
    out
}

impl Native {
    fn ty(&self, id: Id) -> Option<&Type> {
        let at = *self.types.get(&id)?;
        self.files.get(id.0 as usize)?.types.get(at as usize)
    }

    fn func(&self, at: Ref) -> Option<&Func> {
        self.files.get(at.0 as usize)?.funcs.get(at.1 as usize)
    }

    fn path_of(&self, id: Id) -> Arc<str> {
        self.ty(id)
            .map_or_else(|| arc(""), |t| join(&t.space, &t.name))
    }

    /// Everything a file includes, directly or not.
    fn reach(&self, file: u32) -> Arc<HashSet<u32>> {
        let Some(cell) = self.reach.get(file as usize) else {
            return Arc::default();
        };
        let work = || {
            let mut seen = HashSet::from([file]);
            let mut queue = vec![file];
            while let Some(at) = queue.pop() {
                for next in &self.edges[at as usize] {
                    if seen.insert(*next) {
                        queue.push(*next);
                    }
                }
            }
            Arc::new(seen)
        };
        cell.get_or_init(work).clone()
    }

    fn sees(&self, from: u32, file: u32) -> bool {
        from == file || self.reach(from).contains(&file)
    }

    /// How many folders two files share.
    fn near(&self, a: u32, b: u32) -> usize {
        let (a, b) = (&self.paths[a as usize], &self.paths[b as usize]);
        let pairs = a.split('/').zip(b.split('/'));
        pairs.take_while(|(l, r)| l == r).count()
    }

    /// The one of several types of a name that a file means.
    fn chosen(&self, all: &[Id], from: u32) -> Option<Id> {
        let special = |id: &&Id| self.ty(**id).is_some_and(|t| t.special);
        let plain: Vec<Id> = all.iter().filter(|id| !special(id)).copied().collect();
        let all = if plain.is_empty() { all } else { &plain };
        let own = all.iter().find(|id| id.0 == from);
        let own = own.or_else(|| all.iter().find(|id| self.sees(from, id.0)));
        own.or_else(|| all.iter().max_by_key(|id| self.near(from, id.0)))
            .copied()
    }

    /// Namespaces that a `using namespace` opens to a place.
    fn opened(&self, file: u32, space: &str) -> Vec<Arc<str>> {
        let mut out: Vec<Arc<str>> = Vec::new();
        for around in around(space) {
            for (from, what) in self.opened.get(around).into_iter().flatten() {
                if self.sees(file, *from) && !out.contains(what) {
                    out.push(what.clone());
                }
            }
        }
        out
    }

    /// The same, with those opened in the function around a place.
    fn open_to(&self, at: &At) -> Vec<Arc<str>> {
        let near = at.near.iter().rev().filter_map(|n| match n {
            Near::All(space) => Some(space.clone()),
            _ => None,
        });
        let mut out: Vec<Arc<str>> = near.collect();
        out.extend(self.opened(at.file, &at.space));
        out
    }

    /// Namespaces a written path can mean, the nearest first.
    fn spaces_of(&self, path: &[Arc<str>], at: &At, depth: u32) -> Vec<Arc<str>> {
        let mut out: Vec<Arc<str>> = Vec::new();
        let Some(first) = path.first() else {
            return out;
        };
        let mut put = |space: Arc<str>| {
            if !out.contains(&space) {
                out.push(space);
            }
        };
        let whole = path.join("::");
        for near in at.near.iter().rev() {
            if let Near::Short(_, space) = near {
                if matches!(near, Near::Short(name, _) if *name == *first) {
                    let rest = path[1..]
                        .iter()
                        .fold(space.clone(), |all, part| join(&all, part));
                    if self.spaces.contains_key(&rest) {
                        put(rest);
                    }
                }
            }
        }
        for space in around(&at.space) {
            let full = join(space, &whole);
            if self.spaces.contains_key(&full) {
                put(full);
            }
            // `namespace fs = std::filesystem;`
            let named = self.spaces.get(space).and_then(|s| s.aliases.get(first));
            for at in named.into_iter().flatten().take(4) {
                let to = &self.files[at.0 as usize].aliases[at.1 as usize].to;
                if let (Written::Path(to, _), true) = (to, depth < 4) {
                    let mut whole = to.clone();
                    whole.extend(path[1..].iter().cloned());
                    if whole != path {
                        let place = At {
                            file: at.0,
                            space: arc(space),
                            ..At::default()
                        };
                        for space in self.spaces_of(&whole, &place, depth + 1) {
                            put(space);
                        }
                    }
                }
            }
        }
        for space in self.open_to(at) {
            let full = join(&space, &whole);
            if self.spaces.contains_key(&full) {
                put(full);
            }
        }
        if self.hidden.contains(first) {
            let rest = arc(&path[1..].join("::"));
            if self.spaces.contains_key(&rest) && !out.contains(&rest) {
                out.push(rest);
            }
        }
        out
    }

    /// The type that a name means where it is written.
    fn find(&self, path: &[Arc<str>], args: &[Ty], at: &At, depth: u32) -> Named {
        let Some((last, before)) = path.split_last() else {
            return Named::Unknown;
        };
        if depth > 12 {
            return Named::Unknown;
        }
        let spaces = match before {
            [] => {
                let mut all: Vec<Arc<str>> = around(&at.space).into_iter().map(arc).collect();
                // Types of a base are in reach too.
                for space in all.clone() {
                    for parent in self.bases_of(&space, at.file) {
                        all.push(self.path_of(parent));
                    }
                }
                all.extend(self.open_to(at));
                for near in at.near.iter() {
                    if let Near::One(name, space) = near {
                        if name == last {
                            all.insert(0, space.clone());
                        }
                    }
                }
                all
            }
            [first, ..] if first.is_empty() => vec![arc(&before[1..].join("::"))],
            before => {
                let mut all = self.spaces_of(before, at, 0);
                if let Named::Own(id) = self.find(before, &[], at, depth + 1) {
                    all.insert(0, self.path_of(id));
                    for parent in self.bases_of(&self.path_of(id), at.file) {
                        all.push(self.path_of(parent));
                    }
                }
                all
            }
        };
        // What the file takes in comes before all else that has the name.
        let strict = spaces.iter().map(|s| (s, true));
        for (space, strict) in strict.chain(spaces.iter().map(|s| (s, false))) {
            let Some(held) = self.spaces.get(space) else {
                continue;
            };
            let fits = |id: &Id| !strict || self.sees(at.file, id.0);
            if let Some(id) = held.types.get(last).and_then(|t| self.chosen(t, at.file)) {
                if fits(&id) {
                    return Named::Own(id);
                }
            }
            let all = held.aliases.get(last).into_iter().flatten();
            let seen = all.clone().find(|a| self.sees(at.file, a.0));
            if let Some(found) = seen.or_else(|| all.clone().next().filter(|_| !strict)) {
                let alias = &self.files[found.0 as usize].aliases[found.1 as usize];
                if matches!(&alias.to, Written::Path(to, _) if to[..] == *path) {
                    continue;
                }
                let place = At {
                    file: found.0,
                    space: space.clone(),
                    ..At::default()
                };
                let mut names = Names::new();
                for (name, given) in alias.generics.iter().zip(args) {
                    names.insert(name.clone(), given.clone());
                }
                let ty = self.resolve(&alias.to, &place, &names, depth + 1);
                return match ty {
                    Ty::Unknown => Named::Unknown,
                    ty => Named::Stands(ty),
                };
            }
        }
        match self.known_types.contains(last) && before.first().is_none_or(|b| &**b != "std") {
            true => Named::Unknown,
            false => Named::Outside,
        }
    }

    fn bases_of(&self, space: &str, from: u32) -> Vec<Id> {
        if space.is_empty() || self.above.is_empty() {
            return Vec::new();
        }
        let (before, name) = space.rsplit_once("::").unwrap_or(("", space));
        let all = self.spaces.get(before).and_then(|s| s.types.get(name));
        let Some(id) = all.and_then(|all| self.chosen(all, from)) else {
            return Vec::new();
        };
        let line = self.line(&Ty::Own(id, Vec::new())).into_iter().skip(1);
        line.filter_map(|t| match t {
            Ty::Own(id, _) => Some(id),
            _ => None,
        })
        .collect()
    }

    fn resolve(&self, written: &Written, at: &At, names: &Names, depth: u32) -> Ty {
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
                    if &**name == "*" || library::is_basic(name) {
                        return match &**name {
                            "auto" => Ty::Unknown,
                            _ => Ty::Ext(name.clone(), args.iter().map(one).collect()),
                        };
                    }
                } else if path.first().is_some_and(|p| names.contains_key(p)) {
                    // `T::value_type`
                    return Ty::Unknown;
                }
                let args: Vec<Ty> = args.iter().map(one).collect();
                match self.find(path, &args, at, depth) {
                    Named::Own(id) => Ty::Own(id, args),
                    Named::Stands(ty) => ty,
                    Named::Outside => match path.last() {
                        // `typedef CHAR_TYPE char_t;`, where the build says what it is.
                        Some(last) if path.len() == 1 && self.words.contains(last) => Ty::Unknown,
                        Some(last) => Ty::Ext(last.clone(), args),
                        None => Ty::Unknown,
                    },
                    Named::Unknown => Ty::Unknown,
                }
            }
            Written::Fn(params, result) => {
                Ty::Fn(params.iter().map(one).collect(), Box::new(one(result)))
            }
            _ => Ty::Unknown,
        }
    }

    /// What the type parameters of a type stand for.
    fn given(&self, id: Id, args: &[Ty]) -> Names {
        let own = self.ty(id).map(|t| &t.generics[..]).unwrap_or_default();
        own.iter()
            .enumerate()
            .map(|(at, name)| {
                let open = || Ty::Param(name.clone(), Vec::new());
                (name.clone(), args.get(at).cloned().unwrap_or_else(open))
            })
            .collect()
    }

    fn parents(&self, ty: &Ty) -> Vec<Ty> {
        match ty {
            Ty::Own(id, args) => {
                let names = self.given(*id, args);
                let above = self.above.get(id).into_iter().flatten();
                above.map(|t| put(t, &names, 0)).collect()
            }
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
                if !seen.insert(*id) {
                    continue;
                }
            }
            queue.extend(self.parents(&ty));
            out.push(ty);
        }
        out
    }

    /// Methods of a name on a value, the nearest type that has any.
    fn methods(&self, ty: &Ty, name: &str) -> Found {
        let mut out = Found::default();
        // `using Base::name;` keeps those of the types above in reach.
        let mut more = true;
        for one in self.line(ty) {
            match &one {
                Ty::Own(id, args) => {
                    let own = self.members.get(id).and_then(|m| m.get(name));
                    let Some(own) = own.filter(|_| more) else {
                        continue;
                    };
                    let within = self.spaces.get(&self.path_of(*id));
                    more = within.is_some_and(|s| s.aliases.contains_key(name));
                    let names = self.given(*id, args);
                    out.all.extend(own.iter().map(|r| (*r, names.clone())));
                }
                Ty::Ext(..) | Ty::Fn(..) | Ty::Tuple(_) | Ty::Record(..) => out.outside = true,
                Ty::Param(..) | Ty::Unknown => out.unknown = true,
            }
        }
        out
    }

    fn field(&self, ty: &Ty, name: &str) -> Option<(Ty, Way)> {
        for one in self.line(ty) {
            let Ty::Own(id, args) = &one else { continue };
            let Some(own) = self.ty(*id) else { continue };
            if let Some((_, written, way)) = own.fields.iter().find(|f| &*f.0 == name) {
                let at = At {
                    file: id.0,
                    space: self.path_of(*id),
                    ..At::default()
                };
                let ty = self.resolve(written, &at, &self.given(*id, args), 0);
                return Some((ty, *way));
            }
        }
        None
    }

    /// Functions of a name in one namespace that a file can call.
    fn funcs_in(&self, space: &str, name: &str, from: u32) -> Vec<Ref> {
        let Some(held) = self.spaces.get(space) else {
            return Vec::new();
        };
        let mut all: Vec<Ref> = held.funcs.get(name).cloned().unwrap_or_default();
        // `using detail::write;`
        for at in held.aliases.get(name).into_iter().flatten() {
            let alias = &self.files[at.0 as usize].aliases[at.1 as usize];
            if let (Written::Path(path, _), true) = (&alias.to, self.sees(from, at.0)) {
                if let Some((_, before)) = path.split_last().filter(|(_, b)| !b.is_empty()) {
                    let place = At {
                        file: at.0,
                        space: arc(space),
                        ..At::default()
                    };
                    for target in self.spaces_of(before, &place, 0) {
                        if &*target != space {
                            let own = self.spaces.get(&target).and_then(|s| s.funcs.get(name));
                            all.extend(own.into_iter().flatten());
                        }
                    }
                }
            }
        }
        self.reachable(all, from)
    }

    /// Those of several functions of one name that a file sees.
    fn reachable(&self, all: Vec<Ref>, from: u32) -> Vec<Ref> {
        let local = |r: &Ref| self.func(*r).is_some_and(|f| f.marks.local);
        let mut seen: Vec<Ref> = Vec::new();
        for one in &all {
            if seen.len() > MAX_ALIKE {
                return Vec::new();
            }
            if self.sees(from, one.0) {
                // A declaration stands for where the function is written out.
                let to = self.written.get(one).copied();
                let to = to.unwrap_or(*one);
                if !seen.contains(&to) {
                    seen.push(to);
                }
            }
        }
        // Of several files that each have their own, the program's is the one written nearest.
        let own: Vec<Ref> = seen.iter().filter(|r| r.0 == from).copied().collect();
        if own.iter().any(|r| local(r) && !self.is_away(*r)) {
            seen.retain(|r| r.0 == from || !local(r));
        }
        // Written in the calling file itself, and not kept to it: a stand-in for a system without one.
        let stand_in = |r: &Ref| {
            let own = self.func(*r);
            own.is_some_and(|f| library::is_system(&f.name) && f.marks.body && f.space.is_empty())
                && !local(r)
                && !self.declared.contains_key(r)
        };
        if !seen.is_empty() {
            let system = |r: &Ref| self.func(*r).is_some_and(|f| library::is_system(&f.name));
            seen.retain(|r| !stand_in(r) && !(self.is_away(*r) && system(r)));
            // What stands in where a name is set gives way to what is there without it.
            let count = |r: &Ref| self.func(*r).map_or(0, |f| f.params.len());
            let here: Vec<usize> = seen
                .iter()
                .filter(|r| !self.is_away(**r))
                .map(count)
                .collect();
            seen.retain(|r| !self.is_away(*r) || !here.contains(&count(r)));
            return seen;
        }
        if all.iter().any(stand_in) {
            return Vec::new();
        }
        // Not declared where it can be seen: a header that is made by the build, or none at all.
        let open: Vec<Ref> = all.into_iter().filter(|r| !local(r)).collect();
        let mut open: Vec<Ref> = open
            .into_iter()
            .map(|r| self.written.get(&r).copied().unwrap_or(r))
            .collect();
        open.sort_unstable();
        open.dedup();
        if open.iter().any(|r| !self.is_away(*r)) {
            open.retain(|r| !self.is_away(*r));
        }
        let most = open.iter().map(|r| self.near(from, r.0)).max();
        // One of a far corner of the project is less likely meant than a library's.
        let least = usize::from(self.paths[from as usize].contains('/'));
        // Unless a header is missing that could say so, and the program has one function of that name.
        let missing = || {
            self.reach(from)
                .iter()
                .any(|f| self.short.get(*f as usize) == Some(&true))
        };
        let least = if open.len() == 1 && least > 0 && missing() {
            0
        } else {
            least
        };
        open.retain(|r| Some(self.near(from, r.0)) == most && most >= Some(least));
        let shapes = open.iter().filter_map(|r| self.func(*r));
        let one_file = open.iter().map(|r| r.0).collect::<HashSet<_>>().len() == 1;
        match one_file && shapes.clone().all(|f| f.marks.body) {
            true => open,
            false => Vec::new(),
        }
    }

    /// Functions that a bare name can mean, from the innermost namespace outwards.
    fn plain(&self, name: &str, at: &At, args: &[Ty]) -> Vec<Ref> {
        let mut found = Vec::new();
        for near in at.near.iter().rev() {
            if let Near::One(used, space) = near {
                if &**used == name {
                    found.extend(self.funcs_in(space, name, at.file));
                }
            }
        }
        for space in around(&at.space) {
            if !found.is_empty() {
                break;
            }
            found = self.funcs_in(space, name, at.file);
            if !found.is_empty() {
                break;
            }
        }
        for space in self.open_to(at) {
            for one in self.funcs_in(&space, name, at.file) {
                if !found.contains(&one) {
                    found.push(one);
                }
            }
        }
        // Namespaces of the arguments are looked through too.
        for ty in args {
            let mut ty = ty;
            while let Ty::Ext(star, inner) = ty {
                match inner.first().filter(|_| &**star == "*") {
                    Some(inner) => ty = inner,
                    None => break,
                }
            }
            if let Ty::Own(id, _) = ty {
                let space = self.ty(*id).map(|t| t.space.clone()).unwrap_or_default();
                if !space.is_empty() {
                    for one in self.funcs_in(&space, name, at.file) {
                        if !found.contains(&one) {
                            found.push(one);
                        }
                    }
                }
            }
        }
        found
    }

    fn at_of(&self, func: Ref) -> At {
        let own = self.func(func);
        let space = match self.holder.get(&func) {
            Some(holder) => self.path_of(*holder),
            None => match self.stands_in.get(&func) {
                Some(space) => space.clone(),
                None => own.map(|f| f.space.clone()).unwrap_or_default(),
            },
        };
        At {
            file: func.0,
            space,
            ..At::default()
        }
    }

    fn param(&self, func: Ref, index: usize, names: &Names) -> Ty {
        let Some(own) = self.func(func) else {
            return Ty::Unknown;
        };
        let last = own.params.len().saturating_sub(1);
        let ty = own.params.get(index.min(last));
        ty.map_or(Ty::Unknown, |w| {
            self.resolve(w, &self.at_of(func), names, 0)
        })
    }

    /// Can a value of this type be made from another where nothing asks for it by name?
    fn turns_into(&self, given: &Ty, id: Id, names: &Names) -> bool {
        let name = self.ty(id).map(|t| t.name.clone());
        let own = name.and_then(|n| self.members.get(&id)?.get(&n));
        own.into_iter().flatten().any(|r| {
            let Some(func) = self.func(*r) else {
                return false;
            };
            if func.least > 1 || func.params.is_empty() && !func.any || func.marks.explicit {
                return false;
            }
            let mut names = names.clone();
            for name in &func.generics {
                names.insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
            }
            // One such step is allowed, not two.
            match self.param(*r, 0, &names) {
                Ty::Own(other, _) => {
                    let line = self.line(given);
                    line.iter()
                        .any(|t| matches!(t, Ty::Own(o, _) if *o == other))
                        && other != id
                }
                wanted => self.fits(given, &wanted).is_some(),
            }
        })
    }

    /// How well an argument fits a parameter; `None` where it cannot.
    fn fits(&self, given: &Ty, wanted: &Ty) -> Option<u32> {
        match (given, wanted) {
            (Ty::Unknown, _) => Some(0),
            // A type that was not understood may fit as well as any.
            (_, Ty::Unknown) => Some(1),
            (_, Ty::Param(..)) => Some(3),
            (Ty::Param(..), _) => Some(0),
            (Ty::Own(a, own), Ty::Own(b, theirs)) if a == b => {
                let other = own
                    .iter()
                    .zip(theirs)
                    .any(|(a, b)| settled(a) && settled(b) && a != b);
                (!other).then_some(4)
            }
            (Ty::Own(..), Ty::Own(b, args)) => {
                let line = self.line(given);
                if line.iter().any(|t| matches!(t, Ty::Own(id, _) if id == b)) {
                    return Some(3);
                }
                let open = line.contains(&Ty::Unknown)
                    || self.turns_into(given, *b, &self.given(*b, args));
                open.then_some(0)
            }
            (Ty::Ext(star, a), Ty::Ext(other, b)) if &**star == "*" && star == other => {
                match (a.first(), b.first()) {
                    (Some(Ty::Unknown) | None, _) | (_, Some(Ty::Unknown) | None) => Some(1),
                    (_, Some(Ty::Param(..))) => Some(3),
                    (Some(a), Some(b)) if a == b => Some(4),
                    (_, Some(Ty::Ext(void, _))) if &**void == "void" => Some(1),
                    (Some(a @ Ty::Own(..)), Some(b @ Ty::Own(id, _))) => {
                        let same = matches!(a, Ty::Own(o, _) if o == id);
                        let above = self.line(a);
                        let above = above.iter().any(|t| matches!(t, Ty::Own(o, _) if o == id));
                        let _ = b;
                        match (same, above) {
                            (true, _) => Some(4),
                            (_, true) => Some(3),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            (Ty::Own(id, _), Ty::Ext(name, _)) => {
                if library::is_number(name) {
                    let choice = self.ty(*id).is_some_and(|t| t.choice);
                    let turns = self.members.get(id);
                    let turns = turns.is_some_and(|m| m.keys().any(|k| k.starts_with("operator ")));
                    return (choice || turns).then_some(0);
                }
                if library::is_text(name) || library::holds_items(name) {
                    let turns = self.line(given).iter().any(|t| match t {
                        Ty::Own(id, _) => self
                            .members
                            .get(id)
                            .is_some_and(|m| m.keys().any(|k| k.starts_with("operator "))),
                        Ty::Ext(..) | Ty::Fn(..) | Ty::Tuple(_) | Ty::Record(..) => false,
                        Ty::Param(..) | Ty::Unknown => true,
                    });
                    return turns.then_some(0);
                }
                (&**name != "*").then_some(0)
            }
            (_, Ty::Own(id, args)) => self
                .turns_into(given, *id, &self.given(*id, args))
                .then_some(0),
            (Ty::Ext(a, _), Ty::Ext(b, _)) => match a == b {
                true => Some(4),
                false => library::converts(a, b),
            },
            (Ty::Fn(own, _), Ty::Ext(name, args)) => match (&**name, args.first()) {
                ("*", _) => Some(1),
                (name, _) if library::is_number(name) => None,
                ("function" | "move_only_function" | "function_ref", Some(Ty::Fn(asked, _))) => {
                    (own.len() == asked.len()).then_some(2)
                }
                _ if library::is_text(name) || library::holds_items(name) => None,
                _ => Some(1),
            },
            (Ty::Fn(a, _), Ty::Fn(b, _)) => (a.len() == b.len()).then_some(3),
            _ => Some(0),
        }
    }

    /// Those of `found` that a call with these arguments can mean, on a value held as `on`.
    fn pick(&self, mut found: Vec<(Ref, Names)>, given: &Given, on: Held) -> Vec<(Ref, Names)> {
        // What stands in where a name is set gives way to what is there without it.
        let count = |r: &Ref| self.func(*r).map_or(0, |f| f.params.len());
        let here = found.iter().filter(|(r, _)| !self.is_away(*r));
        let here: Vec<usize> = here.map(|(r, _)| count(r)).collect();
        found.retain(|(r, _)| !self.is_away(*r) || !here.contains(&count(r)));
        let picked = self.best(&found, given, on, true);
        match picked.is_empty() {
            // What was understood of `const` and `&` may be wrong; the types count more.
            true => self.best(&found, given, on, false),
            false => picked,
        }
    }

    fn best(
        &self,
        found: &[(Ref, Names)],
        given: &Given,
        on: Held,
        strict: bool,
    ) -> Vec<(Ref, Names)> {
        let count = given.types.len();
        let mut best: Vec<(Ref, Names)> = Vec::new();
        let mut most = (0, 0, false, false);
        for (at, names) in found {
            let Some(func) = self.func(*at) else { continue };
            if strict && (func.marks.gone || func.marks.special && found.len() > 1) {
                continue;
            }
            // Defaults stand where a function is declared.
            let first = self.declared.get(at).and_then(|d| self.func(*d));
            let least = first.map_or(func.least, |f| f.least.min(func.least));
            let any = func.any || first.is_some_and(|f| f.any);
            if count < least || count > func.params.len() && !any {
                continue;
            }
            let mut names = names.clone();
            for name in &func.generics {
                names.insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
            }
            let mut score = Some(0);
            let mut ways = match (func.marks.steady, on.steady) {
                (false, Some(true)) if !func.marks.fixed && !func.marks.makes => None,
                (false, Some(false)) => Some(2),
                _ => Some(1),
            };
            match (func.marks.on, on.stays) {
                (By::Right, Some(true)) => ways = None,
                (By::Left, Some(false)) if !func.marks.steady => ways = None,
                (By::Right, Some(false)) | (By::Left, Some(true)) => {
                    ways = ways.map(|w| w + 1);
                }
                _ => {}
            }
            for (index, ty) in given.types.iter().enumerate() {
                let wanted = self.param(*at, index, &names);
                score = score.zip(self.fits(ty, &wanted)).map(|(a, b)| a + b);
                let way = self.way_of(func, index);
                let bare = matches!(&wanted, Ty::Param(name, _) if func.generics.contains(name));
                let pointer = matches!(&wanted, Ty::Ext(star, _) if &**star == "*");
                let held = given.held.get(index).copied().unwrap_or_default();
                let fit = weigh(way, held, pointer, bare);
                ways = ways.zip(fit).map(|(a, b)| a + b);
            }
            let Some(score) = score else { continue };
            let ways = match (ways, strict) {
                (Some(ways), true) => ways,
                (None, true) => continue,
                (_, false) => 0,
            };
            // One written for these types before a template, and either before `...`.
            let score = (score, ways, func.generics.is_empty(), !any);
            if best.is_empty() || score > most {
                most = score;
                best = vec![(*at, names)];
            } else if score == most {
                best.push((*at, names));
            }
        }
        best
    }

    /// How a parameter is declared, also where `reference` or another name says it.
    fn way_of(&self, func: &Func, index: usize) -> Way {
        let index = index.min(func.ways.len().saturating_sub(1));
        let way = func.ways.get(index).copied().unwrap_or_default();
        func.params
            .get(index)
            .map_or(way, |ty| self.named_way(way, ty))
    }

    fn named_way(&self, way: Way, ty: &Written) -> Way {
        match ty {
            Written::Path(path, _) if way == Way::default() => {
                let named = path.last().and_then(|n| self.ways.get(n));
                named.copied().flatten().unwrap_or(way)
            }
            _ => way,
        }
    }

    /// What an operator of a type gives for a value held this way.
    fn applied(&self, on: &Ty, held: Held, name: &str) -> Option<(Ty, Held)> {
        let found = self.methods(on, name).all;
        let steady = |r: &&(Ref, Names)| {
            let own = self.func(r.0).is_some_and(|f| f.marks.steady);
            held.steady.is_none_or(|s| s == own)
        };
        let (at, names) = found.iter().find(steady).or_else(|| found.first())?;
        let ty = self.returned(*at, names, &[], &[]);
        Some((ty, self.held_after(&[(*at, Names::new())])))
    }

    /// What is known of the value that any of these functions gives back.
    fn held_after(&self, picked: &[(Ref, Names)]) -> Held {
        let each = picked.iter().map(|(at, _)| match self.func(*at) {
            Some(f) if f.marks.makes => Held::MADE,
            Some(f) if f.result != Written::Unknown => {
                let mut held = Held::given_back(self.named_way(f.back, &f.result));
                let open = |name: &Arc<str>| f.generics.contains(name);
                let named = matches!(&f.result, Written::Path(path, _) if path.len() == 1 && (open(&path[0]) || &*path[0] == "auto"));
                if named {
                    held.steady = held.steady.filter(|s| *s);
                }
                held
            }
            _ => Held::default(),
        });
        each.reduce(Held::or).unwrap_or_default()
    }

    fn returned(&self, at: Ref, names: &Names, explicit: &[Ty], args: &[Ty]) -> Ty {
        let Some(func) = self.func(at) else {
            return Ty::Unknown;
        };
        if func.marks.makes {
            return self.holder.get(&at).map_or(Ty::Unknown, |id| {
                let own = self.ty(*id).map(|t| &t.generics[..]).unwrap_or_default();
                let args = own.iter().map(|g| names.get(g).cloned());
                Ty::Own(*id, args.map(|a| a.unwrap_or(Ty::Unknown)).collect())
            });
        }
        let mut names = names.clone();
        if !func.generics.is_empty() {
            let mut open = names.clone();
            for name in &func.generics {
                open.insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
            }
            let mut found = Names::new();
            for (name, given) in func.generics.iter().zip(explicit) {
                found.insert(name.clone(), given.clone());
            }
            for (index, given) in args.iter().enumerate() {
                self.learn(&self.param(at, index, &open), given, &mut found);
            }
            for name in &func.generics {
                let ty = found.remove(name).unwrap_or(Ty::Unknown);
                names.insert(name.clone(), ty);
            }
        }
        self.resolve(&func.result, &self.at_of(at), &names, 0)
    }

    /// Lays a parameter's type over an argument's, also through the types above it.
    fn learn(&self, wanted: &Ty, given: &Ty, found: &mut Names) {
        if let (Ty::Own(id, _), Ty::Own(other, _)) = (wanted, given) {
            if id != other {
                let same = |t: &Ty| matches!(t, Ty::Own(o, _) if o == id);
                if let Some(parent) = self.line(given).into_iter().find(same) {
                    unify(wanted, &parent, found);
                }
                return;
            }
        }
        unify(wanted, given, found);
    }

    /// Two functions with parameters of the same types, as they are written.
    fn same_shape(&self, a: Ref, b: Ref) -> bool {
        fn last(ty: &Written, generics: &[Arc<str>]) -> Option<(Arc<str>, u32)> {
            let (mut ty, mut stars) = (ty, 0);
            loop {
                let Written::Path(path, args) = ty else {
                    return None;
                };
                let name = path.last()?.clone();
                if let ("*", [inner]) = (&*name, &args[..]) {
                    (ty, stars) = (inner, stars + 1);
                    continue;
                }
                return (!generics.contains(&name)).then_some((name, stars));
            }
        }
        let (Some(left), Some(right)) = (self.func(a), self.func(b)) else {
            return false;
        };
        left.params.len() == right.params.len()
            && left.any == right.any
            && left.params.iter().zip(&right.params).all(|(l, r)| {
                let (l, r) = (last(l, &left.generics), last(r, &right.generics));
                l.is_none() || r.is_none() || l == r
            })
    }

    /// Whether `const`, `&` and `&&` stand in the same places of two functions of one shape.
    fn same_ways(&self, a: Ref, b: Ref) -> bool {
        let (Some(left), Some(right)) = (self.func(a), self.func(b)) else {
            return false;
        };
        let all = left.ways.iter().zip(&right.ways).zip(&left.params);
        left.marks.steady == right.marks.steady
            && all.into_iter().all(|((l, r), ty)| {
                let star = matches!(ty, Written::Path(path, _) if &*path[0] == "*");
                l.by == r.by && (l.steady == r.steady || l.by == By::Value && !star)
            })
    }

    /// Joins what is declared in one place and written out in another.
    fn join_declared(&mut self) {
        let mut pairs: Vec<(Ref, Ref)> = Vec::new();
        let mut twins: Vec<(Ref, Vec<Ref>)> = Vec::new();
        // Free functions, by namespace and name.
        for space in self.spaces.values() {
            for all in space.funcs.values() {
                let bodies: Vec<Ref> = all.iter().filter(|r| self.has_body(**r)).copied().collect();
                for one in all.iter().filter(|r| !self.has_body(**r)) {
                    let own = |r: &&Ref| {
                        let local = self.func(**r).is_some_and(|f| f.marks.local);
                        !local || r.0 == one.0 || self.sees(r.0, one.0)
                    };
                    let near: Vec<Ref> = bodies.iter().filter(own).copied().collect();
                    if let Some(to) = self.match_of(*one, &near) {
                        let twin = |r: &&Ref| **r != to && self.is_away(**r);
                        let twin = |r: &&Ref| twin(r) && self.same_shape(to, **r);
                        twins.push((to, near.iter().filter(twin).copied().collect()));
                        pairs.push((*one, to));
                    }
                }
            }
        }
        twins.retain(|(_, all): &(Ref, Vec<Ref>)| !all.is_empty());
        self.twins.extend(twins);
        for all in self.members.values().flat_map(HashMap::values) {
            let outside: Vec<Ref> = all
                .iter()
                .filter(|r| self.func(**r).is_some_and(|f| f.owner.is_none()))
                .copied()
                .collect();
            for one in all.iter().filter(|r| !self.has_body(**r)) {
                if let Some(to) = self.match_of(*one, &outside) {
                    pairs.push((*one, to));
                }
            }
        }
        for (from, to) in pairs {
            self.written.insert(from, to);
            let before = self.declared.get(&to).and_then(|r| self.func(*r));
            let least = self.func(from).map_or(usize::MAX, |f| f.least);
            if before.is_none_or(|f| f.least > least) {
                self.declared.insert(to, from);
            }
        }
        // A method that is written out elsewhere counts once.
        let written = &self.written;
        for held in self.members.values_mut().flat_map(HashMap::values_mut) {
            held.retain(|r| !written.contains_key(r));
        }
    }

    fn has_body(&self, at: Ref) -> bool {
        self.func(at).is_some_and(|f| f.marks.body)
    }

    fn match_of(&self, one: Ref, bodies: &[Ref]) -> Option<Ref> {
        let count = self.func(one)?.params.len();
        let same = |r: &&Ref| self.same_shape(one, **r);
        let alike: Vec<Ref> = bodies.iter().filter(same).copied().collect();
        // `struct sockaddr *` here may be `uv_addr_t *` there: the only one of its length will do.
        let alike = if alike.iter().all(|r| self.is_away(*r)) {
            let counts = |r: &&Ref| self.func(**r).is_some_and(|f| f.params.len() == count);
            let here = |r: &&Ref| counts(r) && !self.is_away(**r);
            let mut all: Vec<Ref> = bodies.iter().filter(here).copied().collect();
            if all.is_empty() && alike.is_empty() {
                all = bodies.iter().filter(counts).copied().collect();
            }
            match all.len() {
                1 => all,
                _ if alike.is_empty() => return None,
                _ => alike,
            }
        } else {
            alike
        };
        let ways = |r: &&Ref| self.same_ways(one, **r);
        let exact: Vec<Ref> = alike.iter().filter(ways).copied().collect();
        let alike = match exact.is_empty() {
            true => alike,
            false => exact,
        };
        // Several programs in one project may each have their own.
        let near = |r: &&Ref| {
            let sees = usize::from(self.sees(r.0, one.0));
            (!self.is_away(**r), sees, self.near(one.0, r.0))
        };
        alike.iter().rev().max_by_key(near).copied()
    }

    /// Is it written for another system than this one?
    fn is_away(&self, at: Ref) -> bool {
        self.func(at).is_some_and(|f| f.marks.away)
    }

    fn link_overrides(&mut self) {
        let (mut down, mut up) = (
            BTreeMap::<Id, BTreeSet<Id>>::new(),
            BTreeMap::<Id, BTreeSet<Id>>::new(),
        );
        for id in self.above.keys() {
            let line = self.line(&Ty::Own(*id, Vec::new()));
            for parent in line.iter().skip(1) {
                let Ty::Own(parent, _) = parent else { continue };
                let (Some(own), Some(theirs)) = (self.members.get(id), self.members.get(parent))
                else {
                    continue;
                };
                for (name, theirs) in theirs {
                    for method in theirs.iter().filter(|r| self.is_open(**r)) {
                        let own = own.get(name).into_iter().flatten();
                        for near in own.filter(|r| self.same_shape(**r, *method)) {
                            if let (Some(from), Some(to)) = (self.id_of(*method), self.id_of(*near))
                            {
                                down.entry(from).or_default().insert(to);
                                up.entry(to).or_default().insert(from);
                            }
                        }
                    }
                }
            }
        }
        let list = |map: BTreeMap<Id, BTreeSet<Id>>| {
            let each = map.into_iter();
            each.map(|(id, all)| (id, all.into_iter().collect()))
                .collect()
        };
        self.replaced = list(down);
        self.replaces = list(up);
    }

    fn is_open(&self, at: Ref) -> bool {
        let open = |r: Ref| self.func(r).is_some_and(|f| f.marks.open);
        open(at) || self.declared.get(&at).is_some_and(|d| open(*d))
    }

    /// The definition of a function; one that is only declared in a header has none.
    fn id_of(&self, at: Ref) -> Option<Id> {
        Some((at.0, self.func(at)?.def?))
    }

    fn join_includes(&mut self, paths: &[String]) {
        let mut by_name: HashMap<&str, Vec<u32>> = HashMap::new();
        for (at, path) in paths.iter().enumerate() {
            let name = path.rsplit('/').next().unwrap_or(path);
            by_name.entry(name).or_default().push(at as u32);
        }
        let numbers: HashMap<&str, u32> = paths
            .iter()
            .enumerate()
            .map(|(at, p)| (p.as_str(), at as u32))
            .collect();
        for (at, decl) in self.files.iter().enumerate() {
            let folder = paths[at].rsplit_once('/').map_or("", |(before, _)| before);
            let mut out = Vec::new();
            for include in &decl.includes {
                let mut place: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
                let mut tail: Vec<&str> = Vec::new();
                for part in include.split('/') {
                    match part {
                        "." | "" => {}
                        ".." => {
                            place.pop();
                            tail.pop();
                        }
                        part => {
                            place.push(part);
                            tail.push(part);
                        }
                    }
                }
                if let Some(found) = numbers.get(place.join("/").as_str()) {
                    out.push(*found);
                    continue;
                }
                let tail = tail.join("/");
                let name = tail.rsplit('/').next().unwrap_or(&tail);
                let fits = |f: &&u32| {
                    let path = &paths[**f as usize];
                    let rest = path.strip_suffix(tail.as_str());
                    rest.is_some_and(|r| r.is_empty() || r.ends_with('/'))
                };
                let all = by_name.get(name).into_iter().flatten().filter(fits);
                // Of several as near, the one in the folder that headers are taken from, not a copy of it.
                let usual = |f: &u32| {
                    let root = paths[*f as usize].strip_suffix(tail.as_str()).unwrap_or("");
                    let usual = root.split('/').any(|p| matches!(p, "include" | "src"));
                    (usual || root.is_empty(), std::cmp::Reverse(root.len()))
                };
                let all = all.max_by_key(|f| (self.near(at as u32, **f), usual(f)));
                out.extend(all);
            }
            self.edges[at] = out;
            let found = |own: &Arc<str>| {
                let name = own.rsplit('/').next().unwrap_or(own);
                by_name.contains_key(name)
            };
            self.short.push(!decl.own_includes.iter().all(found));
        }
    }
}

/// Is a type known through and through?
fn settled(ty: &Ty) -> bool {
    match ty {
        Ty::Own(_, args) | Ty::Ext(_, args) => args.iter().all(settled),
        _ => false,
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
        Ty::Fn(params, result) => Ty::Fn(all(params), Box::new(put(result, names, depth + 1))),
        ty => ty.clone(),
    }
}

impl Index for Native {
    type Decl = Decl;

    fn read(path: &str, source: &str) -> (Decl, Vec<DefInfo>, Vec<Span>) {
        let Some(tree) = tree(path, source) else {
            return Default::default();
        };
        let mut reader = Reader::new(path, source);
        if tree.root_node().has_error() && source.contains("namespace") {
            reader.trust_braces(&codaris_syntax::plain_c(source));
        }
        reader.file(tree.root_node());
        (reader.decl, reader.infos, reader.spans)
    }

    fn link(files: &[Arc<Decl>], paths: &[String], _: &BTreeMap<String, String>) -> Self {
        let mut own = Native {
            files: files.to_vec(),
            paths: paths.to_vec(),
            edges: vec![Vec::new(); files.len()],
            reach: files.iter().map(|_| OnceLock::new()).collect(),
            ..Self::default()
        };
        own.join_includes(paths);
        let mut through: Vec<Ref> = Vec::new();
        for (file, decl) in files.iter().enumerate() {
            let file = file as u32;
            own.macros.extend(decl.macros.iter().cloned());
            own.words.extend(decl.words.iter().cloned());
            own.hidden.extend(decl.hidden.iter().cloned());
            for space in &decl.spaces {
                own.spaces.entry(space.clone()).or_default();
            }
            for (at, ty) in decl.types.iter().enumerate() {
                let id = (file, ty.def);
                own.types.insert(id, at as u32);
                own.known_types.insert(ty.name.clone());
                let space = own.spaces.entry(ty.space.clone()).or_default();
                space.types.entry(ty.name.clone()).or_default().push(id);
                own.spaces.entry(join(&ty.space, &ty.name)).or_default();
            }
            for (at, alias) in decl.aliases.iter().enumerate() {
                let space = own.spaces.entry(alias.space.clone()).or_default();
                let all = space.aliases.entry(alias.name.clone()).or_default();
                all.push((file, at as u32));
                let way = own.ways.entry(alias.name.clone());
                let way = way.or_insert(Some(alias.way));
                *way = way.filter(|w| *w == alias.way);
            }
            for (at, (space, name, _)) in decl.values.iter().enumerate() {
                let space = own.spaces.entry(space.clone()).or_default();
                let all = space.values.entry(name.clone()).or_default();
                all.push((file, at as u32));
            }
            for (at, func) in decl.funcs.iter().enumerate() {
                let at = (file, at as u32);
                own.known_funcs.insert(func.name.clone());
                if let Some(def) = func.def {
                    own.by_def.insert((file, def), at);
                }
                match func.owner {
                    Some(owner) => {
                        let holder = (file, decl.types[owner as usize].def);
                        own.holder.insert(at, holder);
                        let all = own.members.entry(holder).or_default();
                        all.entry(func.name.clone()).or_default().push(at);
                    }
                    None if func.through.is_empty() => {
                        let space = own.spaces.entry(func.space.clone()).or_default();
                        space.funcs.entry(func.name.clone()).or_default().push(at);
                    }
                    None => through.push(at),
                }
            }
        }
        for (file, decl) in files.iter().enumerate() {
            for (space, path) in &decl.opened {
                let at = At {
                    file: file as u32,
                    space: space.clone(),
                    ..At::default()
                };
                for what in own.spaces_of(path, &at, 0).into_iter().take(1) {
                    let all = own.opened.entry(space.clone()).or_default();
                    all.push((file as u32, what));
                }
            }
        }
        // `int Shelf::count() { … }` belongs to the type, or to a namespace of that name.
        for at in through {
            let Some(func) = own.func(at) else { continue };
            let place = At {
                file: at.0,
                space: func.space.clone(),
                ..At::default()
            };
            let name = func.name.clone();
            match own.find(&func.through, &[], &place, 0) {
                Named::Own(id) => {
                    own.holder.insert(at, id);
                    let all = own.members.entry(id).or_default();
                    all.entry(name).or_default().push(at);
                }
                _ => {
                    let space = own.spaces_of(&func.through, &place, 0).into_iter().next();
                    let space = space.unwrap_or_else(|| arc(&func.through.join("::")));
                    own.stands_in.insert(at, space.clone());
                    let space = own.spaces.entry(space).or_default();
                    space.funcs.entry(name).or_default().push(at);
                }
            }
        }
        own.join_declared();
        let mut above: Vec<(Id, Vec<Ty>)> = Vec::new();
        for (id, at) in &own.types {
            let ty = &own.files[id.0 as usize].types[*at as usize];
            let place = At {
                file: id.0,
                space: ty.space.clone(),
                ..At::default()
            };
            let names = own.given(*id, &[]);
            let supers = ty.supers.iter();
            let supers = supers.map(|w| own.resolve(w, &place, &names, 0));
            let supers = supers.filter(|t| !matches!(t, Ty::Own(p, _) if p == id));
            above.push((*id, supers.collect()));
        }
        above.sort_unstable_by_key(|(id, _)| *id);
        for (id, parents) in &above {
            for parent in parents {
                if let Ty::Own(parent, _) = parent {
                    own.below.entry(*parent).or_default().push(*id);
                }
            }
        }
        own.above = above.into_iter().collect();
        own.link_overrides();
        own
    }

    fn sites(&self, file: u32, source: &str) -> Vec<Site> {
        let path = self.paths.get(file as usize).map_or("", String::as_str);
        let Some(tree) = tree(path, source) else {
            return Vec::new();
        };
        let mut reader = Reader::new(path, source);
        reader.file(tree.root_node());
        let mut walk = walk::Walk::new(self, file, source, &reader);
        for node in kids(tree.root_node()) {
            walk.top(node);
        }
        walk.sites
    }

    fn leads(&self, file: u32, name: &[&str]) -> Vec<Id> {
        let written = name.first().copied().unwrap_or_default();
        let tail = written.trim_start_matches(['.', '/']);
        let all = self.edges.get(file as usize).into_iter().flatten();
        let mut all = all.filter(|f| {
            let rest = self.paths[**f as usize].strip_suffix(tail);
            rest.is_some_and(|r| r.is_empty() || r.ends_with('/'))
        });
        all.next().map(|f| (*f, 0)).into_iter().collect()
    }

    fn replaces(&self, id: Id) -> Vec<Id> {
        self.replaces.get(&id).cloned().unwrap_or_default()
    }

    fn replaced_by(&self, id: Id) -> Vec<Id> {
        self.replaced.get(&id).cloned().unwrap_or_default()
    }

    fn implementors(&self, id: Id) -> Vec<Id> {
        let mut out = Vec::new();
        let mut queue: Vec<Id> = self.below.get(&id).cloned().unwrap_or_default();
        while let Some(one) = queue.pop() {
            if !out.contains(&one) && out.len() < 4096 {
                out.push(one);
                queue.extend(self.below.get(&one).into_iter().flatten());
            }
        }
        out.sort_unstable();
        out
    }

    fn aliases(&self, _name: &str) -> Vec<Arc<str>> {
        Vec::new()
    }

    fn stands_for(&self, id: Id) -> Option<Id> {
        let to = self.written.get(self.by_def.get(&id)?)?;
        self.id_of(*to)
    }
}

fn missing(found: &Found) -> Bound {
    match found.outside && !found.unknown {
        true => Bound::External,
        false => Bound::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::{At, Native};

    #[test]
    fn a_name_without_words_is_in_no_namespace() {
        assert!(Native::default()
            .spaces_of(&[], &At::default(), 0)
            .is_empty());
    }
}
