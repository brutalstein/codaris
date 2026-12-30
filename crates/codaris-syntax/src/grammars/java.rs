use super::{named, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "java",
    parser: |_| tree_sitter_java::LANGUAGE.into(),
    define,
    prepare: None,
};

fn define(node: Node<'_>) -> Found<'_> {
    let kind = match node.kind() {
        "class_declaration" | "record_declaration" => "class",
        "interface_declaration" | "enum_declaration" | "annotation_type_declaration" => "type",
        "method_declaration" | "constructor_declaration" | "compact_constructor_declaration" => {
            "method"
        }
        _ => return None,
    };
    named(kind, node)
}
