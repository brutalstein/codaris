use super::{enclosing, named, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "python",
    parser: |_| tree_sitter_python::LANGUAGE.into(),
    define,
    prepare: None,
};

fn define(node: Node<'_>) -> Found<'_> {
    let kind = match node.kind() {
        "function_definition" => match enclosing(node, &["block", "decorated_definition"]) {
            Some("class_definition") => "method",
            _ => "function",
        },
        "class_definition" => "class",
        _ => return None,
    };
    named(kind, node)
}
