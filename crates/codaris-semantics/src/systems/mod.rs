//! Which function does this call reach, for Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby: from source alone, without a compiler or a build.
//!
//! What every file declares is read once and kept while the file stays the same. The calls inside a file are bound when a
//! question needs them. A call whose receiver could not be worked out stays `Unresolved`: it is never matched by name.

mod classes;
mod go;
mod host;
mod native;
mod php;
mod ruby;
mod rust;

use crate::project::Source;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tree_sitter::Node;

/// Nesting deeper than this is not read; generated code can nest without bound.
const MAX_DEPTH: u32 = 300;
/// More source than this is not taken in by one project; the answers then say that files were left out.
const MAX_SOURCE: usize = 96 * 1024 * 1024;
/// Files whose source is held at the same time while declarations are read.
const BATCH: usize = 256;

/// Is this a file whose calls are bound here?
#[must_use]
pub fn supported(path: &str) -> bool {
    Tongue::of(path).is_some()
}

/// Build files that name packages.
#[must_use]
pub fn is_manifest(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name == "Cargo.toml" || name == "go.mod"
}

/// The one list of engines. Everything that has to be done for each of them is written out from here, so that a new one
/// needs its module, a line in this list and its row in `codaris_core::languages`.
macro_rules! engines {
    ($($(#[$doc:meta])* $tongue:ident $held:ident: $engine:ty = [$($id:literal),+];)+) => {
        /// Languages that are bound together, because their files name each other.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
        pub enum Tongue {
            $($(#[$doc])* $tongue,)+
        }

        /// Every engine, in the order answers are put in.
        const TONGUES: &[Tongue] = &[$(Tongue::$tongue),+];

        impl Tongue {
            fn of(path: &str) -> Option<Self> {
                match codaris_core::Language::of(path)?.id {
                    $($($id)|+ => Some(Self::$tongue),)+
                    _ => None,
                }
            }

            /// Rows of the language table that an engine answers for.
            #[cfg(test)]
            fn languages(self) -> &'static [&'static str] {
                match self {
                    $(Self::$tongue => &[$($id),+],)+
                }
            }
        }

        #[derive(Default)]
        pub struct Systems {
            $($held: Held<$engine>,)+
        }

        /// Runs the same expression for any of the engines.
        macro_rules! held {
            ($self:ident, $asked:expr, $name:ident => $body:expr) => {
                match $asked {
                    $(Tongue::$tongue => {
                        let $name = &$self.$held;
                        $body
                    })+
                }
            };
        }

        impl Systems {
            /// Takes in what changed since the last time.
            #[must_use]
            pub fn renew(self, source: &dyn Source) -> Self {
                let mut manifests = BTreeMap::new();
                for path in source.paths().into_iter().filter(|p| is_manifest(p)) {
                    if let Some(text) = source.read(&path) {
                        manifests.insert(path, text);
                    }
                }
                Systems {
                    $($held: self.$held.renew(source, Tongue::$tongue, &manifests),)+
                }
            }

            #[must_use]
            pub fn unread(&self) -> usize {
                0 $(+ self.$held.unread)+
            }

            /// More source than is taken in.
            #[must_use]
            pub fn capped(&self) -> bool {
                false $(|| self.$held.capped)+
            }

            fn bind(&mut self, tongue: Tongue, files: &BTreeSet<u32>, source: &dyn Source) {
                match tongue {
                    $(Tongue::$tongue => self.$held.bind(files, source),)+
                }
            }
        }
    };
}

engines! {
    Rust rust: rust::Rust = ["rust"];
    Go go: go::Go = ["go"];
    Java java: classes::Java = ["java", "kotlin"];
    Sharp sharp: classes::Sharp = ["csharp"];
    /// C and C++, which share headers.
    Native native: native::Native = ["c", "cpp"];
    Php php: php::Php = ["php"];
    Ruby ruby: ruby::Ruby = ["ruby"];
}

// Below the list, whose `held!` it uses.
mod needs;
pub use needs::Need;

/// A definition: its file, and its place among the definitions of that file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Def {
    pub tongue: Tongue,
    pub file: u32,
    pub index: u32,
}

/// A definition within one language: file, index.
type Id = (u32, u32);

#[derive(Clone, Debug, PartialEq)]
struct DefInfo {
    name: Arc<str>,
    /// Type, trait or interface it belongs to.
    owner: Option<Arc<str>>,
    kind: &'static str,
}

/// Lines, counted from 1. Kept apart from what a file declares, so that an edit inside a body leaves other files alone.
#[derive(Clone, Copy, Debug)]
struct Span {
    /// Where what stands before it begins: `template <class T>`.
    head: u32,
    line: u32,
    end: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bound {
    /// Worked out from paths, imports and types in the source.
    Known,
    /// Reaches a library, a built-in, or a value that is no definition.
    External,
    /// What it is called on could not be worked out.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Use {
    Call,
    /// Handed over as a value: `.map(parse)`.
    Value,
}

/// Of more definitions of one name than this in one place, none is said to be the one that is called: a file that repeats
/// itself thousands of times would link each of its calls to each of them.
const MAX_ALIKE: usize = 256;

#[derive(Clone, Debug)]
struct Site {
    line: u32,
    /// Definition the place stands in.
    from: Option<u32>,
    name: Arc<str>,
    to: Vec<Id>,
    bound: Bound,
    kind: Use,
}

/// A type as it is written.
#[derive(Clone, Debug, PartialEq)]
enum Written {
    Unknown,
    Path(Vec<Arc<str>>, Vec<Written>),
    Tuple(Vec<Written>),
    /// A struct without a name: its fields and what it embeds.
    Record(Vec<(Arc<str>, Written)>, Vec<Written>),
    /// Parameters, result.
    Fn(Vec<Written>, Box<Written>),
    /// `dyn A + B`, `impl A`.
    Traits(Vec<Written>),
    /// `<T as Trait>::Name`, `T::Name`.
    Assoc(Box<Written>, Option<Box<Written>>, Arc<str>),
    /// `Name = T` among type arguments.
    Binding(Arc<str>, Box<Written>),
}

/// A type that has been worked out.
#[derive(Clone, Debug, PartialEq)]
enum Ty {
    Unknown,
    /// Defined in the project.
    Own(Id, Vec<Ty>),
    /// Defined elsewhere, by its last name.
    Ext(Arc<str>, Vec<Ty>),
    /// A type parameter or an opaque type: what it implements.
    Param(Arc<str>, Vec<Ty>),
    Tuple(Vec<Ty>),
    Record(Vec<(Arc<str>, Ty)>, Vec<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
}

impl Ty {
    fn ext(name: &str, args: Vec<Ty>) -> Self {
        Ty::Ext(Arc::from(name), args)
    }

    fn arg(&self, index: usize) -> Ty {
        match self {
            Ty::Own(_, args) | Ty::Ext(_, args) | Ty::Tuple(args) => {
                args.get(index).cloned().unwrap_or(Ty::Unknown)
            }
            _ => Ty::Unknown,
        }
    }

    fn is_known(&self) -> bool {
        *self != Ty::Unknown
    }

    /// Itself where it is known.
    fn or(self, other: impl FnOnce() -> Ty) -> Ty {
        if self.is_known() {
            self
        } else {
            other()
        }
    }
}

/// What a language has to answer.
trait Index: Default + Send + Sync {
    /// What a file declares, without anything about lines.
    type Decl: PartialEq + Send + Sync;
    fn read(path: &str, source: &str) -> (Self::Decl, Vec<DefInfo>, Vec<Span>);
    /// Joins the declarations of all files.
    fn link(
        files: &[Arc<Self::Decl>],
        paths: &[String],
        manifests: &BTreeMap<String, String>,
    ) -> Self;
    fn sites(&self, file: u32, source: &str) -> Vec<Site>;
    /// Methods of traits or interfaces that this one implements.
    fn replaces(&self, id: Id) -> Vec<Id>;
    /// Methods that implement this one of a trait or interface.
    fn replaced_by(&self, id: Id) -> Vec<Id>;
    /// Types that implement a trait or interface.
    fn implementors(&self, id: Id) -> Vec<Id>;
    /// Names under which something of another name can be written.
    fn aliases(&self, name: &str) -> Vec<Arc<str>>;
    /// Names that a call of this one writes instead of its own: a PHP constructor is called by its class.
    fn called(&self, _id: Id) -> Vec<Arc<str>> {
        Vec::new()
    }
    /// Works out what only `sites` needs. Called before each use of it; asked again, it has nothing to do.
    fn prepare(&mut self) {}
    /// Definitions that a name written in this file stands for, to tell which files it needs.
    fn leads(&self, _file: u32, _name: &[&str]) -> Vec<Id> {
        Vec::new()
    }
    /// Where something that is only declared is written out.
    fn stands_for(&self, _id: Id) -> Option<Id> {
        None
    }
}

struct Held<L: Index> {
    paths: Vec<String>,
    versions: Vec<Option<String>>,
    numbers: HashMap<String, u32>,
    decls: Vec<Arc<L::Decl>>,
    infos: Vec<Arc<Vec<DefInfo>>>,
    spans: Vec<Vec<Span>>,
    /// Lines that are written for another system.
    away: Vec<host::Lines>,
    by_name: HashMap<Arc<str>, Vec<Id>>,
    index: L,
    sites: HashMap<u32, Arc<Vec<Site>>>,
    unread: usize,
    capped: bool,
}

impl<L: Index> Default for Held<L> {
    fn default() -> Self {
        Held {
            paths: Vec::new(),
            versions: Vec::new(),
            numbers: HashMap::new(),
            decls: Vec::new(),
            infos: Vec::new(),
            spans: Vec::new(),
            away: Vec::new(),
            by_name: HashMap::new(),
            index: L::default(),
            sites: HashMap::new(),
            unread: 0,
            capped: false,
        }
    }
}

fn threads(jobs: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(8)
        .min(jobs.div_ceil(4))
        .max(1)
}

/// These languages nest expressions deeper than a default thread stack allows.
const STACK: usize = 16 * 1024 * 1024;

/// Runs `work` over all jobs on a few threads, keeping their order. A mistake of ours that one file brings to light costs that file
/// and no other: `None`. Tests are to see it.
fn spread<J: Sync, T: Send>(jobs: &[J], work: impl Fn(&J) -> T + Sync) -> Vec<Option<T>> {
    let work = |job: &J| {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(job)));
        match done {
            Ok(out) => Some(out),
            Err(cause) if cfg!(debug_assertions) => std::panic::resume_unwind(cause),
            Err(_) => None,
        }
    };
    let count = threads(jobs.len());
    if count == 1 {
        return jobs.iter().map(work).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::with_capacity(jobs.len()));
    let run = || loop {
        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(job) = jobs.get(at) else { break };
        let out = work(job);
        done.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((at, out));
    };
    std::thread::scope(|scope| {
        for _ in 1..count {
            // Without another thread this one does the work.
            let _ = std::thread::Builder::new()
                .stack_size(STACK)
                .spawn_scoped(scope, run);
        }
        run();
    });
    let mut done = done
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, out)| out).collect()
}

impl<L: Index> Held<L> {
    fn renew(
        self,
        source: &dyn Source,
        tongue: Tongue,
        manifests: &BTreeMap<String, String>,
    ) -> Self {
        let paths: Vec<String> = source
            .paths()
            .into_iter()
            .filter(|p| Tongue::of(p) == Some(tongue))
            .collect();
        if paths.is_empty() {
            return Self::default();
        }
        let mut old = self;
        type Kept<D> = (Arc<D>, Arc<Vec<DefInfo>>, Vec<Span>, host::Lines);
        let mut slots: Vec<Option<Kept<L::Decl>>> = Vec::with_capacity(paths.len());
        let mut versions = Vec::with_capacity(paths.len());
        let mut wanted = Vec::new();
        for (at, path) in paths.iter().enumerate() {
            let version = source.version(path);
            let kept = old
                .numbers
                .get(path)
                .map(|n| *n as usize)
                .filter(|n| version.is_some() && old.versions[*n] == version);
            match kept {
                Some(n) => slots.push(Some((
                    old.decls[n].clone(),
                    old.infos[n].clone(),
                    std::mem::take(&mut old.spans[n]),
                    std::mem::take(&mut old.away[n]),
                ))),
                None => {
                    slots.push(None);
                    wanted.push(at);
                }
            }
            versions.push(version);
        }
        let changed: HashSet<usize> = wanted.iter().copied().collect();
        let (mut unread, mut taken, mut capped) = (0, 0usize, false);
        for batch in wanted.chunks(BATCH) {
            let mut texts = Vec::with_capacity(batch.len());
            for at in batch {
                if taken > MAX_SOURCE {
                    capped = true;
                    break;
                }
                match source.read(&paths[*at]) {
                    Some(text) => {
                        taken += text.len();
                        texts.push((*at, text));
                    }
                    None => {
                        unread += 1;
                        versions[*at] = None;
                    }
                }
            }
            let read = spread(&texts, |(at, text)| {
                let away = host::elsewhere(&paths[*at], text);
                (L::read(&paths[*at], text), away)
            });
            for ((at, _), read) in texts.iter().zip(read) {
                let Some(((decl, infos, spans), away)) = read else {
                    unread += 1;
                    versions[*at] = None;
                    continue;
                };
                slots[*at] = Some((Arc::new(decl), Arc::new(infos), spans, away));
            }
        }
        // With the same declarations everywhere, only calls in edited files have to be bound again.
        let same = old.paths == paths
            && !capped
            && slots.iter().enumerate().all(|(n, slot)| {
                slot.as_ref().is_some_and(|(decl, infos, ..)| {
                    !changed.contains(&n) || (*old.decls[n] == **decl && *old.infos[n] == **infos)
                })
            });
        let mut held = Held::<L> {
            unread,
            capped,
            versions,
            ..Self::default()
        };
        for slot in slots {
            let (decl, infos, spans, away) = slot.unwrap_or_else(|| {
                let (decl, infos, spans) = L::read("", "");
                (Arc::new(decl), Arc::new(infos), spans, host::Lines::new())
            });
            held.away.push(away);
            held.decls.push(decl);
            held.infos.push(infos);
            held.spans.push(spans);
        }
        if same {
            held.numbers = old.numbers;
            held.by_name = old.by_name;
            held.index = old.index;
            held.sites = old.sites;
            held.sites.retain(|n, _| !changed.contains(&(*n as usize)));
        } else {
            for (n, path) in paths.iter().enumerate() {
                held.numbers.insert(path.clone(), n as u32);
            }
            for (file, infos) in held.infos.iter().enumerate() {
                for (index, info) in infos.iter().enumerate() {
                    let id = (file as u32, index as u32);
                    held.by_name.entry(info.name.clone()).or_default().push(id);
                }
            }
            held.index = L::link(&held.decls, &paths, manifests);
        }
        held.paths = paths;
        held
    }

    fn info(&self, id: Id) -> Option<&DefInfo> {
        self.infos.get(id.0 as usize)?.get(id.1 as usize)
    }

    /// Is it written for another system than this one?
    fn is_away(&self, id: Id) -> bool {
        let away = self.away.get(id.0 as usize);
        away.is_some_and(|away| {
            let span = self
                .spans
                .get(id.0 as usize)
                .and_then(|s| s.get(id.1 as usize));
            let line = span.map_or(0, |s| s.line);
            away.iter().any(|(from, to)| (*from..=*to).contains(&line))
        })
    }

    /// What a call is told to mean. Of one function written for several systems that is the one for this machine, unless
    /// the question is about another.
    fn meant(&self, site: &Site, asked: Option<Id>) -> Vec<Id> {
        if site.to.len() > 1 && !asked.is_some_and(|id| self.is_away(id)) {
            let here: Vec<Id> = site
                .to
                .iter()
                .filter(|id| !self.is_away(**id))
                .copied()
                .collect();
            if !here.is_empty() {
                return here;
            }
        }
        site.to.clone()
    }

    /// Binds the calls of these files, unless that is done already.
    fn bind(&mut self, files: &BTreeSet<u32>, source: &dyn Source) {
        let mut texts = Vec::new();
        for file in files.iter().filter(|f| !self.sites.contains_key(f)) {
            let read = self.versions[*file as usize]
                .as_ref()
                .and_then(|_| source.read(&self.paths[*file as usize]));
            match read {
                Some(text) => texts.push((*file, text)),
                None => self.unread += 1,
            }
        }
        if !texts.is_empty() {
            self.index.prepare();
        }
        let found = spread(&texts, |(file, text)| self.index.sites(*file, text));
        for ((file, _), sites) in texts.iter().zip(found) {
            self.unread += usize::from(sites.is_none());
            self.sites
                .insert(*file, Arc::new(sites.unwrap_or_default()));
        }
    }
}

/// A place that uses a definition.
#[derive(Clone, Debug)]
pub struct Usage {
    pub path: String,
    pub line: u32,
    pub from: Option<Def>,
    pub to: Vec<Def>,
    pub name: Arc<str>,
    pub bound: Bound,
    pub kind: Use,
    /// Method of a trait or interface the call is bound to, where it is not the definition asked about.
    pub through: Option<Def>,
}

/// One call of a chain: who calls, where, and what it reaches.
pub type Step = (Def, Usage, Def);

impl Systems {
    fn info(&self, def: Def) -> Option<&DefInfo> {
        held!(self, def.tongue, held => held.info((def.file, def.index)))
    }

    /// `Owner.name`
    #[must_use]
    pub fn qualified(&self, def: Def) -> String {
        match self.info(def) {
            Some(DefInfo {
                name,
                owner: Some(owner),
                ..
            }) => format!("{owner}.{name}"),
            Some(info) => info.name.to_string(),
            None => String::new(),
        }
    }

    #[must_use]
    pub fn kind(&self, def: Def) -> &'static str {
        self.info(def).map_or("", |i| i.kind)
    }

    /// Path, first line, last line.
    #[must_use]
    pub fn place(&self, def: Def) -> (String, u32, u32) {
        held!(self, def.tongue, held => {
            let span = held
                .spans
                .get(def.file as usize)
                .and_then(|s| s.get(def.index as usize));
            let path = held.paths.get(def.file as usize).cloned();
            (
                path.unwrap_or_default(),
                span.map_or(1, |s| s.line),
                span.map_or(1, |s| s.end),
            )
        })
    }

    /// Definitions with a name, in one type or one file where that is asked.
    #[must_use]
    pub fn named(&self, name: &str, owner: Option<&str>, path: Option<&str>) -> Vec<Def> {
        let mut found = Vec::new();
        for tongue in TONGUES.iter().copied() {
            held!(self, tongue, held => {
                for id in held.by_name.get(name).into_iter().flatten() {
                    let own = |i: &DefInfo| owner.is_none_or(|o| i.owner.as_deref() == Some(o));
                    let fits = held.index.stands_for(*id).is_none()
                        && held.info(*id).is_some_and(own)
                        && path.is_none_or(|p| held.paths[id.0 as usize] == p);
                    if fits {
                        found.push(Def { tongue, file: id.0, index: id.1 });
                    }
                }
            });
        }
        found
    }

    /// Every function and method of the project.
    #[must_use]
    pub fn functions(&self) -> Vec<Def> {
        let mut out = Vec::new();
        for tongue in TONGUES.iter().copied() {
            held!(self, tongue, held => {
                for (file, infos) in held.infos.iter().enumerate() {
                    for (index, info) in infos.iter().enumerate() {
                        if matches!(info.kind, "function" | "method") {
                            out.push(Def { tongue, file: file as u32, index: index as u32 });
                        }
                    }
                }
            });
        }
        out
    }

    /// The innermost definition around a line.
    #[must_use]
    pub fn at(&self, path: &str, line: u32) -> Option<Def> {
        let tongue = Tongue::of(path)?;
        held!(self, tongue, held => {
            let file = *held.numbers.get(path)?;
            let spans = held.spans.get(file as usize)?.iter().enumerate();
            let inside = spans.filter(|(_, s)| s.head <= line && line <= s.end);
            let (index, _) = inside.min_by_key(|(at, s)| (s.end - s.line, usize::MAX - at))?;
            Some(Def { tongue, file, index: index as u32 })
        })
    }

    /// What a file defines.
    #[must_use]
    pub fn in_file(&self, path: &str) -> Vec<Def> {
        let Some(tongue) = Tongue::of(path) else {
            return Vec::new();
        };
        held!(self, tongue, held => {
            let file = held.numbers.get(path).copied();
            let all = file.and_then(|f| Some((f, held.infos.get(f as usize)?.len() as u32)));
            all.map_or_else(Vec::new, |(file, count)| {
                (0..count).map(|index| Def { tongue, file, index }).collect()
            })
        })
    }

    /// Belongs to a type, trait or interface.
    #[must_use]
    pub fn is_owned(&self, def: Def) -> bool {
        self.info(def).is_some_and(|i| i.owner.is_some())
    }

    #[must_use]
    pub fn is_type(&self, def: Def) -> bool {
        !matches!(self.kind(def), "function" | "method" | "property")
    }

    fn defs(tongue: Tongue, ids: Vec<Id>) -> Vec<Def> {
        let whole = |(file, index)| Def {
            tongue,
            file,
            index,
        };
        ids.into_iter().map(whole).collect()
    }

    /// Methods that can run where a call is bound to this one of a trait or interface.
    #[must_use]
    pub fn replaced_by(&self, def: Def) -> Vec<Def> {
        let ids = held!(self, def.tongue, held => held.index.replaced_by((def.file, def.index)));
        Self::defs(def.tongue, ids)
    }

    #[must_use]
    pub fn implementors(&self, def: Def) -> Vec<Def> {
        let ids = held!(self, def.tongue, held => held.index.implementors((def.file, def.index)));
        Self::defs(def.tongue, ids)
    }

    /// Binds calls in the files that write one of these names.
    fn prepare(&mut self, tongue: Tongue, names: &BTreeSet<Arc<str>>, source: &dyn Source) {
        let mut files = BTreeSet::new();
        for name in names {
            let numbers = held!(self, tongue, held => &held.numbers);
            files.extend(
                source
                    .containing(name)
                    .iter()
                    .filter_map(|p| numbers.get(p)),
            );
        }
        self.bind(tongue, &files, source);
    }

    /// Everything that uses a definition, and places that write its name without a known target.
    pub fn uses(&mut self, def: Def, source: &dyn Source) -> Vec<Usage> {
        let found = self.uses_matching(def.tongue, &[(0, def)], source, false);
        found.into_iter().map(|(usage, _)| usage).collect()
    }

    /// What uses any of several definitions of one name, and which of them is the first that is meant. Known uses of other
    /// definitions with that name come too, for disambiguation. Each place comes once, however many definitions there are.
    pub fn name_uses(&mut self, defs: &[Def], source: &dyn Source) -> Vec<(Usage, Option<Def>)> {
        let mut found = Vec::new();
        let tongues: BTreeSet<Tongue> = defs.iter().map(|def| def.tongue).collect();
        for tongue in tongues {
            let numbered = defs.iter().copied().enumerate();
            let own: Vec<_> = numbered.filter(|(_, d)| d.tongue == tongue).collect();
            found.extend(self.uses_matching(tongue, &own, source, true));
        }
        found
    }

    fn uses_matching(
        &mut self,
        tongue: Tongue,
        defs: &[(usize, Def)],
        source: &dyn Source,
        others: bool,
    ) -> Vec<(Usage, Option<Def>)> {
        let mut names = BTreeSet::new();
        // Each definition, and what stands for one, with the first definition it means.
        let mut meant: HashMap<Id, (usize, Def)> = HashMap::new();
        let mut through: HashMap<Id, (usize, Def)> = HashMap::new();
        for (nth, def) in defs {
            let Some(name) = self.info(*def).map(|i| i.name.clone()) else {
                continue;
            };
            let id = (def.file, def.index);
            meant.entry(id).or_insert((*nth, *def));
            held!(self, tongue, held => {
                for one in held.index.replaces(id) {
                    through.entry(one).or_insert((*nth, *def));
                }
                if !names.contains(&name) {
                    names.extend(held.index.aliases(&name));
                }
                names.extend(held.index.called(id));
            });
            names.insert(name);
        }
        self.prepare(tongue, &names, source);
        let mut found = Vec::new();
        held!(self, tongue, held => {
            let mut files: Vec<&u32> = held.sites.keys().collect();
            files.sort_unstable();
            for file in files {
                for site in held.sites[file].iter() {
                    let first = |of: &HashMap<Id, (usize, Def)>| {
                        let of = |to: &Id| of.get(to).map(|(nth, def)| (*nth, *to, *def));
                        site.to.iter().filter_map(of).min_by_key(|(nth, ..)| *nth)
                    };
                    let bound = first(&meant);
                    let via = if bound.is_none() { first(&through) } else { None };
                    let named = names.contains(&site.name);
                    let unknown = site.bound == Bound::Unknown && named;
                    if bound.is_some() || via.is_some() || unknown || (others && named) {
                        let def = bound.or(via).map(|(.., def)| def);
                        let asked = bound.map(|(_, id, _)| id);
                        let via = via.map(|(_, id, _)| id);
                        let usage = Self::usage(held, tongue, *file, site, via, asked);
                        found.push((usage, def));
                    }
                }
            }
        });
        found
    }

    fn usage<L: Index>(
        held: &Held<L>,
        tongue: Tongue,
        file: u32,
        site: &Site,
        via: Option<Id>,
        asked: Option<Id>,
    ) -> Usage {
        let whole = |(file, index)| Def {
            tongue,
            file,
            index,
        };
        Usage {
            path: held.paths[file as usize].clone(),
            line: site.line,
            from: site.from.map(|index| whole((file, index))),
            to: held.meant(site, asked).into_iter().map(whole).collect(),
            name: site.name.clone(),
            bound: site.bound,
            kind: site.kind,
            through: via.map(whole),
        }
    }

    /// Calls and handed-over functions inside a definition.
    pub fn inside(&mut self, def: Def, source: &dyn Source) -> Vec<Usage> {
        self.bind(def.tongue, &BTreeSet::from([def.file]), source);
        let is_type = self.is_type(def);
        held!(self, def.tongue, held => {
            let sites = held.sites.get(&def.file);
            let span = held.spans.get(def.file as usize).and_then(|s| s.get(def.index as usize));
            let spans = held.spans.get(def.file as usize);
            let within = |site: &&Site| {
                // A type holds its methods. A function written inside another is one of its own.
                site.from == Some(def.index)
                    || is_type && site.from.is_some_and(|from| {
                        let inner = spans.and_then(|s| s.get(from as usize));
                        span.zip(inner).is_some_and(|(outer, inner)| {
                            outer.line <= inner.line && inner.end <= outer.end
                                && (outer.line, outer.end) != (inner.line, inner.end)
                        })
                    })
            };
            let sites = sites.into_iter().flat_map(|s| s.iter()).filter(within);
            sites
                .map(|site| Self::usage(held, def.tongue, def.file, site, None, None))
                .collect()
        })
    }

    /// Every call written in a file, those outside any definition too.
    pub fn calls_in(&mut self, path: &str, source: &dyn Source) -> Vec<Usage> {
        let Some(tongue) = Tongue::of(path) else {
            return Vec::new();
        };
        let Some(file) = held!(self, tongue, held => held.numbers.get(path).copied()) else {
            return Vec::new();
        };
        self.bind(tongue, &BTreeSet::from([file]), source);
        held!(self, tongue, held => {
            let sites = held.sites.get(&file).into_iter().flat_map(|s| s.iter());
            sites
                .filter(|site| site.kind == Use::Call)
                .map(|site| Self::usage(held, tongue, file, site, None, None))
                .collect()
        })
    }

    /// The shortest chain of calls between two definitions, preferring steps that need no run-time choice.
    /// The flag says that the search stopped at `most` definitions.
    pub fn way(
        &mut self,
        from: Def,
        to: &[Def],
        depth: usize,
        most: usize,
        source: &dyn Source,
    ) -> (Option<Vec<Step>>, bool) {
        self.way_filtered(from, to, depth, most, source, &[false, true])
    }

    /// First search direct calls, then optionally runtime dispatch. When only
    /// dispatch is requested, callers filter the returned steps conservatively.
    pub fn way_filtered(
        &mut self,
        from: Def,
        to: &[Def],
        depth: usize,
        most: usize,
        source: &dyn Source,
        modes: &[bool],
    ) -> (Option<Vec<Step>>, bool) {
        let mut capped = false;
        for &dispatch in modes {
            let mut came: HashMap<Def, (Def, Usage)> = HashMap::new();
            let mut seen = HashSet::from([from]);
            let mut queue = VecDeque::from([(from, 0usize)]);
            while let Some((at, steps)) = queue.pop_front() {
                if steps >= depth {
                    continue;
                }
                if seen.len() > most {
                    capped = true;
                    break;
                }
                for usage in self.inside(at, source) {
                    if usage.kind != Use::Call || usage.from.is_none() {
                        continue;
                    }
                    let mut next: Vec<(Def, Usage)> =
                        usage.to.iter().map(|t| (*t, usage.clone())).collect();
                    if dispatch {
                        for target in &usage.to {
                            for other in self.replaced_by(*target) {
                                let mut via = usage.clone();
                                via.through = Some(*target);
                                next.push((other, via));
                            }
                        }
                    }
                    for (target, usage) in next {
                        if !seen.insert(target) {
                            continue;
                        }
                        came.insert(target, (at, usage));
                        if to.contains(&target) {
                            let mut way = Vec::new();
                            let mut end = target;
                            while let Some((before, usage)) = came.get(&end) {
                                way.push((*before, usage.clone(), end));
                                end = *before;
                            }
                            way.reverse();
                            return (Some(way), capped);
                        }
                        queue.push_back((target, steps + 1));
                    }
                }
            }
        }
        (None, capped)
    }
}

/// What type parameters stand for.
type Names = HashMap<Arc<str>, Ty>;

/// Works out type parameters by laying a wanted type over a given one.
fn unify(wanted: &Ty, given: &Ty, found: &mut Names) {
    fn each(left: &[Ty], right: &[Ty], found: &mut Names) {
        for (left, right) in left.iter().zip(right) {
            unify(left, right, found);
        }
    }
    match (wanted, given) {
        (Ty::Param(name, bounds), given) if given.is_known() => {
            if let Ty::Fn(..) = given {
                for bound in bounds {
                    unify(bound, given, found);
                }
            }
            found.entry(name.clone()).or_insert_with(|| given.clone());
        }
        (Ty::Own(a, left), Ty::Own(b, right)) if a == b => each(left, right, found),
        (Ty::Ext(a, left), Ty::Ext(b, right)) if a == b => each(left, right, found),
        (Ty::Tuple(left), Ty::Tuple(right)) => each(left, right, found),
        (Ty::Fn(a, left), Ty::Fn(b, right)) => {
            each(a, b, found);
            unify(left, right, found);
        }
        _ => {}
    }
}

fn arc(text: &str) -> Arc<str> {
    Arc::from(text)
}

fn text<'a>(node: Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

fn line(node: Node) -> u32 {
    node.start_position().row as u32 + 1
}

fn span(node: Node) -> Span {
    Span {
        head: line(node),
        line: line(node),
        end: node.end_position().row as u32 + 1,
    }
}

fn kids(node: Node) -> Vec<Node> {
    crate::lower::children(node)
}

fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    crate::lower::Parts::part(&node, name)
}

/// Parses with a parser that the thread keeps.
fn parse(
    cell: &'static std::thread::LocalKey<std::cell::RefCell<Option<tree_sitter::Parser>>>,
    language: tree_sitter::Language,
    source: &str,
) -> Option<tree_sitter::Tree> {
    cell.with(|held| {
        let mut held = held.borrow_mut();
        if held.is_none() {
            let mut parser = tree_sitter::Parser::new();
            parser.set_language(&language).ok()?;
            *held = Some(parser);
        }
        codaris_syntax::parse(held.as_mut()?, source).filter(crate::lower::is_shallow)
    })
}

/// The source without the later branches of each `#if` that the parser stumbles over: one that splits a declaration
/// leaves nothing that can be read otherwise. Every byte keeps its place. `None` where no `#if` is to blame.
fn first_branches(source: &str, tree: &tree_sitter::Tree) -> Option<String> {
    let mut bad = BTreeSet::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.is_error() || node.is_missing() {
            // What a wrong part spans can be the rest of the file; where it starts and ends says enough.
            let (from, to) = (node.start_position().row, node.end_position().row);
            bad.extend([from, to]);
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                bad.insert(child.start_position().row);
                bad.insert(child.end_position().row);
                stack.push(child);
            }
        } else if node.has_error() {
            let mut cursor = node.walk();
            stack.extend(node.children(&mut cursor));
        }
    }
    // Each `#if` with the lines of its branches and its end.
    let mut open: Vec<Vec<usize>> = Vec::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (row, line) in source.split('\n').enumerate() {
        let Some(word) = line.trim_start().strip_prefix('#').map(str::trim_start) else {
            continue;
        };
        if word.starts_with("if") {
            open.push(vec![row]);
        } else if word.starts_with("el") {
            if let Some(last) = open.last_mut() {
                last.push(row);
            }
        } else if word.starts_with("endif") {
            if let Some(mut last) = open.pop() {
                last.push(row);
                groups.push(last);
            }
        }
    }
    let mut blank = BTreeSet::new();
    for group in groups {
        let (first, end) = (group[0], group[group.len() - 1]);
        if bad.range(first..=end + 1).next().is_none() {
            continue;
        }
        blank.extend(group.iter().copied());
        if group.len() > 2 {
            blank.extend(group[1]..end);
        }
    }
    if blank.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    for (row, line) in source.split_inclusive('\n').enumerate() {
        match blank.contains(&row) {
            true => out.extend(line.bytes().map(|b| match b {
                b'\n' => '\n',
                b'\r' => '\r',
                _ => ' ',
            })),
            false => out.push_str(line),
        }
    }
    Some(out)
}

#[cfg(test)]
mod overloads;
#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests;
