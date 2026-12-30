//! Ruby: classes and modules by nesting, methods by the order Ruby looks them up in, and types from the values that
//! move through the project, because none are written.
//!
//! What every parameter, variable and result can hold is worked out for all files at once, round by round: a value is
//! followed from where it is made through calls, blocks, instance variables and results. A receiver that nothing says
//! anything about stays unknown.

mod flow;
mod library;
mod read;
#[cfg(test)]
mod tests;

use super::{arc, parse, Bound, DefInfo, Id, Index, Site, Span, Use};
use flow::State;
use read::{Expr, Reader};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

pub(super) use read::Decl;

thread_local! {
    static PARSER: RefCell<Option<tree_sitter::Parser>> = const { RefCell::new(None) };
}

fn tree(source: &str) -> Option<tree_sitter::Tree> {
    parse(&PARSER, tree_sitter_ruby::LANGUAGE.into(), source)
}

/// `Object`: what is written outside of classes belongs to it.
const OBJECT: u32 = 0;

/// What a value is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Ty {
    /// Nothing is known; adds nothing to what else is.
    #[default]
    Unknown,
    /// A value of Ruby's own class of this name.
    Core(&'static str),
    List(Box<Ty>),
    /// A hash: its values under keys that are not known, and those under keys that are, by key.
    Map(Box<Ty>, Vec<(Arc<str>, Ty)>),
    /// A value of a class of the project.
    Obj(u32),
    /// The class itself.
    Cls(u32),
    /// Of a library.
    Outside,
    /// In a result: what the method was called on, and a value of the class it was called on.
    Same,
    Made,
    /// The blocks that this method is given.
    Block(At),
    /// One of so many that it says nothing.
    Many,
    Any(Vec<Ty>),
}

impl Ty {
    fn or(self, other: impl FnOnce() -> Ty) -> Ty {
        match self {
            Ty::Unknown => other(),
            known => known,
        }
    }

    fn parts(&self) -> &[Ty] {
        match self {
            Ty::Any(all) => all,
            Ty::Unknown => &[],
            one => std::slice::from_ref(one),
        }
    }

    /// The value of a hash under a key, or any of them.
    fn under(&self, key: Option<&str>) -> Ty {
        let Ty::Map(rest, keys) = self else {
            return Ty::Unknown;
        };
        let known = keys.iter().filter(|k| key.is_none_or(|key| *k.0 == *key));
        join(
            [(**rest).clone()]
                .into_iter()
                .chain(known.map(|k| k.1.clone())),
        )
    }

    /// Whether another type says nothing beyond this one.
    fn covers(&self, other: &Ty) -> bool {
        let own = self.parts();
        other.parts().iter().all(|part| match part {
            _ if own.contains(&Ty::Many) => true,
            Ty::List(of) => own
                .iter()
                .any(|t| matches!(t, Ty::List(own) if own.covers(of))),
            Ty::Map(rest, keys) => own.iter().any(|t| match t {
                Ty::Map(own, known) => {
                    let held = |key: &(Arc<str>, Ty)| {
                        let at = known.binary_search_by(|k| k.0.cmp(&key.0));
                        at.is_ok_and(|at| known[at].1.covers(&key.1))
                    };
                    own.covers(rest) && keys.iter().all(held)
                }
                _ => false,
            }),
            leaf => own.binary_search(leaf).is_ok(),
        })
    }

    /// Classes and blocks of the project in it: what a call can be followed by.
    fn count(&self) -> usize {
        match self {
            Ty::Obj(_) | Ty::Cls(_) | Ty::Block(_) | Ty::Many => 1,
            Ty::List(of) => of.count(),
            Ty::Map(rest, keys) => rest.count() + keys.iter().map(|k| k.1.count()).sum::<usize>(),
            Ty::Any(all) => all.iter().map(Ty::count).sum(),
            _ => 0,
        }
    }

    /// Itself, with lists and hashes inside each other only so far down.
    fn pruned(self, deep: u32) -> Self {
        match self {
            Ty::List(_) | Ty::Map(..) if deep == 0 => Ty::Unknown,
            Ty::List(of) => Ty::List(Box::new(of.pruned(deep - 1))),
            // Keys are told apart in the outermost hash alone.
            map @ Ty::Map(..) => Ty::Map(Box::new(map.under(None).pruned(deep - 1)), Vec::new()),
            Ty::Any(all) => {
                let mut all: Vec<Ty> = all.into_iter().map(|t| t.pruned(deep)).collect();
                all.retain(|t| *t != Ty::Unknown);
                match all.len() {
                    0 | 1 => all.pop().unwrap_or_default(),
                    _ => Ty::Any(all),
                }
            }
            ty => ty,
        }
    }
}

/// Classes a value can be of before they say nothing any more.
const MOST: usize = 48;
/// Lists and hashes inside each other that are followed.
const DEEPEST: u32 = 2;
/// Keys of a hash that are told apart.
const MOST_KEYS: usize = 128;
/// Files a class can be spread over and still say which one is needed.
const MOST_PARTS: usize = 3;
/// Methods a call can reach before those that replace each other are taken together.
const FEW: usize = 4;

fn join(all: impl IntoIterator<Item = Ty>) -> Ty {
    let mut out: BTreeSet<Ty> = BTreeSet::new();
    let mut list = None::<Ty>;
    let mut map = None::<(Ty, BTreeMap<Arc<str>, Ty>)>;
    let mut add = |ty: Ty| match ty {
        Ty::Unknown => {}
        Ty::List(of) => list = Some(join([list.take().unwrap_or_default(), *of])),
        Ty::Map(rest, keys) => {
            let (all, known) = map.get_or_insert_default();
            *all = join([std::mem::take(all), *rest]);
            for (key, ty) in keys {
                let place = known.entry(key).or_default();
                *place = join([std::mem::take(place), ty]);
            }
        }
        ty => _ = out.insert(ty),
    };
    for ty in all {
        match ty {
            Ty::Any(parts) => parts.into_iter().for_each(&mut add),
            ty => add(ty),
        }
    }
    let flat = |of: Ty| of.pruned(DEEPEST);
    out.extend(list.map(|of| Ty::List(Box::new(flat(of)))));
    out.extend(map.map(|(rest, keys)| {
        let keys = keys
            .into_iter()
            .take(MOST_KEYS)
            .map(|(key, ty)| (key, flat(ty)));
        Ty::Map(Box::new(flat(rest)), keys.collect())
    }));
    if out.contains(&Ty::Many) || out.len() > MOST {
        return Ty::Many;
    }
    match out.len() {
        0 => Ty::Unknown,
        1 => out.pop_first().unwrap_or_default(),
        _ => Ty::Any(out.into_iter().collect()),
    }
}

/// A constant: the class it stands in, its name.
type Const = (u32, Arc<str>);
/// A body: its file, its place among those of the file.
type At = (u32, u32);

#[derive(Default)]
struct Class {
    /// With all it stands in.
    name: Arc<str>,
    defs: Vec<Id>,
    module: bool,
    /// Something above it is not of the project.
    open: bool,
    /// Its own methods: of its values, of itself.
    own: [HashMap<Arc<str>, Vec<At>>; 2],
    /// Where a method of its values is looked for, in Ruby's order.
    line: Vec<u32>,
    /// The same for methods of the class itself; the flag says which of the two kinds.
    side: Vec<(u32, bool)>,
    below: Vec<u32>,
}

/// What a class is made of, once names are resolved.
#[derive(Default)]
struct Made {
    parent: Option<u32>,
    includes: Vec<u32>,
    prepends: Vec<u32>,
    extends: Vec<u32>,
    gives: Vec<u32>,
    own: bool,
}

#[derive(Default)]
pub(super) struct Ruby {
    files: Vec<Arc<Decl>>,
    classes: Vec<Class>,
    /// By the class around and the name.
    nested: HashMap<(u32, Arc<str>), u32>,
    /// Constants that hold a value: the body it is worked out in, the value.
    consts: HashMap<Const, Vec<(At, Expr)>>,
    /// For each class of a file the classes around it, itself first.
    around: Vec<Vec<Vec<u32>>>,
    body_of: HashMap<Id, At>,
    class_of: HashMap<Id, u32>,
    /// Every name a method of the project has.
    names: HashSet<Arc<str>>,
    /// Other names of a method.
    aliases: HashMap<Arc<str>, BTreeSet<Arc<str>>>,
    replaces: HashMap<Id, Vec<Id>>,
    replaced: HashMap<Id, Vec<Id>>,
    state: State,
}

/// What a constant stands for.
enum Named {
    Class(u32),
    Value(u32, Arc<str>),
    Outside,
}

impl Ruby {
    fn body(&self, at: At) -> Option<&read::Body> {
        self.files.get(at.0 as usize)?.bodies.get(at.1 as usize)
    }

    fn class(&self, at: u32) -> &Class {
        // Every number is handed out by `enlist`.
        &self.classes[at as usize]
    }

    fn enlist(&mut self, around: u32, name: &Arc<str>) -> u32 {
        if around == OBJECT && &**name == "Object" {
            return OBJECT;
        }
        if let Some(known) = self.nested.get(&(around, name.clone())) {
            return *known;
        }
        let whole = match around {
            OBJECT => name.clone(),
            _ => arc(&format!("{}::{name}", self.class(around).name)),
        };
        self.classes.push(Class {
            name: whole,
            ..Class::default()
        });
        let at = self.classes.len() as u32 - 1;
        self.nested.insert((around, name.clone()), at);
        at
    }

    /// A name inside one class, or one it inherits from.
    fn inner(&self, class: u32, name: &Arc<str>) -> Option<Named> {
        let within = |at: u32| {
            let key = (at, name.clone());
            match self.nested.get(&key) {
                Some(found) => Some(Named::Class(*found)),
                None => self
                    .consts
                    .contains_key(&key)
                    .then(|| Named::Value(at, name.clone())),
            }
        };
        within(class).or_else(|| {
            let line = self.class(class).line.iter();
            line.filter(|c| **c != class).find_map(|c| within(*c))
        })
    }

    fn resolve(&self, path: &[Arc<str>], around: &[u32]) -> Named {
        let Some((first, rest)) = path.split_first() else {
            return Named::Outside;
        };
        let (mut at, rest) = if first.is_empty() {
            (Named::Class(OBJECT), rest)
        } else if path.len() == 1 && &**first == "Object" {
            return Named::Class(OBJECT);
        } else {
            let near = |class: &u32| {
                let key = (*class, first.clone());
                let class = self.nested.get(&key).map(|c| Named::Class(*c));
                class.or_else(|| {
                    self.consts
                        .contains_key(&key)
                        .then_some(Named::Value(key.0, key.1))
                })
            };
            let found = around.iter().find_map(near);
            let found = found.or_else(|| self.inner(*around.first()?, first));
            (
                found.or_else(|| near(&OBJECT)).unwrap_or(Named::Outside),
                rest,
            )
        };
        for name in rest {
            at = match at {
                Named::Class(class) => self.inner(class, name).unwrap_or(Named::Outside),
                Named::Value(..) => match self.behind(&at, 0) {
                    Some(class) => self.inner(class, name).unwrap_or(Named::Outside),
                    None => Named::Outside,
                },
                Named::Outside => Named::Outside,
            };
        }
        at
    }

    /// The class behind a constant: `Shop = Store`.
    fn behind(&self, named: &Named, depth: u32) -> Option<u32> {
        match named {
            Named::Class(class) => Some(*class),
            Named::Value(class, name) if depth < 8 => {
                let (at, value) = self.consts.get(&(*class, name.clone()))?.last()?;
                let Expr::Const(path) = value else {
                    return None;
                };
                let around = self.around_of(*at);
                self.behind(&self.resolve(path, around), depth + 1)
            }
            _ => None,
        }
    }

    /// The classes around a body, the nearest first.
    fn around_of(&self, at: At) -> &[u32] {
        let class = self.body(at).and_then(|b| b.class).unwrap_or(0);
        let of_file = self.around.get(at.0 as usize);
        of_file
            .and_then(|f| f.get(class as usize))
            .map_or(&[], |a| &a[..])
    }

    fn holder(&self, at: At) -> u32 {
        self.around_of(at).first().copied().unwrap_or(OBJECT)
    }

    /// Methods of this name: of the values of a class, or of the class itself. `after` starts behind that class,
    /// for `super`.
    fn find(&self, class: u32, side: bool, name: &str, after: Option<(u32, bool)>) -> &[At] {
        let of = self.class(class);
        let own = |at: u32, side: bool| {
            let found = self.class(at).own[usize::from(side)].get(name);
            found.map(|f| &f[..]).filter(|f| !f.is_empty())
        };
        let mut passed = after.is_none();
        let mut look = |at: (u32, bool)| {
            if !passed {
                passed = Some(at) == after;
                return None;
            }
            own(at.0, at.1)
        };
        match side {
            false => of.line.iter().find_map(|c| look((*c, false))),
            true => of.side.iter().find_map(|c| look(*c)),
        }
        .unwrap_or(&[])
    }

    /// Many methods that all replace one of them are named by that one: which of them runs is seen from it.
    fn gather(&self, to: &mut Vec<Id>) {
        if to.len() > FEW {
            let all: HashSet<Id> = to.iter().copied().collect();
            let above = |id: &Id| {
                self.replaces
                    .get(id)
                    .is_some_and(|r| r.iter().any(|a| all.contains(a)))
            };
            to.retain(|id| !above(id));
        }
    }

    fn id(&self, at: At) -> Option<Id> {
        Some((at.0, self.body(at)?.def?))
    }

    fn place(&mut self, paths: &[String]) {
        let _ = paths;
        self.classes.push(Class {
            name: arc("Object"),
            ..Class::default()
        });
        // Names of one part first, so that `class Shop::Order` finds its `Shop` wherever that is written.
        let files = self.files.clone();
        for whole in [false, true] {
            self.around.clear();
            for decl in &files {
                let mut of_file: Vec<Vec<u32>> = vec![vec![OBJECT]];
                for class in decl.classes.iter().skip(1) {
                    let mut around = vec![OBJECT];
                    for path in class.around.iter().chain([&class.path]) {
                        let mut at = around[0];
                        for (nth, name) in path.iter().enumerate() {
                            if name.is_empty() {
                                at = OBJECT;
                                continue;
                            }
                            if nth == 0 && path.len() > 1 && whole {
                                if let Named::Class(found) = self.resolve(&path[..1], &around) {
                                    at = found;
                                    continue;
                                }
                            }
                            at = self.enlist(at, name);
                        }
                        around.insert(0, at);
                    }
                    around.pop();
                    of_file.push(around);
                }
                self.around.push(of_file);
            }
            if !whole {
                // Guesses of the first pass for names of several parts are taken back.
                let several = files
                    .iter()
                    .flat_map(|f| &f.classes)
                    .any(|c| c.path.len() > 1);
                if !several {
                    break;
                }
                let sure: HashSet<u32> = files
                    .iter()
                    .zip(&self.around)
                    .flat_map(|(f, a)| f.classes.iter().zip(a))
                    .filter(|(c, _)| c.path.len() == 1 && c.around.iter().all(|a| a.len() == 1))
                    .map(|(_, a)| a[0])
                    .collect();
                self.nested.retain(|_, at| sure.contains(at));
            }
        }
    }

    fn fill(&mut self) {
        let files = self.files.clone();
        for (file, decl) in files.iter().enumerate() {
            let file = file as u32;
            for (at, class) in decl.classes.iter().enumerate() {
                let whole = self.around[file as usize][at][0];
                if at > 0 {
                    let id = (file, class.def);
                    self.classes[whole as usize].defs.push(id);
                    self.classes[whole as usize].module |= class.module;
                    self.class_of.insert(id, whole);
                }
                for (name, value, body) in &class.consts {
                    let all = self.consts.entry((whole, name.clone())).or_default();
                    all.push(((file, *body), value.clone()));
                }
                let mut written: [HashMap<Arc<str>, Vec<At>>; 2] = Default::default();
                for method in &class.methods {
                    let body = &decl.bodies[*method as usize];
                    // Of two in one place the later one runs.
                    let of = written[usize::from(body.on_class)]
                        .entry(body.name.clone())
                        .or_default();
                    if !body.maybe {
                        of.clear();
                    }
                    of.push((file, *method));
                    self.names.insert(body.name.clone());
                    if let Some(def) = body.def {
                        self.body_of.insert((file, def), (file, *method));
                    }
                }
                for (side, all) in written.into_iter().enumerate() {
                    let own = &mut self.classes[whole as usize].own[side];
                    for (name, found) in all {
                        own.entry(name).or_default().extend(found);
                    }
                }
            }
        }
    }

    /// Works out what each class is made of, with the constants as they can be found so far.
    fn made(&self) -> (Vec<Made>, Vec<bool>) {
        let mut all: Vec<Made> = self.classes.iter().map(|_| Made::default()).collect();
        let mut open = vec![false; self.classes.len()];
        for (file, decl) in self.files.iter().enumerate() {
            for (at, class) in decl.classes.iter().enumerate() {
                let around = &self.around[file][at];
                let whole = around[0] as usize;
                // The name of a parent is looked for from outside the class.
                let beyond = around
                    .get(1..)
                    .filter(|a| !a.is_empty())
                    .unwrap_or(&[OBJECT]);
                let mut find = |expr: &Expr, around: &[u32]| {
                    let found = match expr {
                        // `class Inner < self`
                        Expr::This => around.first().copied(),
                        Expr::Const(path) => self.behind(&self.resolve(path, around), 0),
                        _ => None,
                    };
                    open[whole] |= found.is_none();
                    found.filter(|f| *f as usize != whole)
                };
                let made = &mut all[whole];
                if let Some(parent) = class.parent.as_ref().and_then(|p| find(p, beyond)) {
                    made.parent = Some(parent);
                }
                made.includes
                    .extend(class.includes.iter().filter_map(|e| find(e, around)));
                made.prepends
                    .extend(class.prepends.iter().filter_map(|e| find(e, around)));
                made.extends
                    .extend(class.extends.iter().filter_map(|e| find(e, around)));
                made.gives
                    .extend(class.gives.iter().filter_map(|e| find(e, around)));
                made.own |= class.own;
            }
        }
        // `extend Helpers` in a script gives its methods to the script.
        let given = all[OBJECT as usize].extends.clone();
        all[OBJECT as usize].includes.extend(given);
        (all, open)
    }

    fn order(&mut self) {
        let named = |own: &Self, name: &str| own.nested.get(&(OBJECT, arc(name))).copied();
        let kernel = named(self, "Kernel");
        let meta: Vec<u32> = ["Class", "Module"]
            .iter()
            .filter_map(|n| named(self, n))
            .collect();
        // Once more with inherited constants.
        for _ in 0..2 {
            let (made, open) = self.made();
            let mut lines: HashMap<u32, Vec<u32>> = HashMap::new();
            for class in 0..self.classes.len() as u32 {
                line_of(class, &made, &mut lines, &mut HashSet::new());
            }
            let mut below: Vec<Vec<u32>> = vec![Vec::new(); self.classes.len()];
            for class in 0..self.classes.len() as u32 {
                let mut line = lines.get(&class).cloned().unwrap_or_default();
                for above in &line {
                    if *above != class {
                        below[*above as usize].push(class);
                    }
                }
                let mut side: Vec<(u32, bool)> = Vec::new();
                let mut at = Some(class);
                let mut seen = HashSet::new();
                while let Some(one) = at.filter(|a| seen.insert(*a)) {
                    let of = &made[one as usize];
                    side.push((one, true));
                    let plain = |of: &u32| lines.get(of).cloned().unwrap_or_default();
                    for extended in of.extends.iter().rev() {
                        side.extend(plain(extended).into_iter().map(|c| (c, false)));
                    }
                    if of.own {
                        side.extend(plain(&one).into_iter().map(|c| (c, false)));
                    }
                    for included in of.includes.iter().rev() {
                        for given in &made[*included as usize].gives {
                            side.extend(plain(given).into_iter().map(|c| (c, false)));
                        }
                    }
                    at = of.parent;
                }
                let last: Vec<u32> = [OBJECT]
                    .into_iter()
                    .chain(made[0].includes.iter().copied())
                    .chain(kernel)
                    .collect();
                line.extend(last.iter().filter(|c| **c != class));
                side.extend(meta.iter().chain(&last).map(|c| (*c, false)));
                let mut seen = HashSet::new();
                line.retain(|c| seen.insert(*c));
                let mut seen = HashSet::new();
                side.retain(|c| seen.insert(*c));
                let is_open = line.iter().any(|c| open[*c as usize] && *c != OBJECT);
                let of = &mut self.classes[class as usize];
                (of.line, of.side, of.open) = (line, side, is_open);
            }
            for (of, below) in self.classes.iter_mut().zip(below) {
                of.below = below;
            }
        }
    }

    fn rename(&mut self) {
        let files = self.files.clone();
        for (file, decl) in files.iter().enumerate() {
            for (at, class) in decl.classes.iter().enumerate() {
                let whole = self.around[file][at][0];
                for (new, old, side) in &class.aliases {
                    let found = self.find(whole, *side, old, None).to_vec();
                    self.aliases
                        .entry(old.clone())
                        .or_default()
                        .insert(new.clone());
                    self.names.insert(new.clone());
                    let own = &mut self.classes[whole as usize].own[usize::from(*side)];
                    own.entry(new.clone()).or_insert(found);
                }
            }
        }
    }

    fn link_overrides(&mut self) {
        let (mut down, mut up) = (
            BTreeMap::<Id, BTreeSet<Id>>::new(),
            BTreeMap::<Id, BTreeSet<Id>>::new(),
        );
        for class in &self.classes {
            for (side, line) in [
                (
                    0,
                    class.line.iter().map(|c| (*c, false)).collect::<Vec<_>>(),
                ),
                (1, class.side.clone()),
            ] {
                let mut first: HashMap<&Arc<str>, &Vec<At>> = HashMap::new();
                for (at, on_class) in line {
                    if at == OBJECT && side == 1 {
                        break;
                    }
                    for (name, all) in &self.class(at).own[usize::from(on_class)] {
                        if &**name == "initialize" || all.is_empty() {
                            continue;
                        }
                        let Some(runs) = first.get(name) else {
                            first.insert(name, all);
                            continue;
                        };
                        for (one, other) in
                            runs.iter().flat_map(|r| all.iter().map(move |o| (r, o)))
                        {
                            if let (Some(one), Some(other)) = (self.id(*one), self.id(*other)) {
                                if one != other {
                                    down.entry(other).or_default().insert(one);
                                    up.entry(one).or_default().insert(other);
                                }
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
}

/// Where methods of the values of a class are looked for: what is prepended, itself, what is included, its parent.
fn line_of(
    class: u32,
    made: &[Made],
    done: &mut HashMap<u32, Vec<u32>>,
    busy: &mut HashSet<u32>,
) -> Vec<u32> {
    if let Some(line) = done.get(&class) {
        return line.clone();
    }
    if !busy.insert(class) || busy.len() > 256 {
        return Vec::new();
    }
    let of = &made[class as usize];
    let mut line = Vec::new();
    for one in of.prepends.iter().rev() {
        line.extend(line_of(*one, made, done, busy));
    }
    line.push(class);
    for one in of.includes.iter().rev() {
        line.extend(line_of(*one, made, done, busy));
    }
    if let Some(parent) = of.parent {
        line.extend(line_of(parent, made, done, busy));
    }
    let mut seen = HashSet::new();
    line.retain(|c| seen.insert(*c));
    busy.remove(&class);
    done.insert(class, line.clone());
    line
}

impl Index for Ruby {
    type Decl = Decl;

    fn read(_path: &str, source: &str) -> (Decl, Vec<DefInfo>, Vec<Span>) {
        let tree = tree(source);
        let mut reader = Reader::new(source);
        if let Some(tree) = &tree {
            reader.file(tree.root_node());
        }
        (reader.decl, reader.infos, reader.spans)
    }

    fn link(files: &[Arc<Decl>], paths: &[String], _: &BTreeMap<String, String>) -> Self {
        let mut own = Ruby {
            files: files.to_vec(),
            ..Ruby::default()
        };
        own.place(paths);
        own.fill();
        own.order();
        own.rename();
        own.link_overrides();
        own
    }

    fn prepare(&mut self) {
        if self.state.is_empty() {
            self.state = self.settle();
        }
    }

    fn sites(&self, file: u32, source: &str) -> Vec<Site> {
        let Some(tree) = tree(source) else {
            return Vec::new();
        };
        let mut reader = Reader::new(source);
        reader.file(tree.root_node());
        let mut out = Vec::new();
        for call in &reader.calls {
            let env = self.env((file, call.body));
            let (name, on) = match &call.expr {
                Expr::Call(on, name, _) => (name.clone(), on.as_deref()),
                Expr::Super => match self.body((file, call.body)) {
                    Some(body) if body.def.is_some() => (body.name.clone(), None),
                    _ => continue,
                },
                _ => continue,
            };
            let reached = self.called_by(&call.expr, &env);
            let mut to: Vec<Id> = reached.to.iter().filter_map(|t| self.id(t.0)).collect();
            self.gather(&mut to);
            let name = match on {
                // `Order.new` is written with the name of the class.
                Some(Expr::Const(path)) if &*name == "new" && reached.made => {
                    path.last().cloned().unwrap_or(name)
                }
                _ => name,
            };
            // A class that does not say how it is made.
            to.extend(
                reached
                    .plain
                    .iter()
                    .flat_map(|c| self.class(*c).defs.first().copied()),
            );
            to.sort_unstable();
            to.dedup();
            let bound = match (to.is_empty(), reached.unknown) {
                (false, _) => Bound::Known,
                (true, true) if self.names.contains(&name) => Bound::Unknown,
                _ => Bound::External,
            };
            let sign = !name.starts_with(|c: char| c.is_alphanumeric() || c == '_');
            if call.bare && (bound != Bound::Known || sign && reached.mixed) {
                continue;
            }
            let body = self.body((file, call.body));
            let class = body.and_then(|b| b.class).filter(|c| *c > 0);
            let of_class = class.map(|c| reader.decl.classes[c as usize].def);
            out.push(Site {
                line: call.line,
                from: body.and_then(|b| b.def).or(of_class),
                name,
                to,
                bound,
                kind: if call.value { Use::Value } else { Use::Call },
            });
        }
        out
    }

    fn leads(&self, file: u32, name: &[&str]) -> Vec<Id> {
        let path: Vec<Arc<str>> = name.iter().map(|n| arc(n)).collect();
        let Some(all) = self.around.get(file as usize) else {
            return Vec::new();
        };
        let mut all: Vec<&Vec<u32>> = all.iter().collect();
        all.sort_by_key(|a| std::cmp::Reverse(a.len()));
        for around in all {
            match self.resolve(&path, around) {
                Named::Class(class) => {
                    // What is opened again in many files, or in this one too, says nothing.
                    let defs = &self.class(class).defs;
                    let says = defs.len() <= MOST_PARTS && defs.iter().all(|d| d.0 != file);
                    return if says { defs.clone() } else { Vec::new() };
                }
                Named::Outside => {}
                _ => return Vec::new(),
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
        let Some(class) = self.class_of.get(&id).filter(|c| **c != OBJECT) else {
            return Vec::new();
        };
        let below = self.class(*class).below.iter();
        let mut out: Vec<Id> = below
            .flat_map(|c| self.class(*c).defs.iter().copied())
            .collect();
        out.sort_unstable();
        out
    }

    fn aliases(&self, name: &str) -> Vec<Arc<str>> {
        let known = self.aliases.get(name).into_iter().flatten();
        known.cloned().collect()
    }

    /// `initialize` is called by the names of its class and of those that inherit it.
    fn called(&self, id: Id) -> Vec<Arc<str>> {
        let Some(at) = self.body_of.get(&id) else {
            return Vec::new();
        };
        if self.body(*at).is_none_or(|b| &*b.name != "initialize") {
            return Vec::new();
        }
        let holder = self.holder(*at);
        let all = [holder]
            .into_iter()
            .chain(self.class(holder).below.iter().copied());
        let inherits = |c: &u32| self.find(*c, false, "initialize", None).contains(at);
        let names = all.filter(inherits).map(|c| self.class(c).name.clone());
        let last = names.map(|n| arc(n.rsplit("::").next().unwrap_or(&n)));
        last.collect::<BTreeSet<_>>().into_iter().collect()
    }
}
