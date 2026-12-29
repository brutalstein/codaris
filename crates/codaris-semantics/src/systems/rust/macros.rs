//! Calls inside the arguments of macros.

use super::{field, kids, text, tree, MAX_DEPTH};
use std::collections::HashSet;
use tree_sitter::Node;

/// Bytes to blank.
type Edit = (usize, usize);

#[derive(Default)]
struct Opened {
    edits: Vec<Edit>,
    /// Where the names of macros start.
    names: HashSet<usize>,
}

impl Opened {
    /// Name, `!`, arguments. Says whether the arguments are now an expression.
    fn open(&mut self, source: &str, name: Node, tokens: Node) -> bool {
        let gap = source.get(name.end_byte()..tokens.start_byte());
        let Some(mark) = gap.and_then(|g| g.find('!')) else {
            return false;
        };
        let mark = name.end_byte() + mark;
        match source.as_bytes().get(tokens.start_byte()) {
            Some(b'(') => {
                // `assert_snapshot!(value, @"…")`
                for (at, _) in text(tokens, source).match_indices("@") {
                    let at = tokens.start_byte() + at;
                    let rest = source[at + 1..].trim_start_matches(['r', '#']);
                    if source[..at].trim_end().ends_with(',') && rest.starts_with('"') {
                        self.edits.push((at, at + 1));
                    }
                }
                self.edits.push((mark, mark + 1));
                self.names.insert(name.start_byte());
                if text(name, source) == "matches" {
                    // The second argument is a pattern.
                    if let Some(comma) = first_comma(text(tokens, source)) {
                        let from = tokens.start_byte() + comma;
                        self.edits.push((from, tokens.end_byte() - 1));
                    }
                }
                true
            }
            Some(b'[') => {
                self.edits.push((name.start_byte(), mark + 1));
                true
            }
            _ => false,
        }
    }
}

fn first_comma(tokens: &str) -> Option<usize> {
    let mut deep = 0;
    tokens.bytes().position(|b| {
        match b {
            b'(' | b'[' | b'{' => deep += 1,
            b')' | b']' | b'}' => deep -= 1,
            _ => {}
        }
        b == b',' && deep == 1
    })
}

fn blank<'e>(source: &str, edits: impl Iterator<Item = &'e Edit>) -> Option<String> {
    let mut out = source.as_bytes().to_vec();
    for (from, to) in edits {
        for byte in out.get_mut(*from..*to)? {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Macros whose arguments are expressions become calls of the same length, so that what they call is seen:
/// `assert_eq!(a.b(), c)` is read as `assert_eq (a.b(), c)`. An argument list that does not parse is left as it was.
/// Returns the text and where the names of macros start; `None` when there is nothing to open.
pub(super) fn open(source: &str, root: Node) -> Option<(String, HashSet<usize>)> {
    let mut opened = Opened::default();
    let mut found: Vec<Edit> = Vec::new();
    let mut pending = vec![(root, 0u32)];
    while let Some((node, depth)) = pending.pop() {
        if depth > MAX_DEPTH * 2 || node.kind() == "macro_definition" {
            continue;
        }
        if node.kind() == "macro_invocation" {
            // Between items a macro makes items.
            let between = |p: Node| matches!(p.kind(), "source_file" | "declaration_list");
            if node.parent().is_some_and(between) {
                continue;
            }
            let tokens = kids(node).into_iter().find(|c| c.kind() == "token_tree");
            if let Some((name, tokens)) = field(node, "macro").zip(tokens) {
                if opened.open(source, name, tokens) {
                    found.push((node.start_byte(), node.end_byte()));
                    pending.push((tokens, depth + 1));
                }
            }
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        if node.kind() == "token_tree" {
            // Inside a macro there are only tokens: a name, `!`, and a group.
            for three in children.windows(3) {
                if three[0].kind() == "identifier"
                    && text(three[1], source) == "!"
                    && three[2].kind() == "token_tree"
                {
                    opened.open(source, three[0], three[2]);
                }
            }
            let groups = children.into_iter().filter(|c| c.kind() == "token_tree");
            pending.extend(groups.map(|c| (c, depth + 1)));
        } else {
            let named = children.into_iter().filter(Node::is_named);
            pending.extend(named.map(|c| (c, depth + 1)));
        }
    }
    let Opened { edits, mut names } = opened;
    if edits.is_empty() {
        return None;
    }
    let body = blank(source, edits.iter())?;
    let again = tree(&body)?;
    if !again.root_node().has_error() {
        return Some((body, names));
    }
    let mut broken = Vec::new();
    let mut pending = vec![again.root_node()];
    while let Some(node) = pending.pop() {
        if node.is_error() || node.is_missing() {
            broken.push((node.start_byte(), node.end_byte()));
        } else if node.has_error() {
            let mut cursor = node.walk();
            pending.extend(node.children(&mut cursor));
        }
    }
    found.retain(|(from, to)| broken.iter().any(|(a, b)| a < to && from <= b));
    let left = |at: usize| found.iter().any(|(from, to)| *from <= at && at < *to);
    names.retain(|at| !left(*at));
    let body = blank(source, edits.iter().filter(|e| !left(e.0)))?;
    Some((body, names))
}
