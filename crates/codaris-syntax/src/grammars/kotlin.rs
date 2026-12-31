use super::{named, Above, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "kotlin",
    parser: |_| tree_sitter_kotlin_ng::LANGUAGE.into(),
    define,
    prepare: Some(crate::plain_kotlin),
};

fn define<'t>(node: Node<'t>, _: &str, above: &Above<'_, 't>) -> Found<'t> {
    let kind = match node.kind() {
        "function_declaration" => match above.kind(&[]) {
            Some("class_body" | "enum_class_body") => "method",
            _ => "function",
        },
        "class_declaration" => {
            // `interface` and `enum` are words before the name, not nodes of their own.
            let mut parts = node.walk();
            let interface = node.children(&mut parts).any(|n| n.kind() == "interface");
            match interface {
                true => "type",
                false => "class",
            }
        }
        "object_declaration" => "class",
        "type_alias" => return Some(("type", node.child_by_field_name("type")?)),
        "property_declaration" => {
            // Those of a class or a file; a local is no definition.
            let around = above.kind(&[]);
            if !matches!(
                around,
                Some("class_body" | "source_file" | "enum_class_body")
            ) {
                return None;
            }
            let mut parts = node.walk();
            let declared = node.named_children(&mut parts);
            let declared = declared
                .into_iter()
                .find(|n| n.kind() == "variable_declaration")?;
            let mut parts = declared.walk();
            let name = declared.named_children(&mut parts);
            return name
                .into_iter()
                .find(|n| n.kind() == "identifier")
                .map(|name| ("property", name));
        }
        _ => return None,
    };
    named(kind, node)
}
