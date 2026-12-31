//! `trace` for Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby: the same questions, answered by `codaris_semantics::systems`.
//!
//! A call bound to a trait or interface method is `possible` for the methods that implement it. A call whose receiver
//! could not be worked out is `unresolved`; it is counted, and never taken for a caller because of its name.

use crate::trace::{
    shown, Answer, Definition, Question, Relationship, Row, MAX_DEFINITIONS, MAX_FOLLOWED,
    MAX_ROWS, MAX_STEPS,
};
use crate::{project_file, ImpactHit, ImpactReport, Result};
use codaris_index::semantic::ask_systems;
use codaris_semantics::query::Tier;
use codaris_semantics::systems::{supported, Bound, Def, Systems, Usage, Use};
use codaris_semantics::{LinkKind, Source};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

/// The languages answered for, with the source of the files that are cited.
struct Asked<'a> {
    systems: &'a mut Systems,
    source: &'a dyn Source,
    /// What the question is about.
    wanted: Vec<Def>,
    /// Files that were cited, and where their lines start.
    texts: HashMap<String, (String, Vec<u32>)>,
}

impl Asked<'_> {
    fn definition(&self, def: Def) -> Definition {
        let (path, line, end_line) = self.systems.place(def);
        Definition {
            name: self.systems.qualified(def),
            kind: self.systems.kind(def),
            path,
            line,
            end_line,
        }
    }

    fn line(&mut self, path: &str, line: u32) -> String {
        let source = self.source;
        let text = self.texts.entry(path.to_owned());
        let (text, starts) = text.or_insert_with(|| {
            let text = source.read(path).unwrap_or_default();
            let starts = codaris_semantics::line_starts(&text);
            (text, starts)
        });
        let start = |line: usize| starts.get(line).map_or(text.len(), |at| *at as usize);
        let nth = (line as usize).saturating_sub(1);
        shown(&text[start(nth)..start(nth + 1)])
    }

    /// Definitions a question can mean: `name`, `Owner.name`, `module::name`, `path:line` or `path:name`.
    fn find(&self, symbol: &str) -> Vec<Def> {
        if let Some((path, rest)) = symbol
            .rsplit_once(':')
            .filter(|(p, _)| supported(p.trim_end_matches(':')))
        {
            let path = path.trim_end_matches(':').replace('\\', "/");
            if let Ok(line) = rest.parse::<u32>() {
                return self.systems.at(&path, line).into_iter().collect();
            }
            return self.named(rest, Some(&path));
        }
        self.named(symbol, None)
    }

    fn named(&self, symbol: &str, path: Option<&str>) -> Vec<Def> {
        let symbol = symbol.trim_end_matches("()").replace("::", ".");
        let Some((owner, name)) = symbol.rsplit_once('.') else {
            return self.systems.named(&symbol, None, path);
        };
        let owner = owner.rsplit('.').next().unwrap_or(owner);
        let owner = owner.trim_matches(|c| "(*&)".contains(c));
        let found = self.systems.named(name, Some(owner), path);
        if !found.is_empty() {
            return found;
        }
        // Not a type: a module or package, which is a file or a folder.
        let mut found = self.systems.named(name, None, path);
        found.retain(|def| {
            let (file, ..) = self.systems.place(*def);
            let file = file.rsplit_once('.').map_or("", |(stem, _)| stem);
            !self.systems.is_owned(*def) && file.split('/').any(|part| part == owner)
        });
        found
    }

    fn row(&mut self, usage: &Usage, to: Vec<Def>, depth: usize) -> Row {
        let tier = match (usage.bound, usage.through) {
            (Bound::Unknown, _) => Tier::Unresolved,
            (_, Some(_)) => Tier::Possible,
            // One of several overloads that the arguments do not settle, others than the asked ones among them.
            _ if usage.to.len() > 1 && usage.to.iter().any(|to| !self.wanted.contains(to)) => {
                Tier::Possible
            }
            _ => Tier::Inferred,
        };
        Row {
            kind: match usage.kind {
                Use::Call => LinkKind::Call,
                Use::Value => LinkKind::Reference,
            },
            tier: Some(tier),
            depth,
            path: usage.path.clone(),
            line: usage.line,
            from: usage.from.map(|def| self.definition(def)),
            to: to.into_iter().map(|def| self.definition(def)).collect(),
            bound_to: usage.through.map(|def| self.definition(def)),
            text: self.line(&usage.path, usage.line),
        }
    }
}

pub(crate) fn trace(project: &Path, index: &Path, question: &Question) -> Result<Answer> {
    let question = question.clone();
    ask_systems(project, index, move |systems, source| {
        let mut asked = Asked {
            systems,
            source,
            texts: HashMap::new(),
            wanted: Vec::new(),
        };
        run(&mut asked, &question)
    })
}

fn run(asked: &mut Asked, question: &Question) -> Answer {
    let limit = question.limit.clamp(1, MAX_ROWS);
    let depth = question.depth.clamp(1, MAX_STEPS);
    let mut answer = Answer::new(question.relationship);
    let wanted = asked.find(&question.symbol);
    asked.wanted.clone_from(&wanted);
    let shown = wanted.iter().take(MAX_ROWS);
    answer.definitions = shown.map(|def| asked.definition(*def)).collect();
    if wanted.is_empty() {
        return answer;
    }
    if wanted.len() > MAX_DEFINITIONS {
        answer.note_several(wanted.len());
        return answer;
    }
    if question.compiled {
        answer.notes.push(
            "compiler snapshots are not asked about this language here; codaris_graph_symbol reads them"
                .to_owned(),
        );
    }
    match question.relationship {
        Relationship::Callers if depth == 1 => uses(asked, &wanted, limit, &mut answer),
        Relationship::References => {
            if wanted.iter().any(|def| asked.systems.is_type(*def)) {
                answer.notes.push(
                    "mentions of a type in this language are not bound; codaris_context lists them"
                        .to_owned(),
                );
            }
            uses(asked, &wanted, limit, &mut answer);
        }
        Relationship::Implementations => implementations(asked, &wanted, limit, &mut answer),
        Relationship::Callers => {
            answer.rows = reach(asked, &wanted, false, depth, limit, &mut answer.truncated);
        }
        Relationship::Impact => {
            answer.rows = reach(asked, &wanted, true, depth, limit, &mut answer.truncated);
        }
        Relationship::Callees => callees(asked, &wanted, limit, &mut answer),
        Relationship::Path => path(asked, &wanted, question, depth, &mut answer),
    }
    answer.note_unread(asked.systems.unread());
    if asked.systems.capped() {
        answer.truncated = true;
        answer.notes.push(
            "the project has more source of this language than is read; some files are left out"
                .into(),
        );
    }
    answer
}

fn uses(asked: &mut Asked, wanted: &[Def], limit: usize, answer: &mut Answer) {
    let calls = answer.relationship == Relationship::Callers;
    let mut unknown = HashSet::new();
    for def in wanted {
        for usage in asked.systems.uses(*def, asked.source) {
            if calls && usage.kind != Use::Call {
                continue;
            }
            // A place that could be any of several definitions of a name is one place.
            if usage.bound == Bound::Unknown
                && !unknown.insert((usage.path.clone(), usage.line, usage.name.clone()))
            {
                continue;
            }
            if usage.bound == Bound::Unknown {
                answer.unresolved += 1;
            }
            if answer.rows.len() >= MAX_ROWS {
                answer.truncated = true;
                continue;
            }
            let to = match usage.bound {
                Bound::Unknown => Vec::new(),
                _ if usage.through.is_some() => vec![*def],
                _ => {
                    // One call that may mean several of the asked overloads is told once.
                    let mut all: Vec<Def> = wanted.to_vec();
                    all.retain(|w| usage.to.contains(w));
                    if all.first().is_some_and(|first| first != def) && all.contains(def) {
                        continue;
                    }
                    if all.is_empty() {
                        all.push(*def);
                    }
                    all
                }
            };
            let row = asked.row(&usage, to, 1);
            answer.rows.push(row);
        }
    }
    answer.settle(limit);
}

fn implementations(asked: &mut Asked, wanted: &[Def], limit: usize, answer: &mut Answer) {
    for def in wanted {
        let (kind, found) = match asked.systems.is_type(*def) {
            true => (LinkKind::Base, asked.systems.implementors(*def)),
            false => (LinkKind::Override, asked.systems.replaced_by(*def)),
        };
        for one in found {
            if answer.rows.len() >= limit {
                answer.truncated = true;
                return;
            }
            let from = asked.definition(one);
            let row = Row {
                kind,
                tier: Some(Tier::Inferred),
                depth: 1,
                path: from.path.clone(),
                line: from.line,
                text: asked.line(&from.path, from.line),
                from: Some(from),
                to: vec![asked.definition(*def)],
                bound_to: None,
            };
            answer.rows.push(row);
        }
    }
}

/// Definitions that lead to the wanted ones by known steps, nearest first. With `all`, functions handed over count too.
fn reach(
    asked: &mut Asked,
    wanted: &[Def],
    all: bool,
    depth: usize,
    limit: usize,
    truncated: &mut bool,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut seen: HashSet<Def> = wanted.iter().copied().collect();
    let mut next: Vec<(Def, Tier)> = wanted.iter().map(|def| (*def, Tier::Inferred)).collect();
    for step in 1..=depth {
        let mut further: Vec<(Def, Tier)> = Vec::new();
        for (def, so_far) in std::mem::take(&mut next) {
            for usage in asked.systems.uses(def, asked.source) {
                if usage.bound == Bound::Unknown || (usage.kind != Use::Call && !all) {
                    continue;
                }
                if rows.len() >= limit {
                    *truncated = true;
                    return rows;
                }
                let mut row = asked.row(&usage, vec![def], step);
                row.tier = row.tier.max(Some(so_far));
                let tier = row.tier.unwrap_or(Tier::Possible);
                rows.push(row);
                if let Some(from) = usage.from.filter(|from| seen.insert(*from)) {
                    further.push((from, tier));
                }
            }
        }
        // What is certain is followed first.
        further.sort_by_key(|(_, tier)| *tier);
        next = further;
    }
    rows
}

fn callees(asked: &mut Asked, wanted: &[Def], limit: usize, answer: &mut Answer) {
    let mut external = BTreeSet::new();
    for def in wanted {
        for usage in asked.systems.inside(*def, asked.source) {
            if usage.kind != Use::Call {
                continue;
            }
            match usage.bound {
                Bound::External => {
                    external.insert(usage.name.to_string());
                    continue;
                }
                Bound::Unknown => answer.unresolved += 1,
                Bound::Known => {}
            }
            if answer.rows.len() >= limit {
                answer.truncated = true;
                continue;
            }
            let row = asked.row(&usage, usage.to.clone(), 1);
            answer.rows.push(row);
        }
    }
    answer.external = external.into_iter().take(60).collect();
}

fn path(asked: &mut Asked, wanted: &[Def], question: &Question, depth: usize, answer: &mut Answer) {
    let start = question.from.as_deref().unwrap_or_default();
    let sources = asked.find(start);
    let [source] = sources[..] else {
        answer.note_start(start, sources.len());
        return;
    };
    let (way, capped) = asked
        .systems
        .way(source, wanted, depth, MAX_FOLLOWED, asked.source);
    let Some(way) = way else {
        answer.note_no_path(depth, capped);
        return;
    };
    for (index, (from, usage, to)) in way.into_iter().enumerate() {
        let mut row = asked.row(&usage, vec![to], index + 1);
        row.from = Some(asked.definition(from));
        answer.rows.push(row);
    }
}

/// Files that use what a file in one of these languages defines.
pub(crate) fn impact_of_file(
    project: &Path,
    index: &Path,
    relative: &Path,
    depth: usize,
    limit: usize,
) -> Result<ImpactReport> {
    let (changed, _) = project_file(project, relative)?;
    ask_systems(project, index, move |systems, source| {
        let mut asked = Asked {
            systems,
            source,
            texts: HashMap::new(),
            wanted: Vec::new(),
        };
        let all = asked.systems.in_file(&changed);
        asked.wanted.clone_from(&all);
        let mut truncated = false;
        let rows = reach(&mut asked, &all, true, depth, MAX_ROWS, &mut truncated);
        let mut report = ImpactReport {
            changed_file: changed.clone(),
            source: "static-analysis".to_owned(),
            hits: Vec::new(),
            stale_evidence_discarded: asked.systems.unread(),
            truncated,
            interpretation:
                "calls-bound-by-static-analysis;mentions-of-types-and-constants-are-not-followed",
        };
        let mut seen = BTreeSet::from([changed]);
        let mut rows: Vec<Row> = rows;
        rows.sort_by_key(|row| (row.tier == Some(Tier::Possible), row.depth));
        for row in rows {
            if !seen.insert(row.path.clone()) {
                continue;
            }
            if report.hits.len() >= limit {
                report.truncated = true;
                break;
            }
            let Some(to) = row.to.into_iter().next() else {
                continue;
            };
            report.hits.push(ImpactHit {
                path: row.path,
                depth: row.depth,
                via_symbol: to.name,
                referenced_at_line: row.line as usize,
                definition_path: to.path,
                definition_line: to.line as usize,
                provenance: "static-analysis".to_owned(),
                interpretation: match (row.tier, row.depth) {
                    (Some(Tier::Possible), _) if row.bound_to.is_none() => "possible-overload",
                    (Some(Tier::Possible), _) => "possible-run-time-dispatch",
                    (_, 1) => "inferred-reference",
                    _ => "potential-transitive-impact",
                },
            });
        }
        report
    })
}

/// Explicit endpoints, using the same bounded walker as trace.
pub(crate) fn investigate(
    project: &Path,
    index: &Path,
    inquiry: &crate::investigate::Inquiry,
) -> Result<crate::investigate::Investigation> {
    use crate::investigate::{empty, Entity, Excerpt, Path as EvidencePath, Step};
    use codaris_semantics::walk::Via;
    let inquiry = inquiry.clone();
    ask_systems(project, index, move |systems, source| {
        let mut asked = Asked {
            systems,
            source,
            texts: HashMap::new(),
            wanted: Vec::new(),
        };
        let mut out = empty(&inquiry);
        let from = asked.find(inquiry.from.as_deref().unwrap_or_default());
        let to = asked.find(inquiry.to.as_deref().unwrap_or_default());
        let entity = |d: Definition| Entity {
            path: d.path,
            line: d.line,
            end_line: d.end_line,
            name: d.name,
            kind: d.kind,
        };
        out.from = from
            .iter()
            .take(MAX_DEFINITIONS)
            .map(|d| entity(asked.definition(*d)))
            .collect();
        out.to = to
            .iter()
            .take(MAX_DEFINITIONS)
            .map(|d| entity(asked.definition(*d)))
            .collect();
        out.notes.push("bounded static call paths; dynamic calls, value passing and inheritance may hide a path".to_owned());
        let [start] = from.as_slice() else {
            out.notes
                .push("specify exactly one starting definition".to_owned());
            return out;
        };
        if to.is_empty() || to.len() > MAX_DEFINITIONS {
            out.notes.push("specify a target definition".to_owned());
            return out;
        }
        let calls = inquiry.follow.is_empty() || inquiry.follow.contains(&Via::Call);
        let dispatch = inquiry.follow.is_empty() || inquiry.follow.contains(&Via::Dispatch);
        if !calls && !dispatch {
            out.notes
                .push("only calls and possible dispatch are followed in this language".to_owned());
            return out;
        }
        let modes: &[bool] = if dispatch { &[false, true] } else { &[false] };
        let (way, capped) = asked.systems.way_filtered(
            *start,
            &to,
            inquiry.depth.clamp(1, MAX_STEPS),
            MAX_FOLLOWED,
            asked.source,
            modes,
        );
        if capped || asked.systems.capped() || asked.systems.unread() > 0 {
            out.notes
                .push("a source or traversal limit was reached".to_owned());
        }
        if let Some(way) = way {
            let mut hops = Vec::new();
            for (from, usage, to) in way {
                let kind = if usage.through.is_some() {
                    Via::Dispatch
                } else {
                    Via::Call
                };
                if !inquiry.follow.is_empty() && !inquiry.follow.contains(&kind) {
                    out.notes
                        .push("a path used a step excluded by the requested filter".to_owned());
                    return out;
                }
                let row = asked.row(&usage, vec![to], 1);
                hops.push(Step {
                    from: entity(asked.definition(from)),
                    to: entity(asked.definition(to)),
                    kind,
                    tier: row.tier.unwrap_or(Tier::Unresolved),
                    path: row.path,
                    line: row.line,
                    text: row.text,
                    through: row
                        .bound_to
                        .map(|d| format!("{} {}:{}", d.name, d.path, d.line)),
                });
            }
            if !hops.is_empty() {
                let tier = hops.iter().map(|h| h.tier).max().unwrap_or(Tier::Inferred);
                let mut shown = std::collections::BTreeMap::<Entity, BTreeSet<u32>>::new();
                for hop in &hops {
                    shown
                        .entry(hop.from.clone())
                        .or_default()
                        .insert(hop.from.line);
                    shown.entry(hop.to.clone()).or_default().insert(hop.to.line);
                    if hop.path == hop.from.path {
                        shown.entry(hop.from.clone()).or_default().insert(hop.line);
                    }
                }
                out.evidence = shown
                    .into_iter()
                    .map(|(entity, wanted)| {
                        let lines = wanted
                            .into_iter()
                            .map(|line| (line, asked.line(&entity.path, line)))
                            .collect();
                        Excerpt { entity, lines }
                    })
                    .collect();
                out.paths.push(EvidencePath {
                    why: "a bounded static call path".to_owned(),
                    tier,
                    hops,
                });
            }
        }
        if out.paths.is_empty() {
            out.notes
                .push("no permitted path found; this is not proof that no path exists".to_owned());
        }
        out
    })
}
