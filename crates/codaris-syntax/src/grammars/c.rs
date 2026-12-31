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
fn define<'t>(node: Node<'t>, source: &str, above: &Above<'_, 't>) -> Found<'t> {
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
            let name = cpp_declarator_name(declarator()?)?;
            Some((kind, made_by_macro(node, name, source).unwrap_or(name)))
        }
        _ => None,
    }
}

/// `TEST_F(ShelfTest, Opens) {`: a macro makes the function, and the last thing it is given names it.
fn made_by_macro<'t>(node: Node<'t>, macro_name: Node<'t>, source: &str) -> Option<Node<'t>> {
    let fits = |b: &u8| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_';
    let word = &source.as_bytes()[macro_name.byte_range()];
    if node.child_by_field_name("type").is_some() || word.len() < 4 || !word.iter().all(fits) {
        return None;
    }
    let list = node
        .child_by_field_name("declarator")?
        .child_by_field_name("parameters")?;
    let mut cursor = list.walk();
    let given: Vec<Node> = list.named_children(&mut cursor).collect();
    let bare = |one: &Node| {
        let word = one.named_child(0).map(|n| n.kind());
        one.child_count() == 1 && word == Some("type_identifier")
    };
    if !given.iter().all(bare) {
        return None;
    }
    given.last()?.named_child(0)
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
