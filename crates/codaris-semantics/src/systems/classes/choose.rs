//! Which of several methods with one name a call means, as Java, C# and Kotlin choose: by the number of arguments, their types, what a lambda
//! takes and hands back, and at last the one that asks for most.

use super::super::{Id, Names, Ty, Written};
use super::{kotlin, library, At, Classes, Func, MAX_ALIKE};

/// More definitions than this are no answer to what a call means.
pub(in super::super) const MAX_LEFT: usize = 4;

/// What is known of a lambda's result before its callee is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Back {
    /// A block that returns nothing.
    Nothing,
    /// A value that cannot stand alone: `() => 5`.
    Value,
    /// A call or an assignment: with a result or for its effect.
    Either,
}

fn mentions(written: &Written, name: &str) -> bool {
    match written {
        Written::Path(path, args) => {
            path.len() == 1 && &*path[0] == name || args.iter().any(|a| mentions(a, name))
        }
        Written::Tuple(parts) | Written::Traits(parts) => parts.iter().any(|p| mentions(p, name)),
        Written::Fn(takes, back) => takes.iter().any(|p| mentions(p, name)) || mentions(back, name),
        Written::Binding(_, inner) => mentions(inner, name),
        _ => false,
    }
}

impl<const SHARP: bool> Classes<SHARP> {
    /// The parameter an argument is for: the one it names, or the next in line.
    /// `skip` parameters are filled already: the receiver of a C# extension method.
    pub(super) fn place(
        func: &Func,
        name: Option<&str>,
        index: usize,
        skip: usize,
    ) -> Option<usize> {
        match name {
            // Behind the brackets: `each(3) { … }`.
            Some(kotlin::LAST) => func.params.len().checked_sub(1).filter(|at| *at >= skip),
            Some(name) => func.names.iter().position(|n| &**n == name),
            None => Some(index + skip),
        }
    }

    /// Picks among methods of one name by the arguments given.
    pub(super) fn pick(
        &self,
        found: Vec<(Id, Names)>,
        args: &[Ty],
        called: &[Option<&str>],
        skip: usize,
    ) -> Vec<(Id, Names)> {
        // One that is meant only where nothing else is.
        let late = |id: &Id| !SHARP && self.func(*id).is_some_and(|f| f.marks.late);
        let (last, first): (Vec<_>, Vec<_>) = found.into_iter().partition(|(id, _)| late(id));
        if !last.is_empty() {
            let best = self.fitting(first.clone(), args, called, skip);
            if !best.is_empty() {
                return self.closest(best, args, called, skip);
            }
        }
        let all = last.into_iter().chain(first).collect();
        self.closest(self.fitting(all, args, called, skip), args, called, skip)
    }

    /// Leaves out the methods that the type arguments of a call rule out: with some written, those with another number of type
    /// parameters; in C# without any, those with one that no argument tells: `T Make<T>(string name)`.
    pub(super) fn typed(
        &self,
        mut found: Vec<(Id, Names)>,
        explicit: usize,
        args: &[Ty],
        called: &[Option<&str>],
        skip: usize,
    ) -> Vec<(Id, Names)> {
        let can = |id: &Id| {
            let Some(func) = self.func(*id) else {
                return true;
            };
            // `int IShelf.Count()` is reached through the interface alone.
            if func.marks.hidden {
                return false;
            }
            if explicit > 0 {
                return func.generics.len() == explicit;
            }
            let tells = |index: usize, name: &str| {
                let called = called.get(index).copied().flatten();
                let Some(place) = Self::place(func, called, index, skip) else {
                    return false;
                };
                let last = func.params.len().saturating_sub(1);
                let wanted = func.params.get(place.min(last));
                wanted.is_some_and(|wanted| match (&args[index], wanted) {
                    // A lambda tells what it hands back, and not what it is given.
                    (Ty::Fn(own, _), Written::Path(path, inner))
                        if own.iter().all(|t| !t.is_known()) && !inner.is_empty() =>
                    {
                        let name_of = path.last().map_or("", |p| &**p);
                        !library::gives_nothing(name_of)
                            && inner.last().is_some_and(|back| mentions(back, name))
                    }
                    _ => mentions(wanted, name),
                })
            };
            !SHARP
                || func.generics.iter().all(|(name, _)| {
                    func.params.iter().take(skip).any(|p| mentions(p, name))
                        || (0..args.len()).any(|index| tells(index, name))
                })
        };
        // `Parse<Head, Tail>(args)` is no `Parse<T>(args)`.
        let strict = SHARP && explicit > 0;
        if strict || found.len() > 1 && found.iter().any(|(id, _)| can(id)) {
            found.retain(|(id, _)| can(id));
        }
        found
    }

    /// All with the highest score.
    fn fitting(
        &self,
        found: Vec<(Id, Names)>,
        args: &[Ty],
        called: &[Option<&str>],
        skip: usize,
    ) -> Vec<(Id, Names)> {
        if found.len() > MAX_ALIKE {
            return Vec::new();
        }
        let count = args.len();
        let mut best: Vec<(Id, Names)> = Vec::new();
        let mut most = 0;
        for (id, names) in found {
            let Some(func) = self.func(id) else { continue };
            if !SHARP && func.marks.hidden {
                continue;
            }
            let room = func.params.len().saturating_sub(skip);
            // With the value it is called on among the arguments.
            let least = self.shorter.get(&id).copied().unwrap_or(func.least);
            let least = least + usize::from(SHARP && func.marks.extends && skip == 0);
            if count < least || count > room && !func.open {
                continue;
            }
            // `Print(copies: 3)` leaves out what has to be given.
            if SHARP && called.iter().any(Option::is_some) {
                let filled: Vec<Option<usize>> = (0..count)
                    .map(|index| {
                        Self::place(func, called.get(index).copied().flatten(), index, skip)
                    })
                    .collect();
                if (skip..skip + least).any(|must| !filled.contains(&Some(must))) {
                    continue;
                }
            }
            let mut names = names;
            for (name, _) in &func.generics {
                names.insert(name.clone(), Ty::Param(name.clone(), Vec::new()));
            }
            // What the type parameters are bound to counts for whether an argument fits.
            let mut bound = names.clone();
            if SHARP {
                let at = At {
                    file: id.0,
                    inside: self.holder(id),
                };
                self.open(&func.generics, at, &mut bound);
            }
            let mut score = Some(0);
            for (index, given) in args.iter().enumerate() {
                let called = called.get(index).copied().flatten();
                let Some(place) = Self::place(func, called, index, skip) else {
                    score = None;
                    break;
                };
                let wanted = match called.is_some() && func.behind > 0 {
                    true => self.whole(id, place, &bound),
                    false => self.param(id, place, &bound),
                };
                let direct = self.fits(given, &wanted);
                // `T... rest` given the array whole.
                let array = matches!(given, Ty::Ext(n, _) if &**n == "[]");
                // Kotlin asks for a `*` before it.
                let array = array && !library::numbers_are_strict();
                let whole = func.open && array && count == room && place + 1 == func.params.len();
                let whole = whole.then(|| self.fits(given, &self.whole(id, place, &bound)));
                score = score.zip(direct.max(whole.flatten())).map(|(a, b)| a + b);
            }
            let Some(score) = score else { continue };
            // Fixed parameters before `T...`, and all given before defaults.
            let score = score * 4 + u32::from(!func.open) * 2 + u32::from(room == count);
            if best.is_empty() || score > most {
                most = score;
                best = vec![(id, names)];
            } else if score == most {
                best.push((id, names));
            }
        }
        best
    }

    /// Of several that fit equally well, the one whose parameters are the narrowest, where one is so for every argument.
    /// An argument of unknown type in a place where they differ leaves the question open.
    fn closest(
        &self,
        best: Vec<(Id, Names)>,
        args: &[Ty],
        called: &[Option<&str>],
        skip: usize,
    ) -> Vec<(Id, Names)> {
        if best.len() < 2 || best.len() > 16 {
            return best;
        }
        let asked: Vec<(bool, Vec<Ty>)> = best
            .iter()
            .map(|(id, names)| {
                let Some(func) = self.func(*id) else {
                    return (false, Vec::new());
                };
                let wanted = args.iter().enumerate().map(|(index, _)| {
                    let called = called.get(index).copied().flatten();
                    let place = Self::place(func, called, index, skip);
                    place.map_or(Ty::Unknown, |place| self.param(*id, place, names))
                });
                (func.generics.is_empty(), wanted.collect())
            })
            .collect();
        let beats = |a: usize, b: usize| {
            let ((plain_a, a), (plain_b, b)) = (&asked[a], &asked[b]);
            if a.len() != args.len() || b.len() != args.len() {
                return false;
            }
            let mut narrower = false;
            for ((a, b), given) in a.iter().zip(b).zip(args) {
                if a == b {
                    continue;
                }
                let lambda = matches!(given, Ty::Fn(..))
                    || matches!(given, Ty::Ext(n, _) if &**n == kotlin::LAMBDA);
                if !given.is_known() || lambda {
                    return false;
                }
                let (to, back) = (self.fits(a, b), self.fits(b, a));
                match (to, back) {
                    (Some(n), None) if n > 0 => narrower = true,
                    (Some(n), Some(m)) if n > m => narrower = true,
                    (Some(n), Some(m)) if n == m && n > 0 => {}
                    _ => return false,
                }
            }
            narrower || *plain_a && !*plain_b
        };
        let first = (0..best.len()).find(|a| (0..best.len()).all(|b| *a == b || beats(*a, b)));
        match first {
            Some(at) => best.into_iter().skip(at).take(1).collect(),
            None => best,
        }
    }

    /// How well a lambda that hands back `back` stands for a function type; `None` where it cannot.
    pub(super) fn hands_back(
        &self,
        back: Back,
        waits: bool,
        result: &Ty,
        wanted: &Ty,
    ) -> Option<u32> {
        let nothing = |ty: &Ty| matches!(ty, Ty::Ext(n, _) if &**n == "void");
        let asked = match wanted {
            Ty::Ext(name, args) => match library::handed_back(name, args) {
                Some(ty) => ty,
                None if library::gives_nothing(name) => Ty::ext("void", Vec::new()),
                None => return Some(1),
            },
            Ty::Own(id, args) => {
                let Some(method) = self.only_method(*id) else {
                    return Some(1);
                };
                self.returned(method, &self.given(*id, args), &[], &[], 0)
            }
            _ => return Some(1),
        };
        if waits {
            // `async () => …` hands a task back, with a value in it or without.
            let task = matches!(&asked, Ty::Ext(n, _) if matches!(&**n, "Task" | "ValueTask"));
            return match (&asked, back) {
                (asked, _) if nothing(asked) => Some(0),
                (Ty::Ext(_, args), Back::Nothing) if task => args.is_empty().then_some(3),
                (Ty::Ext(_, args), Back::Value) if task => (!args.is_empty()).then_some(3),
                (Ty::Ext(_, args), Back::Either) if task => match (args.first(), nothing(result)) {
                    (None, true) => Some(3),
                    (None, false) => Some(1),
                    (Some(_), true) => None,
                    (Some(inner), false) => self.fits(result, inner).map(|n| 2 + n.min(1)),
                },
                (Ty::Param(..) | Ty::Unknown, _) => Some(1),
                _ => None,
            };
        }
        match (nothing(&asked), back) {
            (true, Back::Nothing) => Some(3),
            (true, Back::Value) => None,
            (true, Back::Either) => Some(1 + u32::from(nothing(result)) * 2),
            (false, Back::Nothing) => None,
            (false, _) if nothing(result) => None,
            (false, _) => {
                let most = if SHARP { 4 } else { 2 };
                self.fits(result, &asked).map(|n| 2 + n.min(most))
            }
        }
    }
}
