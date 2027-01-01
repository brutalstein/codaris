//! How values move: what every place of the project can hold.

use super::read::{Expr, Passed, Takes};
use super::{join, library, At, Named, Ruby, Ty, OBJECT};
use crate::systems::spread;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Rounds after which what is known has to be enough.
const ROUNDS: usize = 24;
/// Expressions inside each other that are followed.
const DEEP: u32 = 40;

#[derive(Clone, Default, PartialEq)]
struct Held {
    slots: Vec<Ty>,
    result: Ty,
    yields: Vec<Ty>,
    me: Ty,
}

/// An instance variable: class, whether of the class itself, name.
type Var = (u32, bool, Arc<str>);

/// What each place holds, as far as it is known.
#[derive(Default)]
pub(super) struct State {
    bodies: Vec<Vec<Held>>,
    vars: HashMap<Var, Ty>,
    consts: HashMap<(u32, Arc<str>), Ty>,
    /// Names of methods that run their block on something else than what is around it.
    movers: HashSet<Arc<str>>,
    /// Nothing is added any more by what is sure: what is only likely may help on.
    late: bool,
}

impl State {
    pub(super) fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }
}

/// Where an expression stands.
pub(super) struct Env<'a> {
    at: At,
    class: u32,
    me: Ty,
    on_class: bool,
    around: &'a [u32],
}

/// What a call reaches.
#[derive(Default)]
pub(super) struct Reached {
    /// Methods, each with what it is called on.
    pub to: Vec<(At, Ty)>,
    /// Classes made without a method of the project.
    pub plain: Vec<u32>,
    /// `new`: what is reached is `initialize`, and what comes back is the value.
    pub made: bool,
    pub unknown: bool,
    /// Called on values that are not of the project too.
    pub mixed: bool,
    /// What methods that are not of the project hand back.
    back: Vec<Ty>,
}

/// What one file adds in a round.
#[derive(Default)]
struct Added {
    bodies: Vec<Held>,
    vars: Vec<(Var, Ty)>,
    params: Vec<(At, u32, Ty)>,
    /// What blocks are called with: whose, `self` there, arguments.
    calls: Vec<(At, Ty, Vec<Ty>)>,
}

impl Ruby {
    pub(super) fn env(&self, at: At) -> Env<'_> {
        let around = self.around_of(at);
        let class = around.first().copied().unwrap_or(OBJECT);
        let body = self.body(at);
        let on_class = body.is_some_and(|b| b.on_class) && class != OBJECT;
        Env {
            at,
            class,
            me: if on_class {
                Ty::Cls(class)
            } else {
                Ty::Obj(class)
            },
            on_class,
            around,
        }
    }

    fn held(&self, at: At) -> Option<&Held> {
        self.state.bodies.get(at.0 as usize)?.get(at.1 as usize)
    }

    /// Works out what every place holds, round by round until nothing is added.
    pub(super) fn settle(&mut self) -> State {
        let blank = |f: &Arc<super::Decl>| {
            let held = |b: &super::read::Body| Held {
                slots: vec![Ty::Unknown; b.slots.len()],
                ..Held::default()
            };
            f.bodies.iter().map(held).collect()
        };
        self.state = State {
            bodies: self.files.iter().map(blank).collect(),
            ..State::default()
        };
        let files: Vec<u32> = (0..self.files.len() as u32).collect();
        let mut names: Vec<(u32, Arc<str>)> = self.consts.keys().cloned().collect();
        names.sort_unstable();
        for _ in 0..ROUNDS {
            let added = spread(&files, |file| self.round(*file));
            let consts = spread(&names, |key| {
                let each = self.consts[key].iter();
                join(each.map(|(at, value)| self.eval(value, &self.env(*at), 0)))
            });
            let mut changed = false;
            let mut put = |place: &mut Ty, ty: Ty| {
                if !place.covers(&ty) {
                    let new = join([place.clone(), ty]);
                    if new != *place {
                        // More of Ruby's own classes in a place leads to no other call.
                        changed |= new.count() != place.count() || *place == Ty::Unknown;
                        *place = new;
                    }
                }
            };
            for (key, ty) in names.iter().zip(consts) {
                put(
                    self.state.consts.entry(key.clone()).or_default(),
                    ty.unwrap_or_default(),
                );
            }
            for (file, added) in added.into_iter().enumerate() {
                let added = added.unwrap_or_default();
                for (held, new) in self.state.bodies[file].iter_mut().zip(added.bodies) {
                    for (slot, ty) in held.slots.iter_mut().zip(new.slots) {
                        put(slot, ty);
                    }
                    put(&mut held.result, new.result);
                    put(&mut held.me, new.me);
                    held.yields
                        .resize(held.yields.len().max(new.yields.len()), Ty::Unknown);
                    for (place, ty) in held.yields.iter_mut().zip(new.yields) {
                        put(place, ty);
                    }
                }
                for (var, ty) in added.vars {
                    put(self.state.vars.entry(var).or_default(), ty);
                }
                for (at, me, args) in added.calls {
                    let body = self.state.bodies.get_mut(at.0 as usize);
                    let Some(held) = body.and_then(|b| b.get_mut(at.1 as usize)) else {
                        continue;
                    };
                    put(&mut held.me, me);
                    held.yields
                        .resize(held.yields.len().max(args.len()), Ty::Unknown);
                    for (place, ty) in held.yields.iter_mut().zip(args) {
                        put(place, ty);
                    }
                }
                for (at, slot, ty) in added.params {
                    let body = self.state.bodies.get_mut(at.0 as usize);
                    let held = body.and_then(|b| b.get_mut(at.1 as usize));
                    if let Some(place) = held.and_then(|h| h.slots.get_mut(slot as usize)) {
                        put(place, ty);
                    }
                }
            }
            for (decl, held) in self.files.iter().zip(&self.state.bodies) {
                let moving = decl
                    .bodies
                    .iter()
                    .zip(held)
                    .filter(|(_, h)| h.me != Ty::Unknown);
                self.state
                    .movers
                    .extend(moving.map(|(b, _)| b.name.clone()));
            }
            if !changed {
                if self.state.late {
                    break;
                }
                self.state.late = true;
            }
        }
        std::mem::take(&mut self.state)
    }

    fn round(&self, file: u32) -> Added {
        let decl = &self.files[file as usize];
        let mut out = Added {
            bodies: Vec::with_capacity(decl.bodies.len()),
            vars: Vec::new(),
            params: Vec::new(),
            calls: Vec::new(),
        };
        for (nth, body) in decl.bodies.iter().enumerate() {
            let env = self.env((file, nth as u32));
            let all = |values: &[Expr]| join(values.iter().map(|e| self.eval(e, &env, 0)));
            let most = body.yields.iter().map(Vec::len).max().unwrap_or(0);
            let yields = (0..most).map(|at| {
                let each = body.yields.iter().filter_map(|y| y.get(at));
                join(each.map(|e| self.eval(e, &env, 0)))
            });
            let slots = (0u32..).zip(&body.slots).map(|(at, values)| {
                let place = self.eval(&Expr::Local(at), &env, 0);
                join(values.iter().map(|v| self.onto(&place, v, &env)))
            });
            out.bodies.push(Held {
                slots: slots.collect(),
                result: join(body.results.iter().map(|e| self.handed_back(e, &env))),
                yields: yields.collect(),
                me: all(&body.selves),
            });
            for passed in &body.passed {
                self.run_block(passed, &env, &mut out.calls);
                let reached = self.called_by(&passed.call, &env);
                if reached.to.is_empty() || reached.to.len() > 24 {
                    continue;
                }
                let args: Vec<(Option<&str>, Ty)> = passed
                    .args
                    .iter()
                    .map(|(name, value)| (name.as_deref(), self.eval(value, &env, 0)))
                    .collect();
                for (at, _) in &reached.to {
                    self.give(*at, &args, &mut out.params);
                }
            }
        }
        for (at, class) in decl.classes.iter().enumerate() {
            let whole = self.around[file as usize][at][0];
            for (name, on_class, value, body) in &class.ivars {
                let place = var(whole, *on_class, name);
                let held = self.state.vars.get(&place).unwrap_or(&Ty::Unknown);
                let ty = self.onto(held, value, &self.env((file, *body)));
                if ty != Ty::Unknown {
                    out.vars.push((place, ty));
                }
            }
        }
        out
    }

    /// `action.call(self)`: a block that was kept is called, or runs on something.
    fn run_block(&self, passed: &Passed, env: &Env, out: &mut Vec<(At, Ty, Vec<Ty>)>) {
        let Expr::Call(Some(on), name, _) = &passed.call else {
            return;
        };
        let args = || {
            let given = passed.args.iter().filter(|a| a.0.as_deref() != Some("&"));
            given.map(|a| self.eval(&a.1, env, 0))
        };
        match &**name {
            "call" | "yield" | "===" | "()" => {
                for ty in self.eval(on, env, 0).parts() {
                    if let Ty::Block(at) = ty {
                        out.push((*at, Ty::Unknown, args().collect()));
                    }
                }
            }
            "instance_eval" | "instance_exec" | "class_eval" | "module_eval" | "class_exec" => {
                let blocks = passed.args.iter().filter(|a| a.0.as_deref() == Some("&"));
                let me = self.eval(on, env, 0);
                for block in blocks.map(|a| self.eval(&a.1, env, 0)) {
                    for ty in block.parts() {
                        if let Ty::Block(at) = ty {
                            out.push((*at, me.clone(), args().collect()));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Puts arguments into the parameters of a method.
    fn give(&self, at: At, args: &[(Option<&str>, Ty)], out: &mut Vec<(At, u32, Ty)>) {
        let Some(body) = self.body(at) else { return };
        let mut places = body
            .params
            .iter()
            .filter(|p| matches!(p.1, Takes::One | Takes::Rest));
        let options = body.params.iter().find(|p| p.1 == Takes::Options);
        let mut named: Vec<(Arc<str>, Ty)> = Vec::new();
        let mut rest = None;
        let mut lost = false;
        for (name, ty) in args {
            let slot = match name {
                Some("*") => {
                    lost = true;
                    // `def run(*args) = start(*args)`
                    let into = rest.or_else(|| places.next());
                    if let Some(place) = into.filter(|p| p.1 == Takes::Rest) {
                        out.extend((*ty != Ty::Unknown).then(|| (at, place.2, ty.clone())));
                    }
                    continue;
                }
                Some("**") => {
                    for part in ty.parts() {
                        if let Ty::Map(_, keys) = part {
                            named.extend(keys.iter().cloned());
                        }
                    }
                    continue;
                }
                Some("&") => {
                    let block = body.params.iter().find(|p| p.1 == Takes::Block);
                    block.map(|p| p.2)
                }
                Some(name) => {
                    named.push((super::arc(name), ty.clone()));
                    continue;
                }
                None if lost => None,
                None => match rest.or_else(|| places.next()) {
                    Some(place) if place.1 == Takes::Rest => {
                        rest = Some(place);
                        if *ty != Ty::Unknown {
                            out.push((at, place.2, Ty::List(Box::new(ty.clone()))));
                        }
                        None
                    }
                    place => place.map(|p| p.2),
                },
            };
            if let Some(slot) = slot.filter(|_| *ty != Ty::Unknown) {
                out.push((at, slot, ty.clone()));
            }
        }
        named.retain(|n| n.1 != Ty::Unknown);
        let by_name = |name: &str| {
            body.params
                .iter()
                .find(|p| p.1 == Takes::Named && *p.0 == *name)
        };
        let mut left = Vec::new();
        for (name, ty) in named {
            match by_name(&name) {
                Some(place) => out.push((at, place.2, ty)),
                None if !name.is_empty() => left.push((name, ty)),
                None => {}
            }
        }
        // `Order.new(name: "x")` where the method takes `options = {}`.
        let into = options.or_else(|| places.next().filter(|p| p.1 == Takes::One && !lost));
        if let Some(place) = into.filter(|_| !left.is_empty()) {
            let maps = left
                .into_iter()
                .map(|one| Ty::Map(Box::default(), vec![one]));
            out.push((at, place.2, join(maps)));
        }
    }

    /// A result, where what the method is called on stands for itself.
    fn handed_back(&self, value: &Expr, env: &Env) -> Ty {
        match value {
            Expr::This => Ty::Same,
            Expr::Any(all) => join(all.iter().map(|e| self.handed_back(e, env))),
            Expr::Call(on, name, _)
                if (env.on_class || self.class(env.class).module)
                    && matches!(on.as_deref(), None | Some(Expr::This | Expr::Within(_))) =>
            {
                match &**name {
                    "new" | "allocate"
                        if self.find(env.class, env.on_class, name, None).is_empty() =>
                    {
                        Ty::Made
                    }
                    _ => self.eval(value, env, 0),
                }
            }
            _ => self.eval(value, env, 0),
        }
    }

    pub(super) fn eval(&self, value: &Expr, env: &Env, depth: u32) -> Ty {
        if depth > DEEP {
            return Ty::Unknown;
        }
        let one = |e: &Expr| self.eval(e, env, depth + 1);
        match value {
            Expr::Unknown => Ty::Unknown,
            Expr::Core(name) => Ty::Core(name),
            Expr::List(of) => Ty::List(Box::new(one(of))),
            Expr::Map(all) => {
                let each = all.iter().map(|(key, value)| match key.as_deref() {
                    Some("**") => {
                        let maps = one(value);
                        join(
                            maps.parts()
                                .iter()
                                .filter(|t| matches!(t, Ty::Map(..)))
                                .cloned(),
                        )
                    }
                    Some(_) => match (key, one(value)) {
                        (Some(key), ty) => Ty::Map(Box::default(), vec![(key.clone(), ty)]),
                        (None, _) => Ty::Unknown,
                    },
                    None => Ty::Map(Box::new(one(value)), Vec::new()),
                });
                join(
                    [Ty::Map(Box::default(), Vec::new())]
                        .into_iter()
                        .chain(each),
                )
            }
            Expr::Key(on, key) => {
                let on = one(on);
                let (maps, others): (Vec<&Ty>, Vec<&Ty>) =
                    on.parts().iter().partition(|t| matches!(t, Ty::Map(..)));
                let mut out = Reached::default();
                for ty in others {
                    self.reach_on(ty, &super::arc("[]"), env, &|| Ty::Unknown, &mut out);
                }
                let found = join(maps.into_iter().map(|m| m.under(Some(key))));
                join([found, self.back(out)])
            }
            Expr::This => env.me.clone(),
            Expr::Const(path) => match self.resolve(path, env.around) {
                Named::Class(class) => Ty::Cls(class),
                Named::Value(class, name) => self
                    .state
                    .consts
                    .get(&(class, name))
                    .cloned()
                    .unwrap_or_default(),
                Named::Outside => match path.last().map(|n| &**n) {
                    Some("ENV") => Ty::Map(Box::new(Ty::Core("String")), Vec::new()),
                    _ => Ty::Outside,
                },
            },
            Expr::Local(slot) => {
                let slots = self.held(env.at).map(|h| &h.slots);
                slots
                    .and_then(|s| s.get(*slot as usize))
                    .cloned()
                    .unwrap_or_default()
            }
            Expr::Ivar(name) => self.var(name, env),
            Expr::Call(..) | Expr::Super => self.result(value, env, depth),
            Expr::Handed(call, at, several) => self.handed(call, (*at, *several), env, depth),
            Expr::Inside(on, name) => join(one(on).parts().iter().map(|ty| {
                match ty {
                    Ty::Cls(class) => match self.inner(*class, name) {
                        Some(Named::Class(class)) => Ty::Cls(class),
                        Some(Named::Value(class, name)) => self
                            .state
                            .consts
                            .get(&(class, name))
                            .cloned()
                            .unwrap_or_default(),
                        _ => Ty::Outside,
                    },
                    _ => Ty::Unknown,
                }
            })),
            Expr::Block => match self.body(env.at).is_some_and(|b| b.def.is_some()) {
                true => Ty::Block(env.at),
                false => Ty::Unknown,
            },
            Expr::Within(call) => self.moved(call, env, depth).or(|| match &**call {
                // The block around this one may itself run on something else.
                Expr::Call(Some(around), ..) if matches!(**around, Expr::Within(_)) => one(around),
                _ => env.me.clone(),
            }),
            Expr::Moved(call) => self.moved(call, env, depth),
            Expr::Of(class) => join(one(class).parts().iter().map(|ty| match ty {
                Ty::Cls(class) => Ty::Obj(*class),
                Ty::Obj(class) => Ty::Obj(*class),
                Ty::Outside => plain(class),
                _ => Ty::Unknown,
            })),
            Expr::Any(all) => join(all.iter().map(one)),
            Expr::Added(value) => one(value),
        }
    }

    /// What one more value adds to a place. Only a list or a hash takes what `<<` and `[]=` put into it.
    fn onto(&self, place: &Ty, value: &Expr, env: &Env) -> Ty {
        let holds = |t: &Ty| matches!(t, Ty::List(_) | Ty::Map(..));
        match value {
            Expr::Added(_) if !place.parts().iter().any(holds) => match (self.state.late, place) {
                (true, Ty::Unknown) => self.eval(value, env, 0),
                _ => Ty::Unknown,
            },
            value => self.eval(value, env, 0),
        }
    }

    /// What the blocks of this call run on, where that is not what is around them.
    fn moved(&self, call: &Expr, env: &Env, depth: u32) -> Ty {
        match call {
            Expr::Call(_, name, _) if self.state.movers.contains(name) => {}
            _ => return Ty::Unknown,
        }
        let reached = self.reach(call, env, depth + 1);
        join(reached.to.iter().map(|(at, on)| {
            let me = self.held(*at).map(|h| h.me.clone()).unwrap_or_default();
            as_seen(me, on)
        }))
    }

    fn var(&self, name: &Arc<str>, env: &Env) -> Ty {
        let get = |class: u32| {
            let key = var(class, env.on_class, name);
            self.state.vars.get(&key).cloned().unwrap_or_default()
        };
        if name.starts_with('$') {
            return get(OBJECT);
        }
        let of = self.class(env.class);
        let near = join(of.line.iter().map(|c| get(*c)));
        match near {
            // What a class reads, one below it may write.
            Ty::Unknown => join(of.below.iter().map(|c| get(*c))),
            near => near,
        }
    }

    fn result(&self, call: &Expr, env: &Env, depth: u32) -> Ty {
        self.back(self.reach(call, env, depth))
    }

    /// What all that is reached hands back.
    fn back(&self, reached: Reached) -> Ty {
        if reached.made {
            return join(reached.back);
        }
        let each = reached.to.iter().map(|(at, on)| {
            let result = self.held(*at).map(|h| h.result.clone()).unwrap_or_default();
            as_seen(result, on)
        });
        let own = each.collect::<Vec<_>>();
        join(own.into_iter().chain(reached.back))
    }

    fn handed(&self, call: &Expr, (at, several): (u32, bool), env: &Env, depth: u32) -> Ty {
        let reached = self.reach(call, env, depth);
        let own = reached.to.iter().map(|(to, on)| {
            let given = self.held(*to).and_then(|h| h.yields.get(at as usize));
            as_seen(given.cloned().unwrap_or_default(), on)
        });
        let mut all: Vec<Ty> = own.collect();
        if let Expr::Call(Some(on), name, _) = call {
            for on in self.eval(on, env, depth + 1).parts() {
                match on {
                    Ty::List(_) | Ty::Map(..) => all.push(library::handed(on, name, at, several)),
                    Ty::Obj(_) | Ty::Cls(_)
                        if at == 0 && matches!(&**name, "tap" | "then" | "yield_self") =>
                    {
                        all.push(on.clone());
                    }
                    Ty::Obj(class) if reached.to.is_empty() => {
                        if let Some(item) = self.item(*class) {
                            all.push(library::handed(
                                &Ty::List(Box::new(item)),
                                name,
                                at,
                                several,
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        join(all)
    }

    /// What `each` of a class hands out, for the methods that come with `Enumerable`.
    fn item(&self, class: u32) -> Option<Ty> {
        let each = self.find(class, false, "each", None);
        let given = each
            .iter()
            .filter_map(|at| self.held(*at)?.yields.first().cloned());
        (!each.is_empty()).then(|| join(given))
    }

    pub(super) fn called_by(&self, call: &Expr, env: &Env) -> Reached {
        self.reach(call, env, 0)
    }

    fn reach(&self, call: &Expr, env: &Env, depth: u32) -> Reached {
        let mut out = Reached::default();
        let (on, name, back) = match call {
            Expr::Call(on, name, back) => (on.as_deref(), name, back.as_deref()),
            Expr::Super => {
                self.above(env, &mut out);
                return out;
            }
            _ => return out,
        };
        let given = match on {
            None => env.me.clone(),
            Some(on) => self.eval(on, env, depth + 1),
        };
        if given == Ty::Unknown {
            out.unknown = true;
        }
        out.mixed = given
            .parts()
            .iter()
            .any(|t| matches!(t, Ty::Core(_) | Ty::List(_) | Ty::Map(..)));
        let back = || back.map_or(Ty::Unknown, |b| self.eval(b, env, depth + 1));
        for ty in given.parts() {
            self.reach_on(ty, name, env, &back, &mut out);
        }
        // In the body of a class a block may run on a value of it: `before { load }`.
        let in_class = env.on_class && self.body(env.at).is_some_and(|b| b.def.is_none());
        if in_class && out.to.is_empty() && matches!(on, None | Some(Expr::This | Expr::Within(_)))
        {
            let mut other = Reached::default();
            self.reach_on(&Ty::Obj(env.class), name, env, &back, &mut other);
            if !other.to.is_empty() {
                return other;
            }
        }
        out
    }

    fn above(&self, env: &Env, out: &mut Reached) {
        let Some(name) = self.body(env.at).map(|b| b.name.clone()) else {
            return;
        };
        let from = Some((env.class, env.on_class));
        let mut take = |found: &[At], on: Ty| {
            for at in found {
                if !out.to.iter().any(|t| t.0 == *at) {
                    out.to.push((*at, on.clone()));
                }
            }
        };
        take(
            self.find(env.class, env.on_class, &name, from),
            env.me.clone(),
        );
        // What stands behind a module depends on what includes it.
        if self.class(env.class).module && !env.on_class {
            for below in self.class(env.class).below.iter().take(200) {
                take(
                    self.find(*below, false, &name, Some((env.class, false))),
                    Ty::Obj(*below),
                );
            }
        }
    }

    fn near<'a>(&'a self, found: &'a [At], file: u32) -> impl Iterator<Item = At> + 'a {
        let here = found.iter().any(|f| f.0 == file);
        found.iter().filter(move |f| !here || f.0 == file).copied()
    }

    fn reach_on(
        &self,
        ty: &Ty,
        name: &Arc<str>,
        env: &Env,
        back: &dyn Fn() -> Ty,
        out: &mut Reached,
    ) {
        let file = env.at.0;
        let core = |of: &str| self.nested.get(&(OBJECT, super::arc(of))).copied();
        // Methods that the project adds to Ruby's own classes.
        let added = |of: &str| core(of).map_or(&[][..], |c| self.find(c, false, name, None));
        let take = |found: &[At], out: &mut Reached| {
            for at in self.near(found, file) {
                if !out.to.iter().any(|t| t.0 == at) {
                    out.to.push((at, ty.clone()));
                }
            }
            !found.is_empty()
        };
        match ty {
            Ty::Cls(class) => {
                if take(self.find(*class, true, name, None), out) {
                    return;
                }
                match &**name {
                    "new" | "allocate" => {
                        out.made = true;
                        out.back.push(Ty::Obj(*class));
                        if !take(self.find(*class, false, "initialize", None), out)
                            && !self.class(*class).open
                        {
                            out.plain.push(*class);
                        }
                    }
                    "instance" => out.back.push(Ty::Obj(*class)),
                    "name" | "to_s" => out.back.push(Ty::Core("String")),
                    name if library::itself(name) => out.back.push(ty.clone()),
                    _ => out.unknown |= !self.class(*class).open,
                }
            }
            Ty::Obj(class) => {
                if take(self.find(*class, false, name, None), out) {
                    return;
                }
                match &**name {
                    "class" => out.back.push(Ty::Cls(*class)),
                    "to_s" | "inspect" => out.back.push(Ty::Core("String")),
                    word if library::itself(word) => out.back.push(ty.clone()),
                    word => {
                        // What a class calls on itself, one below it may define.
                        let mut found = false;
                        if *class != OBJECT {
                            for below in &self.class(*class).below {
                                let own = &self.class(*below).own[0];
                                if let Some(all) = own.get(name) {
                                    found |= take(all, out);
                                }
                            }
                        }
                        if found {
                            return;
                        }
                        if let Some(made) = self
                            .item(*class)
                            .and_then(|i| library::of_list(word, &i, &back()))
                        {
                            out.back.push(made);
                            return;
                        }
                        out.unknown |= *class != OBJECT || !self.class(*class).open;
                    }
                }
            }
            Ty::Core(of) => {
                if !take(added(of), out) {
                    let made = match library::itself(name) {
                        true => ty.clone(),
                        false => library::of_core(name),
                    };
                    out.back.push(made);
                }
            }
            Ty::List(item) => {
                if !take(added("Array"), out) {
                    out.back.push(match library::itself(name) {
                        true => ty.clone(),
                        false => library::of_list(name, item, &back()).unwrap_or(Ty::Outside),
                    });
                }
            }
            Ty::Map(..) => {
                if !take(added("Hash"), out) {
                    out.back.push(match library::itself(name) {
                        true => ty.clone(),
                        false => library::of_map(name, ty, &back()).unwrap_or(Ty::Outside),
                    });
                }
            }
            Ty::Outside | Ty::Block(_) => out.back.push(Ty::Outside),
            Ty::Many | Ty::Unknown | Ty::Same | Ty::Made | Ty::Any(_) => out.unknown = true,
        }
    }
}

fn var(class: u32, on_class: bool, name: &Arc<str>) -> Var {
    match name.as_bytes() {
        [b'$', ..] => (OBJECT, false, name.clone()),
        [b'@', b'@', ..] => (class, false, name.clone()),
        _ => (class, on_class, name.clone()),
    }
}

/// A result where the method was called on this.
fn as_seen(result: Ty, on: &Ty) -> Ty {
    if !result
        .parts()
        .iter()
        .any(|t| matches!(t, Ty::Same | Ty::Made))
    {
        return result;
    }
    join(result.parts().iter().map(|part| match (part, on) {
        (Ty::Same, on) => on.clone(),
        (Ty::Made, Ty::Cls(class)) => Ty::Obj(*class),
        (Ty::Made, _) => Ty::Unknown,
        (part, _) => part.clone(),
    }))
}

/// Ruby's own classes by the name of a constant.
fn plain(class: &Expr) -> Ty {
    let Expr::Const(path) = class else {
        return Ty::Outside;
    };
    match path.last().map_or("", |n| &**n) {
        "String" => Ty::Core("String"),
        "Symbol" => Ty::Core("Symbol"),
        "Integer" => Ty::Core("Integer"),
        "Array" => Ty::List(Box::default()),
        "Hash" => Ty::Map(Box::default(), Vec::new()),
        _ => Ty::Outside,
    }
}
