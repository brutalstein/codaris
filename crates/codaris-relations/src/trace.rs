//! Callers, callees, implementations, impact and call paths of one definition, for TypeScript, JavaScript and Python;
//! `systems` answers for Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby.
//!
//! Every relationship is worked out from source that was just checked against its hash, so there is no graph that could
//! be out of date. With `compiled`, an imported SCIP or LSP snapshot is asked first, for files whose hash it still has.

use crate::resolve::utf8_column;
use crate::{
    database, open, open_index_ro, project_file, storage_dir, verify_path_in_root, ImpactHit,
    ImpactReport, Result,
};
use codaris_index::semantic::{ask, Compiled, Snapshot};
use codaris_semantics::query::{Relation, Tier, UsesKind};
use codaris_semantics::walk::{Bounds, Hop, Via, Walker};
use codaris_semantics::{supported, At, LinkKind, Place, Program, Status};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;

pub(crate) const MAX_DEFINITIONS: usize = 12;
pub const MAX_STEPS: usize = 8;
pub const MAX_ROWS: usize = 5000;
/// Definitions followed while looking for a path between two.
pub(crate) const MAX_FOLLOWED: usize = 400;
/// Inference step budget for a single `Relationship::Path` query.
const PATH_WORK: u64 = 1_000_000;
pub(crate) const MAX_LINE: usize = 160;
/// Places shown that share only the name.
const MAX_UNRESOLVED: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Relationship {
    Callers,
    Callees,
    References,
    Implementations,
    Impact,
    Path,
}

impl Relationship {
    pub const NAMES: [&'static str; 6] = [
        "callers",
        "callees",
        "references",
        "implementations",
        "impact",
        "path",
    ];

    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "callers" => Self::Callers,
            "callees" => Self::Callees,
            "references" => Self::References,
            "implementations" => Self::Implementations,
            "impact" => Self::Impact,
            "path" => Self::Path,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Question {
    /// `name`, `Owner.name`, `path:line` or `path:name`
    pub symbol: String,
    pub relationship: Relationship,
    /// Where a path starts: the caller. `symbol` is where it ends.
    pub from: Option<String>,
    pub depth: usize,
    pub limit: usize,
    /// Prefer imported compiler answers over inferred ones.
    pub compiled: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Definition {
    pub name: String,
    pub kind: &'static str,
    pub path: String,
    pub line: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    /// call, reference, type, base, override or import
    pub kind: LinkKind,
    /// compiler, inferred, possible or unresolved; `None` for a callee outside the project
    pub tier: Option<Tier>,
    pub depth: usize,
    pub path: String,
    pub line: u32,
    /// The definition the place stands in; `None` at the top of a file.
    pub from: Option<Definition>,
    pub to: Vec<Definition>,
    /// What a possible call is bound to, when a method that replaces it was asked about.
    pub bound_to: Option<Definition>,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Answer {
    pub relationship: Relationship,
    pub definitions: Vec<Definition>,
    pub rows: Vec<Row>,
    /// Calls that leave the project, by name (callees only).
    pub external: Vec<String>,
    /// Places with the same name whose target could not be found out.
    pub unresolved: usize,
    /// BLAKE3 of each file a row stands in.
    pub digests: BTreeMap<String, String>,
    pub truncated: bool,
    pub notes: Vec<String>,
}

fn definition(program: &Program, at: At) -> Definition {
    let place = program.place(at);
    Definition {
        name: program.qualified(at),
        kind: place.kind,
        path: place.path,
        line: place.line,
        end_line: place.end_line,
    }
}

/// Definitions a question can mean.
pub(crate) fn find(program: &mut Program, symbol: &str) -> Vec<At> {
    if let Some((path, rest)) = symbol.rsplit_once(':').filter(|(p, _)| supported(p)) {
        let path = path.trim_end_matches(':').replace('\\', "/");
        if let Ok(line) = rest.parse::<u32>() {
            return program.definition_at(&path, line).into_iter().collect();
        }
        return named(program, rest, Some(&path));
    }
    named(program, symbol, None)
}

fn named(program: &mut Program, symbol: &str, path: Option<&str>) -> Vec<At> {
    let symbol = symbol.trim_end_matches("()").replace("::", ".");
    match symbol.rsplit_once('.') {
        Some((owner, name)) => {
            let owner = owner.rsplit('.').next().unwrap_or(owner);
            program.definitions_of(name, Some(owner), path)
        }
        None => program.definitions_of(&symbol, None, path),
    }
}

fn row(program: &mut Program, relation: &Relation, depth: usize, wanted: &[At]) -> Row {
    let link = &relation.link;
    let mut known = |place: &Place| match program.at(place) {
        Some(at) => definition(program, at),
        None => Definition {
            name: place.name.clone(),
            kind: place.kind,
            path: place.path.clone(),
            line: place.line,
            end_line: place.end_line,
        },
    };
    let from = link.from.as_ref().map(&mut known);
    let bound_to = relation.through.as_ref().map(&mut known);
    let to = match relation.target.and_then(|i| wanted.get(i)) {
        Some(at) => vec![definition(program, *at)],
        None => link.to.iter().map(&mut known).collect(),
    };
    Row {
        kind: link.kind,
        tier: Some(relation.tier),
        depth,
        path: link.path.clone(),
        line: link.line,
        from,
        to,
        bound_to,
        text: line_of(program, &link.path, link.line),
    }
}

pub(crate) fn line_of(program: &mut Program, path: &str, line: u32) -> String {
    shown(&program.line(path, line).unwrap_or_default())
}

/// A line as an answer shows it. Of one that holds a whole packed file only the start is looked at, up to a blank, so
/// that no secret is cut in two and shown.
pub(crate) fn shown(line: &str) -> String {
    let line = line.trim();
    let start = match line.char_indices().nth(MAX_LINE * 16) {
        Some((cut, _)) => &line[..line[..cut].rfind(char::is_whitespace).unwrap_or(cut)],
        None => line,
    };
    let text = codaris_core::redact_secrets(start);
    match text.char_indices().nth(MAX_LINE) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None if start.len() < line.len() => format!("{text}…"),
        None => text.into_owned(),
    }
}

/// Reconciles the index, then answers.
pub fn trace(project: &Path, question: &Question) -> Result<Answer> {
    codaris_index::synchronize(project)?;
    trace_in_db(
        project,
        &storage_dir(project)?.join("index.sqlite3"),
        question,
    )
}

/// Answers from an index that is already up to date.
pub fn trace_in_db(project: &Path, index: &Path, question: &Question) -> Result<Answer> {
    // A path says which language is meant; a bare name can stand in either.
    let ends = [Some(&question.symbol), question.from.as_ref()];
    let within = |known: fn(&str) -> bool| {
        let path = |s: &&String| {
            s.rsplit_once(':')
                .is_some_and(|(p, _)| known(p.trim_end_matches(':')))
        };
        ends.iter().flatten().any(path)
    };
    let systems = within(codaris_semantics::systems::supported);
    let mut answer = match systems {
        true => Answer::new(question.relationship),
        false => trace_typed(project, index, question)?,
    };
    if systems || !within(supported) {
        answer = answer.join(crate::systems::trace(project, index, question)?, question);
    }
    if answer.definitions.is_empty() {
        answer.notes.insert(0, format!(
            "no function, method, class or type named `{}` in TypeScript, JavaScript, Python, Rust, Go, Java, Kotlin, C#, C, C++, PHP or Ruby; for variables and other languages: codaris_context",
            question.symbol
        ));
    }
    let paths: BTreeSet<String> = answer
        .rows
        .iter()
        .flat_map(|r| {
            std::iter::once(r.path.clone())
                .chain(r.from.iter().map(|d| d.path.clone()))
                .chain(r.to.iter().map(|d| d.path.clone()))
                .chain(r.bound_to.iter().map(|d| d.path.clone()))
        })
        .chain(answer.definitions.iter().map(|d| d.path.clone()))
        .collect();
    let (digests, changed) = live(project, index, paths)?;
    answer.digests = digests;
    if !changed.is_empty() {
        let fresh = |r: &Row| {
            !changed.contains(&r.path)
                && r.from
                    .iter()
                    .chain(&r.to)
                    .chain(&r.bound_to)
                    .all(|d| !changed.contains(&d.path))
        };
        if question.relationship == Relationship::Path && !answer.rows.iter().all(fresh) {
            answer.rows.clear();
        } else {
            answer.rows.retain(fresh);
        }
        answer.definitions.retain(|d| !changed.contains(&d.path));
        answer.note_unread(changed.len());
    }
    Ok(answer)
}

fn trace_typed(project: &Path, index: &Path, question: &Question) -> Result<Answer> {
    let compiled: Option<Snapshot> = question.compiled.then(|| {
        let (project, index) = (project.to_path_buf(), index.to_path_buf());
        Box::new(move || snapshot(&project, &index)) as Snapshot
    });
    let asked = question.clone();
    ask(project, index, compiled, move |program| {
        run(program, &asked)
    })
}

/// The hashes of files that are still what was indexed, and the files that are not.
pub(crate) fn live(
    project: &Path,
    index: &Path,
    paths: BTreeSet<String>,
) -> Result<(BTreeMap<String, String>, BTreeSet<String>)> {
    if paths.is_empty() {
        return Ok((BTreeMap::new(), BTreeSet::new()));
    }
    let root = project.canonicalize()?;
    let conn = open_index_ro(index)?;
    let mut stmt = conn.prepare("SELECT hash FROM files WHERE path=?1")?;
    let (mut digests, mut changed) = (BTreeMap::new(), BTreeSet::new());
    for path in paths {
        let hash: Option<String> = stmt.query_row(params![path], |r| r.get(0)).optional()?;
        // Parsed files are kept between questions: look at the disk once more before citing a line.
        match hash.filter(|hash| verify_path_in_root(&root, &path, hash)) {
            Some(hash) => {
                digests.insert(path, hash);
            }
            None => {
                changed.insert(path);
            }
        }
    }
    Ok((digests, changed))
}

fn run(program: &mut Program, question: &Question) -> Answer {
    let limit = question.limit.clamp(1, MAX_ROWS);
    let depth = question.depth.clamp(1, MAX_STEPS);
    let mut answer = Answer::new(question.relationship);
    let wanted = find(program, &question.symbol);
    answer.definitions = wanted
        .iter()
        .take(MAX_ROWS)
        .map(|at| definition(program, *at))
        .collect();
    if wanted.is_empty() {
        return answer;
    }
    if wanted.len() > MAX_DEFINITIONS {
        answer.note_several(wanted.len());
        return answer;
    }
    match question.relationship {
        Relationship::Callers | Relationship::References | Relationship::Implementations => {
            if question.relationship == Relationship::Callers && depth > 1 {
                chains(program, &wanted, false, depth, limit, &mut answer);
            } else {
                uses(program, &wanted, limit, &mut answer);
            }
        }
        Relationship::Impact => chains(program, &wanted, true, depth, limit, &mut answer),
        Relationship::Callees => callees(program, &wanted, limit, &mut answer),
        Relationship::Path => path(program, &wanted, question, &mut answer),
    }
    answer
}

fn uses(program: &mut Program, wanted: &[At], limit: usize, answer: &mut Answer) {
    let kind = match answer.relationship {
        Relationship::Callers => UsesKind::CallsOnly,
        Relationship::Implementations => UsesKind::ImplementationsOnly,
        _ => UsesKind::All,
    };
    let found = program.uses_filtered(wanted, kind);
    answer.truncated = found.capped;
    answer.note_unread(found.unread);
    if !found.names.is_empty() {
        let names = found.names.iter().take(8).cloned().collect::<Vec<_>>();
        answer
            .notes
            .push(format!("also looked for: {}", names.join(", ")));
    }
    for relation in &found.relations {
        let kind = relation.link.kind;
        let asked = match answer.relationship {
            Relationship::Callers => kind == LinkKind::Call,
            Relationship::Implementations => matches!(kind, LinkKind::Base | LinkKind::Override),
            _ => true,
        };
        if !asked || relation.tier == Tier::Elsewhere {
            continue;
        }
        if relation.tier == Tier::Unresolved {
            answer.unresolved += 1;
        }
        if answer.rows.len() >= MAX_ROWS {
            answer.truncated = true;
            continue;
        }
        let row = row(program, relation, 1, wanted);
        answer.rows.push(row);
    }
    answer.settle(limit);
}

fn chains(
    program: &mut Program,
    wanted: &[At],
    all: bool,
    depth: usize,
    limit: usize,
    answer: &mut Answer,
) {
    let found = program.reach(wanted, None, all, depth, limit);
    answer.truncated = found.capped;
    answer.note_unread(found.unread);
    for step in &found.steps {
        let mut row = row(program, &step.relation, step.depth, wanted);
        if step.depth > 1 {
            // `target` counts definitions of the step, not of the question.
            let next = step.next.and_then(|i| answer.rows.get(i));
            row.to = next.and_then(|r| r.from.clone()).into_iter().collect();
        }
        row.tier = Some(step.tier);
        answer.rows.push(row);
    }
}

fn callees(program: &mut Program, wanted: &[At], limit: usize, answer: &mut Answer) {
    let mut external = BTreeSet::new();
    for at in wanted {
        for link in program.outgoing(*at) {
            if link.kind != LinkKind::Call {
                continue;
            }
            let tier = match link.status {
                Status::External => {
                    external.insert(link.name.clone());
                    continue;
                }
                Status::Inferred if link.compiled => Tier::Compiler,
                Status::Inferred => Tier::Inferred,
                Status::Value | Status::Unresolved => {
                    answer.unresolved += 1;
                    Tier::Unresolved
                }
            };
            if answer.rows.len() >= limit {
                answer.truncated = true;
                continue;
            }
            let relation = Relation {
                link,
                tier,
                target: None,
                through: None,
            };
            let row = row(program, &relation, 1, &[]);
            answer.rows.push(row);
        }
    }
    answer.external = external.into_iter().take(60).collect();
}

fn hop_row(program: &mut Program, hop: &Hop, depth: usize) -> Row {
    let mut known = |place: &Place| match program.at(place) {
        Some(at) => definition(program, at),
        None => Definition {
            name: place.name.clone(),
            kind: place.kind,
            path: place.path.clone(),
            line: place.line,
            end_line: place.end_line,
        },
    };
    let from = hop.link.from.as_ref().map(&mut known);
    let bound_to = hop.through.as_ref().map(&mut known);
    let from = from.or_else(|| Some(definition(program, hop.from)));
    let to = vec![definition(program, hop.to)];
    Row {
        kind: hop.link.kind,
        tier: Some(hop.tier),
        depth,
        path: hop.link.path.clone(),
        line: hop.link.line,
        from,
        to,
        bound_to,
        text: line_of(program, &hop.link.path, hop.link.line),
    }
}

fn path(program: &mut Program, wanted: &[At], question: &Question, answer: &mut Answer) {
    let start = question.from.as_deref().unwrap_or_default();
    let sources = find(program, start);
    let [source] = sources[..] else {
        answer.note_start(start, sources.len());
        return;
    };
    let depth = question.depth.clamp(1, MAX_STEPS);
    let bounds = Bounds {
        depth,
        nodes: MAX_FOLLOWED,
        work: PATH_WORK,
    };
    let found = Walker::new(program, PATH_WORK).connect(
        &[source],
        wanted,
        &[Via::Call, Via::Dispatch],
        &bounds,
    );
    answer.note_unread(found.unread);
    let best = found.ways.iter().min_by_key(|way| {
        let worst = way.iter().map(|h| h.tier).max().unwrap_or(Tier::Inferred);
        (worst, way.len())
    });
    let Some(way) = best else {
        answer.note_no_path(depth, found.capped);
        return;
    };
    for (index, hop) in way.iter().enumerate() {
        answer.rows.push(hop_row(program, hop, index + 1));
    }
}

impl Answer {
    pub(crate) fn new(relationship: Relationship) -> Self {
        Answer {
            relationship,
            definitions: Vec::new(),
            rows: Vec::new(),
            external: Vec::new(),
            unresolved: 0,
            digests: BTreeMap::new(),
            truncated: false,
            notes: Vec::new(),
        }
    }

    /// Puts what two languages of one project know together.
    fn join(mut self, other: Self, question: &Question) -> Self {
        if other.definitions.is_empty() {
            return self;
        }
        // A path lies within one language: the one that has it answers.
        let path = question.relationship == Relationship::Path;
        if self.definitions.is_empty() || (path && self.rows.is_empty()) {
            return other;
        }
        if path {
            return self;
        }
        self.definitions.extend(other.definitions);
        self.rows.extend(other.rows);
        self.rows.sort_by(|a, b| {
            (a.tier, a.depth, &a.path, a.line).cmp(&(b.tier, b.depth, &b.path, b.line))
        });
        self.external.extend(other.external);
        self.external.sort();
        self.external.dedup();
        self.unresolved += other.unresolved;
        self.truncated |= other.truncated;
        self.notes.extend(other.notes);
        let limit = question.limit.clamp(1, MAX_ROWS);
        if self.rows.len() > limit {
            self.rows.truncate(limit);
            self.truncated = true;
        }
        self
    }

    pub(crate) fn note_several(&mut self, count: usize) {
        self.notes.push(format!(
            "{count} definitions of that name; ask for one of them as Owner.name or path:line"
        ));
    }

    pub(crate) fn note_start(&mut self, start: &str, count: usize) {
        self.notes.push(format!(
            "`{start}` names {count} definitions; a path needs one: Owner.name or path:line"
        ));
    }

    pub(crate) fn note_no_path(&mut self, depth: usize, capped: bool) {
        self.truncated |= capped;
        self.notes.push(match capped {
            true => format!("no path found among the first {MAX_FOLLOWED} callers; there may be one"),
            false => format!("no chain of at most {depth} known calls; calls that could not be resolved may still connect them"),
        });
    }

    pub(crate) fn note_unread(&mut self, unread: usize) {
        if unread > 0 {
            self.truncated = true;
            self.notes.push(format!(
                "{unread} files changed since they were indexed or could not be read, and are left out"
            ));
        }
    }

    /// What is known comes first: a cut must not hide it behind guesses.
    pub(crate) fn settle(&mut self, limit: usize) {
        self.rows
            .sort_by(|a, b| (a.tier, &a.path, a.line).cmp(&(b.tier, &b.path, b.line)));
        if self.unresolved > MAX_UNRESOLVED {
            let known = self
                .rows
                .partition_point(|r| r.tier < Some(Tier::Unresolved));
            self.rows.truncate(known + MAX_UNRESOLVED);
            self.notes.push(format!(
                "{} more places write the name but could not be bound; codaris_context lists them",
                self.unresolved - MAX_UNRESOLVED
            ));
        }
        if self.rows.len() > limit {
            self.notes
                .push(format!("{} of {} places shown", limit, self.rows.len()));
            self.rows.truncate(limit);
            self.truncated = true;
        }
    }

    /// One line per relationship, the surest first.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        let word = Relationship::NAMES[self.relationship as usize];
        for one in &self.definitions {
            let _ = writeln!(
                out,
                "{word} of {} {} {}:{}-{}",
                one.kind, one.name, one.path, one.line, one.end_line
            );
        }
        let several = self.definitions.len() > 1;
        let nested = self.rows.iter().any(|r| r.depth > 1);
        for row in &self.rows {
            let tier = match row.tier {
                Some(Tier::Compiler) => "compiler",
                Some(Tier::Inferred) => "inferred",
                Some(Tier::Possible) => "possible",
                _ => "unresolved",
            };
            let kind = format!("{:?}", row.kind).to_lowercase();
            let depth = if nested {
                format!("{} ", row.depth)
            } else {
                String::new()
            };
            let from = row.from.as_ref();
            let from = from.map_or("(top level)".to_owned(), |f| f.name.clone());
            let _ = write!(
                out,
                "{depth}{tier} {kind} {}:{} [{from}]",
                row.path, row.line
            );
            let outward = matches!(
                self.relationship,
                Relationship::Callees | Relationship::Path
            );
            if outward || several || row.depth > 1 {
                for to in &row.to {
                    if outward {
                        let _ = write!(out, " -> {} {}:{}", to.name, to.path, to.line);
                    } else {
                        let _ = write!(out, " -> {}", to.name);
                    }
                }
            }
            if let Some(bound) = &row.bound_to {
                let _ = write!(
                    out,
                    " (bound to {} {}:{})",
                    bound.name, bound.path, bound.line
                );
            }
            let _ = writeln!(out, " {}", row.text);
        }
        if !self.external.is_empty() {
            let _ = writeln!(out, "outside the project: {}", self.external.join(", "));
        }
        for note in &self.notes {
            let _ = writeln!(out, "note: {note}");
        }
        let count = |t: Tier| self.rows.iter().filter(|r| r.tier == Some(t)).count();
        let _ = writeln!(
            out,
            "{} compiler, {} inferred, {} possible (run-time dispatch or an unsettled overload), {} unresolved; source checked against its hash{}",
            count(Tier::Compiler),
            count(Tier::Inferred),
            count(Tier::Possible),
            self.unresolved,
            if self.truncated { "; TRUNCATED" } else { "" }
        );
        out
    }
}

/// Files that use what a file defines, found from source alone, against an already-reconciled index.
pub(crate) fn impact_from_source_in_db(
    project: &Path,
    index: &Path,
    relative: &Path,
    depth: usize,
    limit: usize,
) -> Result<ImpactReport> {
    let (changed, _) = project_file(project, relative)?;
    ask(project, index, None, move |program| {
        let mut report = ImpactReport {
            changed_file: changed.clone(),
            source: "static-analysis".to_owned(),
            hits: Vec::new(),
            stale_evidence_discarded: 0,
            truncated: false,
            interpretation:
                "uses-bound-by-static-analysis;deeper-hits-use-something-that-uses-the-file",
        };
        let all = program.definitions_in(&changed);
        let mut found = program.reach(&all, None, true, depth, 1000);
        let (variables, capped) = program.variable_uses(&changed);
        report.truncated = found.capped || capped;
        report.stale_evidence_discarded = found.unread;
        let mut users = Vec::new();
        for link in &variables {
            users.extend(link.from.as_ref().and_then(|p| program.at(p)));
        }
        if depth > 1 && !users.is_empty() {
            users.sort_unstable();
            users.dedup();
            let further = program.reach(&users, None, true, depth - 1, 1000);
            report.truncated |= further.capped;
            for mut step in further.steps {
                step.depth += 1;
                found.steps.push(step);
            }
        }
        let mut seen = BTreeSet::from([changed.clone()]);
        for link in variables {
            if seen.contains(&link.path) {
                continue;
            }
            if report.hits.len() >= limit {
                report.truncated = true;
                break;
            }
            if seen.insert(link.path.clone()) {
                report.hits.push(ImpactHit {
                    path: link.path,
                    depth: 1,
                    via_symbol: link.name,
                    referenced_at_line: link.line as usize,
                    definition_path: changed.clone(),
                    definition_line: 1,
                    provenance: "static-analysis".to_owned(),
                    interpretation: "inferred-reference-to-a-variable",
                });
            }
        }
        found
            .steps
            .sort_by_key(|s| (s.tier == Tier::Possible, s.depth));
        for step in &found.steps {
            let link = &step.relation.link;
            if !seen.insert(link.path.clone()) {
                continue;
            }
            if report.hits.len() >= limit {
                report.truncated = true;
                break;
            }
            let Some(to) = link.to.first() else { continue };
            let name = program
                .at(to)
                .map_or(to.name.clone(), |at| program.qualified(at));
            report.hits.push(ImpactHit {
                path: link.path.clone(),
                depth: step.depth,
                via_symbol: name,
                referenced_at_line: link.line as usize,
                definition_path: to.path.clone(),
                definition_line: to.line as usize,
                provenance: "static-analysis".to_owned(),
                interpretation: if step.tier == Tier::Possible {
                    "possible-run-time-dispatch"
                } else if step.depth > 1 {
                    "potential-transitive-impact"
                } else {
                    "inferred-reference"
                },
            });
        }
        report
    })
}

/// What an imported snapshot knows, for files that still have the hash it was imported for.
fn snapshot(project: &Path, index: &Path) -> Result<Rc<Compiled>> {
    if !database(project)?.is_file() {
        return Err("no semantic snapshot: import SCIP or captured LSP references first".into());
    }
    let known = open(project)?;
    let admitted = Connection::open_with_flags(index, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut fresh: BTreeSet<String> = BTreeSet::new();
    {
        let mut stmt = known.prepare("SELECT path,digest FROM evidence_files")?;
        let mut same = admitted.prepare("SELECT 1 FROM files WHERE path=?1 AND hash=?2")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (path, digest) = row?;
            if same.exists(params![path, digest])? {
                fresh.insert(path);
            }
        }
    }
    let root = project.canonicalize()?;
    type Sites = HashMap<(u32, u32), Vec<String>>;
    let sites: RefCell<HashMap<String, Rc<Sites>>> = RefCell::default();
    let load = move |known: &Connection, path: &str| -> Result<Sites> {
        let text = std::fs::read_to_string(root.join(path))?;
        let lines: Vec<&str> = text.lines().collect();
        let mut stmt = known.prepare_cached(
            "SELECT symbol,line,column,position_encoding FROM semantic_sites WHERE path=?1",
        )?;
        let rows = stmt.query_map(params![path], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, usize>(2)?,
                r.get::<_, i32>(3)?,
            ))
        })?;
        let mut out = Sites::new();
        for row in rows {
            let (symbol, line, column, encoding) = row?;
            let written = lines.get((line as usize).wrapping_sub(1));
            let column = written.and_then(|text| utf8_column(text, column, encoding));
            if let Some(column) = column {
                out.entry((line, column as u32)).or_default().push(symbol);
            }
        }
        Ok(out)
    };
    Ok(Rc::new(move |path: &str, line: u32, column: u32| {
        if !fresh.contains(path) {
            return None;
        }
        let cached = sites.borrow().get(path).cloned();
        let here = cached.unwrap_or_else(|| {
            let read = Rc::new(load(&known, path).unwrap_or_default());
            sites.borrow_mut().insert(path.to_owned(), read.clone());
            read
        });
        let symbols = here.get(&(line, column))?;
        let mut stmt = known
            .prepare_cached(
                "SELECT path,line FROM semantic_sites WHERE symbol=?1 AND kind='definition'
                 ORDER BY path,line",
            )
            .ok()?;
        let mut found = Vec::new();
        for symbol in symbols {
            let rows = stmt.query_map(params![symbol], |r| Ok((r.get(0)?, r.get(1)?)));
            found.extend(rows.ok()?.flatten());
        }
        found.retain(|(path, _): &(String, u32)| fresh.contains(path));
        found.dedup();
        (!found.is_empty()).then_some(found)
    }))
}

#[cfg(test)]
mod shown_tests {
    use super::{shown, MAX_LINE};

    #[test]
    fn a_packed_line_is_cut_where_no_word_is() {
        assert_eq!(shown("  let größe = 1;\r\n"), "let größe = 1;");
        let packed = "function load() { return 'é' } ".repeat(20_000);
        let short = shown(&packed);
        assert!(packed.starts_with(short.trim_end_matches('…')) && short.ends_with('…'));
        assert_eq!(short.chars().count(), MAX_LINE + 1);
        assert_eq!(shown(&"é".repeat(9_000)).chars().count(), MAX_LINE + 1);
    }
}
