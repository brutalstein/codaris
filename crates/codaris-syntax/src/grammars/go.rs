use super::{named, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "go",
    parser: |_| tree_sitter_go::LANGUAGE.into(),
    define,
    prepare: None,
};

fn define(node: Node<'_>) -> Found<'_> {
    let kind = match node.kind() {
        "function_declaration" => "function",
        "method_declaration" | "method_elem" => "method",
        "type_spec" | "type_alias" => "type",
        _ => return None,
    };
    named(kind, node)
}
