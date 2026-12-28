//! Questions about one definition: who calls it, what it calls, what replaces it, and by which calls one function
//! reaches another. Only files that can name the definition are read.

use crate::infer::*;
use crate::ir::*;
use crate::resolve::{constructs, Link, LinkKind, Place, Status, SymSet};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

/// Which kinds of uses to collect in `Program::uses_filtered`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsesKind {
    All,
    CallsOnly,
    ImplementationsOnly,
}

/// Files one question may read, names a definition may go by, and places that may be resolved for it.
const MAX_FILES: usize = 1_500;
const MAX_NAMES: usize = 24;
const MAX_PLACES: usize = 20_000;

/// How sure a relationship is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// A compiler or language server said so, for this very source.
    Compiler,
    /// Follows from imports, scopes and types in the source.
    Inferred,
    /// The call is bound to a method that this one replaces: which of them runs is decided at run time.
    Possible,
    /// Same name, but what it is bound to could not be found out.
    Unresolved,
    /// Same name, bound to another definition or to a package.
    Elsewhere,
}

#[derive(Clone, Debug, Serialize)]
pub struct Relation {
    pub link: Link,
    pub tier: Tier,
    /// Which of the definitions asked about.
    #[serde(skip)]
    pub target: Option<usize>,
    /// The definition the call is bound to, where it is not the one asked about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<Place>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Incoming {
    pub relations: Vec<Relation>,
    /// Files read, and files that could not be.
    pub files: usize,
    pub unread: usize,
    /// More files, names or places than one question may look at.
    pub capped: bool,
    /// Other names it goes by, such as import aliases.
    pub names: Vec<String>,
}

/// One step of a chain of calls: `relation.link.from` calls the definition `depth - 1` steps from the target.
#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub depth: usize,
    /// Index of the step this one leads to; `None` where it is the definition asked about.
    pub next: Option<usize>,
    /// The least sure relationship between here and the target.
    pub tier: Tier,
    pub relation: Relation,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Reach {
    pub steps: Vec<Step>,
    pub capped: bool,
    pub unread: usize,
}

fn last_name(f: &File, mut expr: ExprId) -> Option<Sym> {
    loop {
        match f.exprs[expr as usize].kind {
            Expr::Name(name) | Expr::Member(_, name) => return Some(name),
            Expr::Cast(_, inner) | Expr::Same(inner) => expr = inner,
            _ => return None,
        }
    }
}

/// What an import path ends in: `./core/schemas.js` → `schemas`, `./core/index` → `core`.
fn stem(path: &str) -> &str {
    let mut parts = path.rsplit(['/', '.']).filter(|p| {
        !matches!(
            *p,
            "" | "js" | "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "d" | "index"
        )
    });
    parts.next().unwrap_or(path)
}

impl Program {
    /// The declaration that stands for all overloads of a function.
    /// Prefers the declaration with a body (matching `add_target`), falling back to `.min()`.
    pub fn whole(&self, at: At) -> At {
        let def = self.def(at);
        let function = |d: DefId| {
            matches!(
                self.def((at.0, d)).kind,
                DefKind::Function | DefKind::Method | DefKind::Class
            )
        };
        if !function(at.1) {
            return at;
        }
        if def.also.is_empty() {
            return at;
        }
        let mut with_body: Option<DefId> = None;
        let mut any: Option<DefId> = None;
        for d in def.also.iter().copied().chain([at.1]) {
            if !function(d) {
                continue;
            }
            any = Some(any.map_or(d, |cur| cur.min(d)));
            if self.def((at.0, d)).has_body {
                with_body = Some(with_body.map_or(d, |cur| cur.min(d)));
            }
        }
        (at.0, with_body.or(any).unwrap_or(at.1))
    }

    /// `Outer.inner`: the definitions around a definition, then its own name.
    pub fn qualified(&self, at: At) -> String {
        let mut parts = Vec::new();
        let mut here = Some(at.1);
        while let Some(id) = here {
            let def = self.def((at.0, id));
            if let Some(name) = def.name {
                parts.push(self.names.text(name).to_string());
            }
            here = match def.this {
                This::Def(class) if def.kind == DefKind::Method && class != id => Some(class),
                _ => def.parent,
            };
            if parts.len() > 8 {
                break;
            }
        }
        parts.reverse();
        parts.join(".")
    }

    /// Definitions of a name. `owner` is a class, function or module around it; `path` the file it stands in.
    pub fn definitions_of(
        &mut self,
        name: &str,
        owner: Option<&str>,
        path: Option<&str>,
    ) -> Vec<At> {
        let files = match path {
            Some(path) => vec![path.to_owned()],
            None => self.source.containing(name),
        };
        let mut out: BTreeSet<At> = BTreeSet::new();
        for path in files.into_iter().take(MAX_FILES) {
            let Some(file) = self.load(&path) else {
                continue;
            };
            let sym = self.names.id(name);
            let f = self.file(file);
            for (id, def) in f.defs.iter().enumerate() {
                if def.name != Some(sym) || def.kind == DefKind::Signature && def.parent.is_none() {
                    continue;
                }
                let at = (file, id as DefId);
                let around = self.qualified(at);
                let inside = around.strip_suffix(name).unwrap_or_default();
                let fits = owner.is_none_or(|owner| {
                    inside.split('.').any(|part| part == owner) || stem(&path) == owner
                });
                if fits {
                    out.insert(self.whole(at));
                }
            }
        }
        let mut out: Vec<At> = out.into_iter().collect();
        self.sort_by_place(&mut out);
        out
    }

    /// Files are numbered as they are read, which depends on earlier questions; answers must not.
    pub(crate) fn sort_by_place(&self, all: &mut [At]) {
        all.sort_by_cached_key(|at| (self.file(at.0).path.to_string(), at.1));
    }

    /// The definition whose name is written at a place, or the innermost one around it.
    pub fn definition_at(&mut self, path: &str, line: u32) -> Option<At> {
        let file = self.load(path)?;
        let f = self.file(file);
        let named = |d: &Def| d.name.is_some() && d.kind != DefKind::Signature;
        let all = f.defs.iter().enumerate().filter(|(_, d)| named(d));
        let on_line = all.clone().find(|(_, d)| f.line(d.name_at) == line);
        let around = all
            .filter(|(_, d)| f.line(d.start) <= line && line <= f.line(d.end))
            .min_by_key(|(_, d)| d.end - d.start);
        on_line
            .or(around)
            .map(|(id, _)| self.whole((file, id as DefId)))
    }

    /// Names under which a definition can be written: its own, and those that imports, exports and constants give it.
    /// Returns `(names, own_files, alias_files, capped)` so each pass scans only files that can hold its symbols.
    fn aliases(&mut self, target: At) -> (Vec<Sym>, BTreeSet<String>, BTreeSet<String>, bool) {
        let mut names: Vec<Sym> = Vec::new();
        let mut own_files: BTreeSet<String> = BTreeSet::new();
        let mut alias_files: BTreeSet<String> = BTreeSet::new();
        let mut total_files: usize = 0;
        let mut capped = false;
        let mut queue: VecDeque<Sym> = self.def(target).name.into_iter().collect();
        let own = self.file(target.0);
        let own_name = self.def(target).name;
        let goal: Vec<At> = [target].into_iter().chain(self.twin(target)).collect();
        if own_name.is_some() {
            own_files.insert(own.path.to_string());
        } else {
            alias_files.insert(own.path.to_string());
        }
        total_files += 1;
        let mut modules: BTreeSet<String> = BTreeSet::new();
        if self.def(target).name.is_none() {
            modules.insert(own.path.to_string());
        }
        loop {
            while let Some(name) = queue.pop_front() {
                if self.worked >= self.patience {
                    capped = true;
                    break;
                }
                if names.contains(&name) || name == self.s.default && Some(name) != own_name {
                    continue;
                }
                if names.len() >= MAX_NAMES {
                    capped = true;
                    break;
                }
                names.push(name);
                let is_own = Some(name) == own_name;
                let found = self.source.containing(&self.text(name));
                for path in found {
                    if self.worked >= self.patience {
                        capped = true;
                        break;
                    }
                    let seen = own_files.contains(&path) || alias_files.contains(&path);
                    if total_files >= MAX_FILES && !seen {
                        capped = true;
                        break;
                    }
                    if !seen {
                        total_files += 1;
                    }
                    let Some(file) = self.load(&path) else {
                        if is_own {
                            own_files.insert(path);
                        } else {
                            alias_files.insert(path);
                        }
                        continue;
                    };
                    if self.renamed(file, name, &goal, &mut queue) {
                        modules.insert(path.clone());
                    }
                    if is_own {
                        own_files.insert(path);
                    } else {
                        alias_files.insert(path);
                    }
                }
            }
            if self.worked >= self.patience {
                capped = true;
                break;
            }
            // `export default f`, `module.exports = f`: whoever imports that file chooses the name.
            let Some(module) = modules.pop_first() else {
                break;
            };
            let word = stem(&module).to_owned();
            // Pre-filter default-export importers by `/{word}` so short stems like `locales/no.ts`
            // ("no") do not load hundreds of unrelated files mentioning "no" in code or prose.
            let mut candidates = self.source.containing(&format!("/{word}"));
            if candidates.is_empty() && word.len() > 2 {
                let bare = self.source.containing(&word);
                if bare.len() <= 64 {
                    candidates = bare;
                }
            }
            for path in candidates.into_iter().take(MAX_FILES) {
                let Some(file) = self.load(&path) else {
                    continue;
                };
                let f = self.file(file);
                let leads = |m: Sym| stem(&self.text(m)) == word;
                for import in &f.imports {
                    if import.name == self.s.default && leads(import.module) {
                        queue.push_back(import.local);
                    }
                }
                for scope in &f.scopes {
                    for (name, bindings) in &scope.names {
                        let whole =
                            |b: &Binding| matches!(b.kind, Bind::Import(m, None, true) if leads(m));
                        if bindings.iter().any(whole) {
                            queue.push_back(*name);
                        }
                    }
                }
                for (name, exports) in &f.exports {
                    let from = |e: &Export| matches!(e, Export::From(m, n) if *n == self.s.default && leads(*m));
                    if exports.iter().any(from) {
                        queue.push_back(*name);
                    }
                }
            }
        }
        (names, own_files, alias_files, capped)
    }

    /// Collects the other names a file gives to `name`; `true` when it is what the file exports as a whole. Only
    /// names that are known to stand for it: of `const a = A.create; const b = B.create` one is meant, and what cannot be
    /// resolved here cannot be resolved where it is used either.
    fn renamed(&mut self, file: FileId, name: Sym, goal: &[At], queue: &mut VecDeque<Sym>) -> bool {
        enum Way {
            Bound(ScopeId),
            Value(ExprId),
            Export,
        }
        let is_method = goal
            .iter()
            .all(|g| matches!(self.def(*g).this, This::Def(_)));
        let f = self.file(file);
        let is = |e: ExprId| last_name(&f, e) == Some(name);
        let mut found: BTreeMap<Sym, Vec<Way>> = BTreeMap::new();
        for (scope, one) in f.scopes.iter().enumerate() {
            for (local, bindings) in &one.names {
                if *local == name {
                    continue;
                }
                let mut matched = false;
                for b in bindings {
                    matched = match &b.kind {
                        Bind::Import(module, Some(n), _) if *n == name => {
                            !is_method && !matches!(self.module(file, *module), Slot::Outside)
                        }
                        Bind::Var(var) => match var.path[..] {
                            [] => var.from == From::Value && var.value.is_some_and(is),
                            [crate::ir::Step::Key(key)] => key == name,
                            _ => false,
                        },
                        _ => false,
                    };
                    if matched {
                        break;
                    }
                }
                if matched {
                    let way = Way::Bound(scope as ScopeId);
                    found.entry(*local).or_default().push(way);
                }
            }
        }
        for expr in &f.exprs {
            if let Expr::Object(props) = &expr.kind {
                for prop in props {
                    if let Some(key) = prop.name.filter(|k| *k != name && is(prop.value)) {
                        found.entry(key).or_default().push(Way::Value(prop.value));
                    }
                }
            }
        }
        for added in f.added.iter().filter(|a| a.name != name && is(a.value)) {
            let way = Way::Value(added.value);
            found.entry(added.name).or_default().push(way);
        }
        let mut whole = f.export_equals.is_some_and(|e| {
            is(e) || matches!(f.literal(e), Some(d) if f.defs[d as usize].name == Some(name))
        });
        for (as_name, exports) in &f.exports {
            let mut matched = false;
            for e in exports {
                matched = match e {
                    Export::Local(n) => *n == name,
                    Export::From(module, n) if *n == name => {
                        !is_method && !matches!(self.module(file, *module), Slot::Outside)
                    }
                    Export::Value(value) => {
                        let own = |d: DefId| f.defs[d as usize].name == Some(name);
                        is(*value) || f.literal(*value).is_some_and(own)
                    }
                    Export::From(..) | Export::Namespace(_) => false,
                };
                if matched {
                    break;
                }
            }
            if matched {
                if *as_name == self.s.default {
                    whole = true;
                } else if *as_name != name {
                    found.entry(*as_name).or_default().push(Way::Export);
                }
            }
        }
        for (other, ways) in found {
            let leads = ways.into_iter().any(|way| {
                self.begin();
                let seen = &mut HashSet::new();
                let hits = match way {
                    Way::Bound(scope) => self.named(file, scope, other, Space::Any, u32::MAX, seen),
                    Way::Value(value) => self.expr_hits(file, value),
                    Way::Export => self.exported(file, other, Space::Any, seen),
                };
                let to = self.leads_to(&hits);
                to.iter().any(|t| goal.contains(&self.whole(*t)))
            });
            if leads {
                queue.push_back(other);
            }
        }
        if whole {
            self.begin();
            let hits = self.exported(file, self.s.default, Space::Any, &mut HashSet::new());
            let to = self.leads_to(&hits);
            whole = to.iter().any(|t| goal.contains(&self.whole(*t)));
        }
        whole
    }

    /// Named definitions of a file that other code can reach.
    pub fn definitions_in(&mut self, path: &str) -> Vec<At> {
        let Some(file) = self.load(path) else {
            return Vec::new();
        };
        let f = self.file(file);
        let local = |d: &Def| {
            let parent = d.parent.map(|p| f.defs[p as usize].kind);
            matches!(parent, Some(DefKind::Function | DefKind::Method))
        };
        let all = f.defs.iter().enumerate();
        let named = all.filter(|(_, d)| d.name.is_some() && d.kind != DefKind::Signature);
        let mut out: Vec<At> = named
            .filter(|(_, d)| !local(d))
            .map(|(id, _)| self.whole((file, id as DefId)))
            .collect();
        out.dedup();
        out
    }

    /// Places in other files that use a variable which stands at the top of this one.
    pub fn variable_uses(&mut self, path: &str) -> (Vec<Link>, bool) {
        let Some(file) = self.load(path) else {
            return (Vec::new(), false);
        };
        let f = self.file(file);
        let top = f.scopes.first().into_iter().flat_map(|s| &s.names);
        let held = top.filter(|(_, all)| all.iter().any(|b| matches!(b.kind, Bind::Var(_))));
        let mut names: Vec<Sym> = held.map(|(name, _)| *name).collect();
        names.sort_by_key(|n| self.text(*n));
        let syms = SymSet::from_iter(names.iter().copied());
        let mut paths: BTreeSet<String> = BTreeSet::new();
        for name in &names {
            paths.extend(self.source.containing(&self.text(*name)));
        }
        let capped = paths.len() > MAX_FILES;
        let mut out = Vec::new();
        for other in paths.iter().filter(|p| *p != path).take(MAX_FILES) {
            for (link, _) in self.resolved_syms(other, &syms, UsesKind::All) {
                if link.variable == Some(file) {
                    out.push(link);
                }
            }
        }
        (out, capped)
    }

    /// One line of a file, as it was read, in O(1) via `f.lines`.
    pub fn line(&mut self, path: &str, line: u32) -> Option<String> {
        let file = self.load(path)?;
        let f = &self.files[file as usize];
        let index = (line as usize).checked_sub(1)?;
        let start = *f.lines.get(index)? as usize;
        if start >= f.source.len() {
            return None;
        }
        let end = f
            .lines
            .get(index + 1)
            .map_or(f.source.len(), |&next| next as usize);
        let slice = f.source.get(start..end)?;
        let slice = slice.strip_suffix('\n').unwrap_or(slice);
        let slice = slice.strip_suffix('\r').unwrap_or(slice);
        Some(slice.to_owned())
    }

    /// Did a file parse in full?
    pub fn is_sound(&mut self, path: &str) -> bool {
        self.load(path)
            .is_some_and(|file| !self.files[file as usize].has_errors)
    }

    /// Methods that a method replaces, all the way up.
    pub fn replaced(&mut self, target: At) -> Vec<At> {
        let mut out: Vec<At> = Vec::new();
        let mut queue = vec![target];
        while let Some(at) = queue.pop() {
            let def = self.def(at);
            let (This::Def(class), Some(name)) = (def.this, def.name) else {
                continue;
            };
            if &*self.text(name) == "constructor" || &*self.text(name) == "__init__" {
                continue;
            }
            self.begin();
            for above in self.overridden((at.0, class), name) {
                let above = self.whole(above);
                if above != target && !out.contains(&above) && out.len() < 32 {
                    out.push(above);
                    queue.push(above);
                }
            }
        }
        out
    }

    /// The same declaration in a stub (`x.pyi`, `x.d.ts`) and in the module beside it.
    pub(crate) fn twin(&mut self, at: At) -> Option<At> {
        let path = self.files[at.0 as usize].path.to_string();
        let other = if let Some(base) = path.strip_suffix(".pyi") {
            format!("{base}.py")
        } else if let Some(base) = path.strip_suffix(".py") {
            format!("{base}.pyi")
        } else if let Some(base) = path.strip_suffix(".d.ts") {
            format!("{base}.js")
        } else {
            format!("{}.d.ts", path.strip_suffix(".js")?)
        };
        if !self.project.has(&other) {
            return None;
        }
        let file = self.load(&other)?;
        let wanted = self.qualified(at);
        let count = self.files[file as usize].defs.len() as DefId;
        let name = self.def(at).name;
        (0..count)
            .find(|d| self.def((file, *d)).name == name && self.qualified((file, *d)) == wanted)
            .map(|d| self.whole((file, d)))
    }

    /// A definition whose name stands on that very line: with the same name, or the only one.
    pub(crate) fn named_on(&mut self, path: &str, line: u32, name: &str) -> Option<At> {
        let file = self.load(path)?;
        let f = self.file(file);
        let here = |d: &&(usize, &Def)| d.1.name.is_some() && f.line(d.1.name_at) == line;
        let all: Vec<(usize, &Def)> = f.defs.iter().enumerate().collect();
        let all: Vec<&(usize, &Def)> = all.iter().filter(here).collect();
        let same = |d: &&&(usize, &Def)| d.1.name.is_some_and(|n| *self.text(n) == *name);
        let only = (all.len() == 1).then(|| all.first()).flatten();
        let found = all.iter().find(same).or(only)?;
        Some((file, found.0 as DefId))
    }

    /// Everything that calls, names, imports, extends or replaces a definition.
    pub fn incoming(&mut self, target: At) -> Incoming {
        self.incoming_filtered(target, UsesKind::All)
    }

    /// Uses of a definition restricted to `kind`, excluding unrelated `Elsewhere` hits.
    pub fn incoming_filtered(&mut self, target: At, kind: UsesKind) -> Incoming {
        let mut out = self.uses_filtered(&[target], kind);
        out.relations.retain(|r| r.tier < Tier::Elsewhere);
        out
    }

    /// Every place that writes the name of one of these definitions, and which of them it is bound to, if any.
    pub fn uses(&mut self, wanted: &[At]) -> Incoming {
        self.uses_filtered(wanted, UsesKind::All)
    }

    /// Places writing one of these definitions, pushing `UsesKind` filtering into file link scanning.
    pub fn uses_filtered(&mut self, wanted: &[At], kind: UsesKind) -> Incoming {
        let mut names: Vec<Sym> = Vec::new();
        let mut own_files: BTreeSet<String> = BTreeSet::new();
        let mut alias_files: BTreeSet<String> = BTreeSet::new();
        let mut capped = false;
        let mut targets: Vec<(At, usize)> = Vec::new();
        let mut above: Vec<(At, usize)> = Vec::new();
        let mut own: Vec<Sym> = Vec::new();
        for (index, target) in wanted.iter().enumerate() {
            let target = self.whole(*target);
            own.extend(self.def(target).name);
            let (more, own_places, alias_places, cut) = self.aliases(target);
            capped |= cut;
            names.extend(more);
            own_files.extend(own_places);
            alias_files.extend(alias_places);
            targets.push((target, index));
            targets.extend(self.twin(target).map(|t| (t, index)));
            if kind != UsesKind::ImplementationsOnly {
                above.extend(self.replaced(target).into_iter().map(|t| (t, index)));
            }
        }
        let own_syms = SymSet::from_iter(own.iter().copied());
        let alias_syms =
            SymSet::from_iter(names.iter().copied().filter(|s| !own_syms.contains(*s)));
        let own_words: BTreeSet<String> = own.iter().map(|n| self.text(*n).to_string()).collect();
        let alias_words: BTreeSet<String> = names
            .iter()
            .copied()
            .filter(|s| !own_syms.contains(*s))
            .map(|n| self.text(n).to_string())
            .collect();
        let mut out = Incoming {
            names: alias_words.into_iter().collect(),
            ..Incoming::default()
        };
        let mut places = 0;
        // Its own names first: an alias as common as `parse` must not use up what the question may cost.
        let passes: [(bool, &BTreeSet<String>, &SymSet); 2] = [
            (true, &own_files, &own_syms),
            (false, &alias_files, &alias_syms),
        ];
        'passes: for (first, pass_files, syms) in passes {
            if syms.is_empty() {
                continue;
            }
            for path in pass_files {
                if self.worked >= self.patience {
                    capped = true;
                    break 'passes;
                }
                let seen_before = !first && own_files.contains(path);
                if self.load(path).is_none() {
                    if !seen_before {
                        out.unread += 1;
                    }
                    continue;
                }
                if !seen_before {
                    out.files += 1;
                }
                if places > MAX_PLACES {
                    capped = true;
                    break 'passes;
                }
                for (link, to) in self.resolved_syms(path, syms, kind) {
                    places += 1;
                    let hit = |all: &[(At, usize)]| {
                        to.iter().find_map(|t| {
                            let t = self.whole(*t);
                            all.iter().find(|(a, _)| *a == t).copied()
                        })
                    };
                    let bound = hit(&targets);
                    let replaced = hit(&above).filter(|_| link.kind == LinkKind::Call);
                    let unknown = matches!(link.status, Status::Unresolved | Status::Value);
                    let tier = match (bound, replaced) {
                        (Some(_), _) if link.compiled => Tier::Compiler,
                        (Some(_), _) => Tier::Inferred,
                        (None, Some(_)) => Tier::Possible,
                        _ if !own_words.contains(&link.name) => continue,
                        _ if unknown => Tier::Unresolved,
                        _ => Tier::Elsewhere,
                    };
                    let through = replaced.filter(|_| bound.is_none());
                    out.relations.push(Relation {
                        link,
                        tier,
                        target: bound.or(replaced).map(|(_, index)| index),
                        through: through.map(|(t, _)| self.place(t)),
                    });
                }
                if self.worked >= self.patience {
                    capped = true;
                    break 'passes;
                }
            }
        }
        out.capped = capped;
        out
    }

    /// The names written inside a definition and what each leads to.
    pub fn outgoing(&mut self, target: At) -> Vec<Link> {
        let f = self.file(target.0);
        let def = &f.defs[target.1 as usize];
        let mut spans: Vec<(u32, u32)> = vec![(def.start, def.end)];
        spans.extend(def.also.iter().map(|d| {
            let other = &f.defs[*d as usize];
            (other.start, other.end)
        }));
        let inside = |line: u32, column: u32| {
            let at = f.lines[line as usize - 1] + column;
            spans.iter().any(|(start, end)| *start <= at && at < *end)
        };
        let path = f.path.to_string();
        let links = self.resolved(&path, &|_| true);
        links
            .into_iter()
            .map(|(link, _)| link)
            .filter(|l| inside(l.line, l.column))
            .collect()
    }

    /// Definitions that stand or fall with this one: a class and its constructor, which `Store()` runs without naming it,
    /// and the functions around a nested one, which hold its code and are what others call.
    pub(crate) fn together(&self, at: At) -> Vec<At> {
        let f = &self.files[at.0 as usize];
        let constructs = |def: &Def| {
            def.kind == DefKind::Method && def.name.is_some_and(|n| constructs(&self.text(n)))
        };
        let mut out = Vec::new();
        let def = self.def(at);
        if def.kind == DefKind::Class {
            for (id, method) in f.defs.iter().enumerate() {
                if matches!(method.this, This::Def(class) if class == at.1) && constructs(method) {
                    out.push(self.whole((at.0, id as DefId)));
                }
            }
            return out;
        }
        let mut here = def;
        loop {
            if constructs(here) {
                if let This::Def(class) = here.this {
                    out.push(self.whole((at.0, class)));
                }
            }
            let Some(parent) = here.parent else { break };
            here = &f.defs[parent as usize];
            if !matches!(here.kind, DefKind::Function | DefKind::Method) {
                break;
            }
            out.push(self.whole((at.0, parent)));
        }
        out
    }

    /// Chains that end in one of `targets`, nearest first: of calls, or with `all` of every use that can carry a change.
    /// With `source`, only until that definition is reached. At most `limit` definitions are followed.
    pub fn reach(
        &mut self,
        targets: &[At],
        source: Option<At>,
        all: bool,
        depth: usize,
        limit: usize,
    ) -> Reach {
        let source = source.map(|s| self.whole(s));
        let mut out = Reach::default();
        // With the surest way there: a chain that may not happen must not hide one that does.
        let mut seen: HashMap<At, Tier> = HashMap::new();
        let mut queue: VecDeque<(At, usize, Option<usize>, Tier)> = VecDeque::new();
        for target in targets {
            let target = self.whole(*target);
            for at in [target].into_iter().chain(self.together(target)) {
                if seen.insert(at, Tier::Compiler).is_none() {
                    queue.push_back((at, 0, None, Tier::Compiler));
                }
            }
        }
        let kind = if all {
            UsesKind::All
        } else {
            UsesKind::CallsOnly
        };
        while let Some((at, steps, next, tier)) = queue.pop_front() {
            if steps >= depth {
                continue;
            }
            let found = self.incoming_filtered(at, kind);
            out.capped |= found.capped;
            out.unread += found.unread;
            // One step per caller: its surest and first call.
            let mut callers: BTreeMap<(String, Option<DefId>), (Option<At>, Relation)> =
                BTreeMap::new();
            for relation in found.relations {
                let follows = match relation.link.kind {
                    LinkKind::Call => true,
                    LinkKind::Import => false,
                    _ => all,
                };
                if !follows || relation.tier > Tier::Possible {
                    continue;
                }
                let from = relation.link.from.as_ref();
                let from = from.and_then(|p| self.at(p));
                let key = (relation.link.path.clone(), from.map(|f| f.1));
                let better = callers
                    .get(&key)
                    .is_none_or(|(_, k)| relation.tier < k.tier);
                if better {
                    callers.insert(key, (from, relation));
                }
            }
            for (from, relation) in callers.into_values() {
                if out.steps.len() >= limit {
                    out.capped = true;
                    if source.is_some() {
                        // Callers of the target, not a way from the source.
                        out.steps.clear();
                    }
                    return out;
                }
                let tier = tier.max(relation.tier);
                let known = |at: &At| seen.get(at).is_some_and(|before| *before <= tier);
                if from.is_some_and(|f| known(&f)) {
                    continue;
                }
                out.steps.push(Step {
                    depth: steps + 1,
                    next,
                    tier,
                    relation,
                });
                let index = out.steps.len() - 1;
                let Some(from) = from else { continue };
                for at in [from].into_iter().chain(self.together(from)) {
                    if source == Some(at) {
                        out.steps = chain(&out.steps, index);
                        return out;
                    }
                    if seen.get(&at).is_none_or(|before| *before > tier) {
                        seen.insert(at, tier);
                        queue.push_back((at, steps + 1, Some(index), tier));
                    }
                }
            }
        }
        if source.is_some() {
            out.steps.clear();
        }
        out
    }

    /// The definition a place stands for.
    pub fn at(&mut self, place: &Place) -> Option<At> {
        let file = self.load(&place.path)?;
        let f = &self.files[file as usize];
        let at = f.lines.get(place.line as usize - 1)? + place.column;
        let id = f.defs.iter().position(|d| {
            d.name_at == at && d.name.is_some_and(|n| *self.names.text(n) == *place.name)
        })?;
        Some(self.whole((file, id as DefId)))
    }
}

/// The steps from one of them to the target, first call first.
fn chain(steps: &[Step], last: usize) -> Vec<Step> {
    let mut out = Vec::new();
    let mut here = Some(last);
    while let Some(index) = here {
        let mut step = steps[index].clone();
        here = step.next;
        step.next = here.map(|_| out.len() + 1);
        out.push(step);
    }
    out
}
