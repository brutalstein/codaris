use super::{named, Above, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "python",
    parser: |_| tree_sitter_python::LANGUAGE.into(),
    define,
    prepare: None,
};

fn define<'t>(node: Node<'t>, _: &str, above: &Above<'_, 't>) -> Found<'t> {
    let kind = match node.kind() {
        "function_definition" => match above.kind(&["block", "decorated_definition"]) {
            Some("class_definition") => "method",
            _ => "function",
        },
        "class_definition" => "class",
        _ => return None,
    };
    named(kind, node)
}
