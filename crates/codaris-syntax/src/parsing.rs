//! Parsing with an end: what a scanner reads ahead at each wrong token adds up, in the worst case to the square of the file.

use std::cell::Cell;
use tree_sitter::{ParseOptions, ParseState, Parser, Point, Tree};

/// Bytes handed out at a time.
const PIECE: usize = 4096;
/// How often a parser may read a source, and how much on top. In 8,000 files of 27 projects none was read more than eight
/// times, or more than 220 KB on top of its size.
const TIMES: usize = 64;
const ON_TOP: usize = 4 << 20;

/// Parses a source. `None` where the parser reads it over and over, so that one odd file cannot hold up all others.
/// That is counted in bytes and not in seconds: a file ends the same way on every machine.
pub fn parse(parser: &mut Parser, source: &str) -> Option<Tree> {
    let bytes = source.as_bytes();
    let read = Cell::new(0);
    let mut piece = |at: usize, _: Point| {
        let piece = &bytes[at.min(bytes.len())..(at + PIECE).min(bytes.len())];
        read.set(read.get() + piece.len());
        piece
    };
    let mut enough = |_: &ParseState| read.get() > bytes.len() * TIMES + ON_TOP;
    let options = ParseOptions::new().progress_callback(&mut enough);
    let tree = parser.parse_with_options(&mut piece, None, Some(options));
    if tree.is_none() {
        // It would go on with this source at the next.
        parser.reset();
    }
    tree
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_source_that_is_read_over_and_over_is_given_up_and_the_next_one_parsed() {
        let mut parser = Parser::new();
        let language = tree_sitter_kotlin_ng::LANGUAGE.into();
        parser.set_language(&language).expect("grammar");
        let line = "class A { fun load() = 1 } fun run() = A().load() ";
        let packed = line.repeat(4_000);
        assert!(parse(&mut parser, &packed).is_none());
        let kept = crate::analyze(std::path::Path::new("a.kt"), &packed);
        assert!(kept.expect("no error").expect("Kotlin").truncated);
        let next =
            parse(&mut parser, "class B {\n    fun größe() = \"日本語\"\n}\n").expect("tree");
        assert!(!next.root_node().has_error());
        assert_eq!(next.root_node().end_position().row, 3);
    }

    #[test]
    fn pieces_make_the_tree_of_the_whole() {
        let mut parser = Parser::new();
        let language = tree_sitter_python::LANGUAGE.into();
        parser.set_language(&language).expect("grammar");
        let text = "def größe(a):\n    return '日本語 ✓' + a\n\n".repeat(900);
        let whole = parser.parse(&text, None).expect("tree");
        let pieces = parse(&mut parser, &text).expect("tree");
        assert_eq!(whole.root_node().to_sexp(), pieces.root_node().to_sexp());
    }
}
