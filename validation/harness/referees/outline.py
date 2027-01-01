"""Functions and types of a source file, from a plain Tree-sitter parse: no code of any tool that is compared.

`Outline(path, text)` gives every function and type with its span, the span of its head (attributes and modifiers up to the body) and its name. The
comparison uses it to say which definition a line belongs to, for the referee and for each tool alike. Needs the tree-sitter packages of PyPI that LANGUAGES names."""
import functools
import importlib
import os
import re
from collections import namedtuple

Def = namedtuple("Def", "start head end name kind parent body")  # lines from 1; `parent` is the innermost type or function around it, as an index

C_LIKE = ("tree_sitter_cpp", "language", "function_definition", "class_specifier struct_specifier union_specifier enum_specifier")
JS = "function_declaration generator_function_declaration function_expression generator_function arrow_function method_definition"
TS = JS + " function_signature method_signature abstract_method_signature"
LANGUAGES = {
    ".rs": ("tree_sitter_rust", "language", "function_item function_signature_item", "struct_item enum_item union_item trait_item impl_item"),
    ".go": ("tree_sitter_go", "language", "function_declaration method_declaration method_elem", "type_spec"),
    ".java": ("tree_sitter_java", "language", "method_declaration constructor_declaration compact_constructor_declaration annotation_type_element_declaration",
              "class_declaration interface_declaration enum_declaration record_declaration annotation_type_declaration"),
    ".kt": ("tree_sitter_kotlin", "language", "function_declaration secondary_constructor getter setter", "class_declaration object_declaration companion_object"),
    ".cs": ("tree_sitter_c_sharp", "language", "method_declaration constructor_declaration destructor_declaration operator_declaration conversion_operator_declaration "
            "local_function_statement accessor_declaration arrow_expression_clause", "class_declaration interface_declaration struct_declaration record_declaration enum_declaration delegate_declaration"),
    ".php": ("tree_sitter_php", "language_php", "function_definition method_declaration", "class_declaration interface_declaration trait_declaration enum_declaration"),
    ".rb": ("tree_sitter_ruby", "language", "method singleton_method", "class module singleton_class"),
    ".py": ("tree_sitter_python", "language", "function_definition", "class_definition"),
    ".js": ("tree_sitter_javascript", "language", JS, "class_declaration class"),
    ".ts": ("tree_sitter_typescript", "language_typescript", TS, "class_declaration class abstract_class_declaration interface_declaration type_alias_declaration enum_declaration"),
    ".tsx": ("tree_sitter_typescript", "language_tsx", TS, "class_declaration class abstract_class_declaration interface_declaration type_alias_declaration enum_declaration"),
}
SAME = {".kts": ".kt", ".pyi": ".py", ".mjs": ".js", ".cjs": ".js", ".jsx": ".js", ".mts": ".ts", ".cts": ".ts", ".rake": ".rb", ".gemspec": ".rb"}
C_FILES = {".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".hh", ".hxx", ".ipp", ".inl", ".inc"}
UNNAMED = {"arrow_expression_clause", "accessor_declaration", "getter", "setter", "arrow_function", "function_expression", "generator_function"}


def ending(path):
    ext = os.path.splitext(path)[1].lower()
    return "C" if ext in C_FILES else SAME.get(ext, ext)


@functools.lru_cache(None)
def grammar(ext):
    import tree_sitter
    module, entry, functions, types = C_LIKE if ext == "C" else LANGUAGES[ext]
    language = tree_sitter.Language(getattr(importlib.import_module(module), entry)())
    functions, types = functions.split(), types.split()
    query = tree_sitter.Query(language, " ".join(f"({k}) @f" for k in functions) + " ".join(f" ({k}) @t" for k in types))
    return tree_sitter.Parser(language), tree_sitter.QueryCursor(query)


def bare(name):
    """`r#async`, `` `is` ``, `ns::Type<T>::name` and `Type.name` are the same function as the last word of them."""
    name = name.strip().replace("`", "").removeprefix("r#")
    if name.startswith("operator") or " operator" in name or "::operator" in name:
        return re.sub(r"\s+", "", "operator" + name.split("operator", 1)[1])
    name = re.sub(r"<.*", "", name) if not name.startswith("<") and re.match(r"[\w:.$~#]+<", name) else name
    return re.split(r"::|\.|#", name)[-1].strip() or name


def named(node, ext):
    found = node.child_by_field_name("name") or node.child_by_field_name("type" if node.type == "impl_item" else "name")
    if ext == "C" and node.type == "function_definition":
        found = node.child_by_field_name("declarator")
        while found is not None and found.child_by_field_name("declarator") is not None:
            found = found.child_by_field_name("declarator")
        if found is not None and found.type in ("reference_declarator", "parenthesized_declarator", "pointer_declarator"):
            inner = [c for c in found.named_children]
            found = inner[-1] if inner else found
            while found.child_by_field_name("declarator") is not None:
                found = found.child_by_field_name("declarator")
    if node.type == "accessor_declaration":  # `set { … }` has no name of its own but that of its property, by which every tool reports it
        found = None
    if found is None and node.type in UNNAMED:
        above = node.parent
        for _ in range(3):  # const f = (…) => …; { f: function () … }; a.b = …; class { f = () => … }; property { get … }
            if above is None:
                break
            for field in ("name", "key", "left", "property"):
                found = above.child_by_field_name(field)
                if found is not None and not (found.start_byte <= node.start_byte < found.end_byte):
                    return bare(found.text.decode("utf-8", "replace").strip("'\"")), above
            if above.type not in ("parenthesized_expression", "as_expression", "satisfies_expression", "accessor_list", "property_declaration", "indexer_declaration"):
                break
            above = above.parent
        return "", node
    if found is None:
        if node.type in ("secondary_constructor", "constructor_declaration"):
            return "constructor", node
        if ext == ".kt":
            found = next((c for c in node.named_children if c.type in ("simple_identifier", "type_identifier", "identifier")), None)
        if node.type == "conversion_operator_declaration" or node.type == "operator_declaration":
            return "operator", node
    return (bare(found.text.decode("utf-8", "replace")) if found is not None else ""), node


class Outline:
    def __init__(self, path, data):
        self.defs, self.at = [], {}
        ext = ending(path)
        if ext != "C" and ext not in LANGUAGES:
            return
        parser, cursor = grammar(ext)
        caught = cursor.captures(parser.parse(data).root_node)
        nodes = sorted([(n.start_byte, -n.end_byte, "function", n) for n in caught.get("f", ())] + [(n.start_byte, -n.end_byte, "type", n) for n in caught.get("t", ())], key=lambda x: x[:2])
        around = []
        for start, end, kind, node in nodes:
            while around and around[-1][0] > end:  # ends before this one does
                around.pop()
            name, whole = named(node, ext)
            above = node.parent
            if above is not None and above.type in ("decorated_definition", "template_declaration", "export_statement"):
                whole = above
            body = node.child_by_field_name("body") or next((c for c in node.children if c.type in ("function_body", "class_body", "enum_class_body", "body_statement", "declaration_list", "block")), None)
            first = min(whole.start_point[0], node.start_point[0]) + 1
            head = (body.start_point[0] if body is not None else node.end_point[0]) + 1
            self.defs.append(Def(first, max(head, first), node.end_point[0] + 1, name, kind, around[-1][1] if around else None, body is not None))
            around.append((end, len(self.defs) - 1))
        for i, d in enumerate(self.defs):
            for line in range(d.start, d.head + 1):
                self.at.setdefault(line, []).append(i)

    def function_at(self, line):
        """Whether the line is inside a function, its head included."""
        return any(d.kind == "function" and d.start <= line <= d.end for d in self.defs)
