//! C and C++.

use super::{named, Above, Found, Grammar};
use crate::undress::plain_c;
use tree_sitter::Node;

pub(super) const PLAIN: Grammar = Grammar {
    id: "c",
    parser: |_| tree_sitter_c::LANGUAGE.into(),
    define: |node, source, above| match node.kind() {
        "struct_specifier" | "union_specifier" | "enum_specifier"
            if node.child_by_field_name("body").is_some() =>
        {
            named("type", node)
        }
        _ => define(node, source, above),
    },
    prepare: Some(plain_c),
};

/// `.h` is read as C++ too, and most of them hold C.
pub(super) const PLUS: Grammar = Grammar {
    id: "cpp",
    parser: |_| tree_sitter_cpp::LANGUAGE.into(),
    define: |node, source, above| match node.kind() {
        // Method declarations inside class bodies, common in headers.
        "field_declaration" | "declaration" if in_class(above) => {
            let declarator = node.child_by_field_name("declarator")?;
            if !is_cpp_function_declarator(declarator) {
                return None;
            }
            cpp_declarator_name(declarator).map(|name| ("method", name))
        }
        "class_specifier" | "struct_specifier" | "union_specifier"
            if node.child_by_field_name("body").is_some() =>
        {
            named("class", node)
        }
        "enum_specifier" if node.child_by_field_name("body").is_some() => named("type", node),
        "namespace_definition" => named("module", node),
        _ => define(node, source, above),
    },
    prepare: Some(plain_c),
};

fn in_class(above: &Above<'_, '_>) -> bool {
    above.kind(&["template_declaration"]) == Some("field_declaration_list")
}

/// What both languages define alike.
fn define<'t>(node: Node<'t>, _: &str, above: &Above<'_, 't>) -> Found<'t> {
    let declarator = || node.child_by_field_name("declarator");
    match node.kind() {
        // A macro that takes arguments is called like a function, and looked for like one.
        "preproc_function_def" => named("macro", node),
        "type_definition" => Some(("type", cpp_declarator_name(declarator()?)?)),
        "function_definition" => {
            let kind = if in_class(above) {
                "method"
            } else {
                "function"
            };
            Some((kind, cpp_declarator_name(declarator()?)?))
        }
        _ => None,
    }
}

/// Not recursive: a file may nest declarators deeper than the stack allows.
fn cpp_declarator_name<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        if matches!(
            node.kind(),
            "identifier"
                | "type_identifier"
                | "field_identifier"
                | "operator_name"
                | "destructor_name"
        ) {
            return Some(node);
        }
        if let Some(child) = node
            .child_by_field_name("declarator")
            .or_else(|| node.child_by_field_name("name"))
        {
            pending.push(child);
            continue;
        }
        let mut cursor = node.walk();
        let children = node.named_children(&mut cursor);
        pending.extend(children.filter(|child| !child.kind().contains("parameter")));
    }
    None
}

/// True when a C++ declarator (through pointer/reference wrappers) declares a function.
fn is_cpp_function_declarator(mut node: Node<'_>) -> bool {
    loop {
        match node.kind() {
            "function_declarator" => return true,
            "pointer_declarator" | "reference_declarator" => {
                match node.child_by_field_name("declarator") {
                    Some(inner) => node = inner,
                    None => return false,
                }
            }
            _ => return false,
        }
    }
}
