//! One grammar for each language: which parser reads it, and which of its nodes define something.
//!
//! To add one, write a module like the others, name it in `GRAMMARS`, and mark its row in `codaris_core::languages`.

mod c;
mod csharp;
mod go;
mod java;
mod kotlin;
mod php;
mod python;
mod ruby;
mod rust;
mod script;

use codaris_core::Language as Known;
use std::path::Path;
use tree_sitter::{Language, Node};

/// Kind of a definition and the node that names it.
type Found<'t> = Option<(&'static str, Node<'t>)>;

pub(crate) struct Grammar {
    /// Row of the language in the table that all parts share.
    id: &'static str,
    /// The parser for an extension, given in lower case.
    parser: fn(&str) -> Language,
    /// The definition a node of this source stands for. Declarations without a body (C++ forward declarations, `struct stat st;`)
    /// are none.
    pub define: for<'t> fn(Node<'t>, &str, &Above<'_, 't>) -> Found<'t>,
    /// What the parser is given instead of the source, where macros would confuse it. Every byte keeps its place.
    pub prepare: Option<fn(&str) -> std::borrow::Cow<'_, str>>,
}

const GRAMMARS: &[Grammar] = &[
    rust::GRAMMAR,
    python::GRAMMAR,
    script::TYPESCRIPT,
    script::JAVASCRIPT,
    c::PLUS,
    c::PLAIN,
    go::GRAMMAR,
    java::GRAMMAR,
    csharp::GRAMMAR,
    php::GRAMMAR,
    kotlin::GRAMMAR,
    ruby::GRAMMAR,
];

pub(crate) struct Chosen {
    pub language: &'static Known,
    pub grammar: &'static Grammar,
    pub end: String,
}

impl Chosen {
    pub fn of(path: &Path) -> Option<Self> {
        let language = Known::of(path.to_str()?).filter(|l| l.parsed)?;
        let grammar = GRAMMARS.iter().find(|g| g.id == language.id)?;
        let end = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(Chosen {
            language,
            grammar,
            end,
        })
    }

    pub fn parser(&self) -> Language {
        (self.grammar.parser)(&self.end)
    }
}

/// The nodes around one, from near to far. A node finds its parent from the root down, which takes long in a wide file.
pub(crate) struct Above<'a, 't> {
    /// Each node with parts of its own, and where the one around it stands.
    pub around: &'a [(Node<'t>, usize)],
    /// The nearest; past the end for the root.
    pub at: usize,
}

impl<'t> Above<'_, 't> {
    fn nodes(&self) -> impl Iterator<Item = Node<'t>> + '_ {
        let step = |at: usize| self.around.get(at).copied();
        std::iter::successors(step(self.at), move |(_, up)| step(*up)).map(|(node, _)| node)
    }

    /// Nearest ancestor kind, skipping wrappers that do not change scope.
    fn kind(&self, transparent: &[&str]) -> Option<&'t str> {
        self.nodes()
            .map(|node| node.kind())
            .find(|kind| !transparent.contains(kind))
    }
}

fn named<'t>(kind: &'static str, node: Node<'t>) -> Found<'t> {
    Some((kind, node.child_by_field_name("name")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_and_the_grammars_name_the_same_languages() {
        let mut known = Known::ids(|l| l.parsed);
        let mut read: Vec<&str> = GRAMMARS.iter().map(|g| g.id).collect();
        known.sort_unstable();
        read.sort_unstable();
        assert_eq!(known, read);
    }

    #[test]
    fn every_parser_loads() {
        for language in codaris_core::languages::LANGUAGES
            .iter()
            .filter(|l| l.parsed)
        {
            for end in language.extensions {
                let chosen = Chosen::of(Path::new(&format!("a.{end}")));
                let parser = chosen.map(|c| c.parser());
                let loads =
                    parser.is_some_and(|p| tree_sitter::Parser::new().set_language(&p).is_ok());
                assert!(loads, "{end}");
            }
        }
    }
}
