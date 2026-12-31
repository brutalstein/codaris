use super::{named, Above, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "php",
    // Templates mix markup and code; this one reads both.
    parser: |_| tree_sitter_php::LANGUAGE_PHP.into(),
    define,
    prepare: None,
};

fn define<'t>(node: Node<'t>, _: &str, above: &Above<'_, 't>) -> Found<'t> {
    let kind = match node.kind() {
        "function_definition" => "function",
        "method_declaration" => "method",
        "class_declaration" => "class",
        "interface_declaration" | "trait_declaration" | "enum_declaration" => "type",
        "const_element" => {
            // `const LIMIT = 5;` in a class or a file.
            let outer = above.kind(&["const_declaration"]);
            let top = matches!(
                outer,
                Some("declaration_list" | "program" | "enum_declaration_list")
            );
            let mut parts = node.walk();
            let name = node.named_children(&mut parts).find(|n| n.kind() == "name");
            return name.filter(|_| top).map(|name| ("constant", name));
        }
        _ => return None,
    };
    named(kind, node)
}
