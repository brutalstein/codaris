//! Calls inside the arguments of macros.

use super::{field, kids, text, tree, MAX_DEPTH};
use std::collections::HashSet;
use tree_sitter::Node;

/// Bytes from here to there, and what they become.
type Edit = (usize, usize, u8);

/// One macro that was opened: where it is written, and which edits are its own.
struct Unit {
    from: usize,
    to: usize,
    edits: std::ops::Range<usize>,
}

#[derive(Default)]
struct Opened {
    edits: Vec<Edit>,
    units: Vec<Unit>,
    /// Where the names of macros start.
    names: HashSet<usize>,
}

impl Opened {
    /// Name, `!`, arguments. Says whether the arguments are now an expression.
    fn open(&mut self, source: &str, name: Node, tokens: Node) -> bool {
        let first = self.edits.len();
        let opened = self.edit(source, name, tokens);
        if opened {
            self.units.push(Unit {
                from: name.start_byte(),
                to: tokens.end_byte(),
                edits: first..self.edits.len(),
            });
        }
        opened
    }

    fn edit(&mut self, source: &str, name: Node, tokens: Node) -> bool {
        // `quote!(call(x))` writes code and calls nothing.
        if text(name, source).contains("quote") {
            return false;
        }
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
                        self.edits.push((at, at + 1, b' '));
                    }
                }
                self.edits.push((mark, mark + 1, b' '));
                self.names.insert(name.start_byte());
                if text(name, source) == "matches" {
                    // The second argument is a pattern.
                    if let Some(comma) = first_comma(text(tokens, source)) {
                        let from = tokens.start_byte() + comma;
                        self.edits.push((from, tokens.end_byte() - 1, b' '));
                    }
                }
                true
            }
            Some(b'[') => {
                self.edits.push((name.start_byte(), mark + 1, b' '));
                true
            }
            // `abort! { span, "…" }`
            Some(b'{') => {
                let (from, to) = (tokens.start_byte(), tokens.end_byte());
                self.edits.push((mark, mark + 1, b' '));
                self.edits.push((from, from + 1, b'('));
                self.edits.push((to - 1, to, b')'));
                self.names.insert(name.start_byte());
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
    for (from, to, with) in edits {
        for byte in out.get_mut(*from..*to)? {
            if *byte != b'\n' {
                *byte = *with;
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
    let Opened {
        edits,
        units,
        mut names,
    } = opened;
    if edits.is_empty() {
        return None;
    }
    let body = blank(source, edits.iter())?;
    if !tree(&body)?.root_node().has_error() {
        return Some((body, names));
    }
    // Some arguments are no expressions: `json!({"a": 1})`. Each macro is tried by itself, those inside others first,
    // so that one that stays closed does not close those around it.
    let mut body = source.as_bytes().to_vec();
    for unit in units.iter().rev() {
        let own = &edits[unit.edits.clone()];
        let before = body.get(unit.from..unit.to)?.to_vec();
        for (from, to, with) in own {
            for byte in body.get_mut(*from..*to)? {
                if *byte != b'\n' {
                    *byte = *with;
                }
            }
        }
        let text = String::from_utf8_lossy(&body[unit.from..unit.to]);
        let alone = tree(&format!("fn _of() {{ {text}; }}"))?;
        if alone.root_node().has_error() {
            body[unit.from..unit.to].copy_from_slice(&before);
            names.remove(&unit.from);
        }
    }
    Some((String::from_utf8(body).ok()?, names))
}
