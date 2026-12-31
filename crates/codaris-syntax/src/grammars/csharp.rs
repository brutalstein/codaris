use super::{named, Above, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "csharp",
    parser: |_| tree_sitter_c_sharp::LANGUAGE.into(),
    define,
    prepare: None,
};

fn define<'t>(node: Node<'t>, _: &str, _: &Above<'_, 't>) -> Found<'t> {
    let kind = match node.kind() {
        "class_declaration" | "record_declaration" => "class",
        "struct_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "delegate_declaration" => "type",
        "namespace_declaration" | "file_scoped_namespace_declaration" => "module",
        "method_declaration" | "constructor_declaration" | "destructor_declaration" => "method",
        "local_function_statement" => "function",
        "property_declaration" => "property",
        _ => return None,
    };
    named(kind, node)
}
