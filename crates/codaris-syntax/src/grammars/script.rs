//! TypeScript and JavaScript.

use super::{named, Above, Found, Grammar};
use tree_sitter::Node;

pub(super) const TYPESCRIPT: Grammar = Grammar {
    id: "typescript",
    parser: |end| match end {
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        _ => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
    },
    define,
    prepare: None,
};

/// Plain JavaScript commonly contains JSX; the TSX grammar accepts both.
pub(super) const JAVASCRIPT: Grammar = Grammar {
    id: "javascript",
    parser: |_| tree_sitter_typescript::LANGUAGE_TSX.into(),
    define,
    prepare: None,
};

fn has_function(node: Node<'_>, field: &str) -> bool {
    node.child_by_field_name(field).is_some_and(|value| {
        matches!(
            value.kind(),
            "arrow_function" | "function_expression" | "function" | "generator_function"
        )
    })
}

fn define<'t>(node: Node<'t>, _: &str, _: &Above<'_, 't>) -> Found<'t> {
    let kind = match node.kind() {
        "function_declaration" | "generator_function_declaration" => "function",
        "method_definition" | "abstract_method_signature" => "method",
        // Arrow functions bound to variables or class fields are definitions;
        // ordinary constants and fields are not.
        "variable_declarator" if has_function(node, "value") => "function",
        "public_field_definition" | "field_definition" if has_function(node, "value") => {
            return node
                .child_by_field_name("name")
                .or_else(|| node.child_by_field_name("property"))
                .map(|name| ("method", name));
        }
        // `exports.parse = function`, `Router.prototype.find = function`, `run = () => ...`.
        "assignment_expression" if has_function(node, "right") => {
            let left = node.child_by_field_name("left")?;
            return match left.kind() {
                "identifier" => Some(("function", left)),
                "member_expression" => Some(("method", left.child_by_field_name("property")?)),
                _ => None,
            };
        }
        // `{ parse: function () {...} }`; one-line callbacks of options are not worth a name.
        "pair"
            if has_function(node, "value")
                && node.end_position().row > node.start_position().row =>
        {
            let key = node.child_by_field_name("key")?;
            return (key.kind() == "property_identifier").then_some(("method", key));
        }
        "interface_declaration" | "type_alias_declaration" | "enum_declaration" => "type",
        "class_declaration" | "abstract_class_declaration" => "class",
        _ => return None,
    };
    named(kind, node)
}
