use super::{named, Above, Found, Grammar};
use tree_sitter::Node;

pub(super) const GRAMMAR: Grammar = Grammar {
    id: "ruby",
    parser: |_| tree_sitter_ruby::LANGUAGE.into(),
    define,
    prepare: None,
};

/// `Outer::Inner` is found by its last name.
fn last(node: Node<'_>) -> Node<'_> {
    match node.kind() {
        "scope_resolution" => node.child_by_field_name("name").unwrap_or(node),
        _ => node,
    }
}

fn define<'t>(node: Node<'t>, source: &str, above: &Above<'_, 't>) -> Found<'t> {
    let name = || node.child_by_field_name("name").map(last);
    match node.kind() {
        "method" => match above.kind(&["body_statement"]) {
            Some("class" | "module" | "singleton_class") => named("method", node),
            _ => named("function", node),
        },
        "singleton_method" => named("method", node),
        "class" => Some(("class", name()?)),
        "module" => Some(("module", name()?)),
        "assignment" => {
            let left = node.child_by_field_name("left")?;
            (left.kind() == "constant").then_some(("constant", left))
        }
        // `attr_accessor :name` writes methods, and so do these; their names are symbols.
        "simple_symbol" => {
            let mut around = above.nodes();
            let list = around.next().filter(|n| n.kind() == "argument_list")?;
            let call = around
                .next()
                .filter(|n| n.child_by_field_name("receiver").is_none())?;
            let maker = call.child_by_field_name("method")?;
            let makes = match source.get(maker.byte_range())? {
                "attr_accessor" | "attr_reader" | "attr_writer" => true,
                "define_method" | "alias_method" => list.named_child(0) == Some(node),
                _ => false,
            };
            makes.then_some(("method", node))
        }
        _ => None,
    }
}
