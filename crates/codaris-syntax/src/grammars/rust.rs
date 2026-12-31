use super::{named, Above, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "rust",
    parser: |_| tree_sitter_rust::LANGUAGE.into(),
    define,
    prepare: None,
};

fn define<'t>(node: Node<'t>, _: &str, above: &Above<'_, 't>) -> Found<'t> {
    let kind = match node.kind() {
        "function_item" => match above.kind(&["declaration_list"]) {
            Some("impl_item" | "trait_item") => "method",
            _ => "function",
        },
        "function_signature_item" => "method",
        "struct_item" | "enum_item" | "union_item" | "trait_item" | "type_item" => "type",
        "mod_item" => "module",
        "macro_definition" => "macro",
        "const_item" | "static_item" => "constant",
        "impl_item" => {
            // `impl Trait for Type` is named by its implementing type.
            let target = node.child_by_field_name("type")?;
            let target = match target.kind() {
                "generic_type" => target.child_by_field_name("type")?,
                _ => target,
            };
            return Some(("impl", target));
        }
        _ => return None,
    };
    named(kind, node)
}
