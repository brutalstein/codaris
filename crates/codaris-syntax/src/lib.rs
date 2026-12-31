//! Bounded, on-demand AST definition extraction.
//! This is structural discovery, NOT a precise LSP reference/call graph.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![warn(clippy::all)]

use codaris_core::{
    is_cloud_only, is_disallowed_project_path, is_sensitive_filename, MAX_SOURCE_BYTES,
    MAX_TEXT_BYTES,
};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path};
use tree_sitter::Parser;

mod grammars;
mod parsing;
mod plain_kotlin;
mod rust_receivers;
mod undress;

use grammars::Chosen;
pub use parsing::parse;
pub use plain_kotlin::plain_kotlin;
pub use rust_receivers::{receiver_hints as rust_receiver_hints, ReceiverHint};
pub use undress::plain_c;

const MAX_SYMBOLS: usize = 8192;

#[derive(Clone, Debug, Serialize)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    /// 1-based source line of this definition.
    pub start_line: usize,
    /// Inclusive, 1-based end line.
    pub end_line: usize,
}

#[derive(Debug, Serialize)]
pub struct Analysis {
    pub language: &'static str,
    pub has_syntax_errors: bool,
    pub symbols: Vec<Symbol>,
    /// Parsing is best-effort; name resolution and references require LSP/SCIP.
    pub capability: &'static str,
    pub truncated: bool,
}

/// Inspect exactly one explicitly requested file, rather than walking the repo.
/// Paths must be relative to the canonical workspace, with no traversals.
pub fn inspect_file(project: &Path, relative: &Path) -> io::Result<Option<Analysis>> {
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a normal project-relative file path",
        ));
    }
    let root = project.canonicalize()?;
    let candidate = root.join(relative);
    if is_sensitive_filename(&candidate) || is_disallowed_project_path(relative) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "excluded directory, credential, or private-key files are not eligible",
        ));
    }
    let meta = fs::symlink_metadata(&candidate)?;
    if is_cloud_only(&meta) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cloud-only placeholder is not stored locally",
        ));
    }
    if !meta.file_type().is_file() || meta.len() > MAX_SOURCE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not an eligible source file, or larger than the source budget",
        ));
    }
    if !candidate.canonicalize()?.starts_with(&root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file escapes the workspace",
        ));
    }
    // Unknown extensions are not parsed or sent to an external service.
    if !supports_path(&candidate) {
        return Ok(None);
    }
    let bytes = fs::read(&candidate)?;
    if bytes.len() as u64 > MAX_SOURCE_BYTES || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized or binary source file",
        ));
    }
    let source = std::str::from_utf8(&bytes).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("source is not UTF-8: {err}"),
        )
    })?;
    analyze(&candidate, source).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

/// Reusable per-thread Tree-sitter analyzer that keeps its parsers instead of
/// allocating and configuring a fresh one for each file.
#[derive(Default)]
pub struct Analyzer {
    /// By extension: `.ts` and `.tsx` are one language with two grammars.
    parsers: HashMap<String, Parser>,
}

impl Analyzer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn analyze(&mut self, path: &Path, source: &str) -> Result<Option<Analysis>, String> {
        let Some(chosen) = Chosen::of(path) else {
            return Ok(None);
        };
        if source.len() as u64 > MAX_SOURCE_BYTES || source.as_bytes().contains(&0) {
            return Err("source exceeds size limit or contains binary data".into());
        }
        let parser = match self.parsers.entry(chosen.end.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let mut parser = Parser::new();
                parser
                    .set_language(&chosen.parser())
                    .map_err(|err| format!("incompatible grammar: {err}"))?;
                slot.insert(parser)
            }
        };
        analyze_with_parser(parser, &chosen, source).map(Some)
    }
}

/// A source-only analyzer, useful for deterministic tests and later index updates.
pub fn analyze(path: &Path, source: &str) -> Result<Option<Analysis>, String> {
    Analyzer::new().analyze(path, source)
}

/// The tree as the grammar sees a source, one node a line with the lines it spans: to look into what is not read.
#[must_use]
pub fn syntax_tree(path: &Path, source: &str) -> Option<String> {
    let chosen = Chosen::of(path)?;
    let mut parser = Parser::new();
    parser.set_language(&chosen.parser()).ok()?;
    let seen = chosen
        .grammar
        .prepare
        .map_or(source.into(), |plain| plain(source));
    let tree = parse(&mut parser, &seen)?;
    let mut out = String::new();
    let mut stack = vec![(tree.root_node(), 0, None)];
    while let Some((node, depth, field)) = stack.pop() {
        let (from, to) = (node.start_position().row + 1, node.end_position().row + 1);
        let field = field.map_or(String::new(), |f: &str| format!("{f}: "));
        let text = match node.named_child_count() {
            0 => source.get(node.byte_range()).unwrap_or_default(),
            _ => "",
        };
        let wrong = if node.is_missing() { " MISSING" } else { "" };
        out += &format!(
            "{}{field}{} {from}-{to}{wrong} {text}\n",
            "  ".repeat(depth),
            node.kind()
        );
        let count = node.child_count();
        for nth in (0..count).rev() {
            if let Some(child) = node.child(nth).filter(|c| c.is_named() || c.is_error()) {
                stack.push((child, depth + 1, node.field_name_for_child(nth as u32)));
            }
        }
    }
    Some(out)
}

fn analyze_with_parser(
    parser: &mut Parser,
    chosen: &Chosen,
    source: &str,
) -> Result<Analysis, String> {
    // Names and lines are read from the source itself: only what the grammar sees has blanks in it.
    let seen = match chosen.grammar.prepare {
        Some(prepare) => prepare(source),
        None => source.into(),
    };
    let Some(tree) = parse(parser, &seen) else {
        // Its text is still found.
        return Ok(Analysis {
            language: chosen.language.name,
            has_syntax_errors: true,
            symbols: Vec::new(),
            capability: "syntax-definitions-only",
            truncated: true,
        });
    };
    let mut symbols = Vec::new();
    let mut around = Vec::new();
    let mut pending = vec![(tree.root_node(), usize::MAX)];
    while let Some((node, at)) = pending.pop() {
        let above = grammars::Above {
            around: &around,
            at,
        };
        if let Some((kind, name_node)) = (chosen.grammar.define)(node, source, &above) {
            if let Ok(name) = name_node.utf8_text(source.as_bytes()) {
                // Ruby names methods with symbols: `:name`.
                let name = name.trim_start_matches(':');
                if !name.is_empty() && name.len() <= 256 {
                    let start_line = node.start_position().row + 1;
                    let end = node.end_position();
                    let end_line = if end.column == 0 && end.row + 1 > start_line {
                        end.row
                    } else {
                        end.row + 1
                    };
                    symbols.push(Symbol {
                        name: name.to_owned(),
                        kind,
                        start_line,
                        end_line,
                    });
                    if symbols.len() >= MAX_SYMBOLS {
                        return Ok(Analysis {
                            language: chosen.language.name,
                            has_syntax_errors: tree.root_node().has_error(),
                            symbols,
                            capability: "syntax-definitions-only",
                            truncated: true,
                        });
                    }
                }
            }
        }
        let mut cursor = node.walk();
        let children = node.named_children(&mut cursor).collect::<Vec<_>>();
        if !children.is_empty() {
            around.push((node, at));
            let at = around.len() - 1;
            pending.extend(children.into_iter().rev().map(|child| (child, at)));
        }
    }
    Ok(Analysis {
        language: chosen.language.name,
        has_syntax_errors: tree.root_node().has_error(),
        symbols,
        capability: "syntax-definitions-only",
        truncated: false,
    })
}

/// Expose the language capability gate without running an AST parser.
#[must_use]
pub fn supports_path(path: &Path) -> bool {
    Chosen::of(path).is_some()
}

/// How large a file may be to be indexed: source code more than other text.
#[must_use]
pub fn size_limit(path: &Path) -> u64 {
    match supports_path(path) {
        true => MAX_SOURCE_BYTES,
        false => MAX_TEXT_BYTES,
    }
}

/// Large code that no one wrote by hand: packed onto a few lines, or bundled for a browser.
#[must_use]
pub fn is_packed(source: &[u8]) -> bool {
    let size = source.len() as u64;
    if size <= MAX_TEXT_BYTES {
        return false;
    }
    let lines = source.iter().filter(|b| **b == b'\n').count() as u64 + 1;
    size / lines > 200
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rust_definitions_and_line_ranges() {
        let result = analyze(
            Path::new("lib.rs"),
            "struct Engine;\nfn search() {\n  println!(\"ok\");\n}\n",
        )
        .expect("parse")
        .expect("rust");
        assert_eq!(result.language, "Rust");
        assert_eq!(result.symbols.len(), 2);
        assert_eq!(result.symbols[0].name, "Engine");
        assert_eq!(result.symbols[1].name, "search");
        assert_eq!(result.symbols[1].start_line, 2);
        assert_eq!(result.symbols[1].end_line, 4);
        assert!(!result.has_syntax_errors);
    }

    #[test]
    fn python_class_and_method() {
        let result = analyze(
            Path::new("app.py"),
            "class Service:\n    def connect(self):\n        pass\n",
        )
        .expect("parse")
        .expect("python");
        assert_eq!(result.symbols.len(), 2);
        assert_eq!(result.symbols[0].name, "Service");
        assert_eq!(result.symbols[1].name, "connect");
    }

    #[test]
    fn typescript_interface_and_function() {
        let result = analyze(
            Path::new("app.ts"),
            "interface User { id: string }\nfunction connect(): void {}\n",
        )
        .expect("parse")
        .expect("ts");
        assert_eq!(result.symbols.len(), 2);
        assert_eq!(result.symbols[0].name, "User");
        assert_eq!(result.symbols[1].name, "connect");
    }

    fn outline(path: &str, source: &str) -> Vec<(&'static str, String)> {
        let analysis = analyze(Path::new(path), source)
            .expect("parse")
            .expect("language");
        assert!(!analysis.has_syntax_errors, "{path}");
        let all = analysis.symbols.into_iter();
        all.map(|s| (s.kind, s.name)).collect()
    }

    fn list(all: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        all.iter()
            .map(|(kind, name)| (*kind, (*name).to_owned()))
            .collect()
    }

    #[test]
    fn php_classes_traits_enums_functions_and_constants() {
        let source = "<?php\nnamespace App;\nconst LIMIT = 5;\nfunction boot() { $local = 1; }\n\
            interface Store { public function get(string $key): ?string; }\n\
            trait Logs { private function log() {} }\n\
            enum Suit: string { case Hearts = 'H'; public function label() {} }\n\
            final class Cache implements Store {\n  use Logs;\n  const TTL = 60;\n  public function get(string $key): ?string { return null; }\n}\n";
        let expected = [
            ("constant", "LIMIT"),
            ("function", "boot"),
            ("type", "Store"),
            ("method", "get"),
            ("type", "Logs"),
            ("method", "log"),
            ("type", "Suit"),
            ("method", "label"),
            ("class", "Cache"),
            ("constant", "TTL"),
            ("method", "get"),
        ];
        assert_eq!(outline("Cache.php", source), list(&expected));
        // A template: markup around the code.
        assert_eq!(
            outline(
                "page.php",
                "<h1>Hi</h1>\n<?php function title() {} ?>\n<p>x</p>\n"
            ),
            list(&[("function", "title")])
        );
    }

    #[test]
    fn kotlin_classes_objects_extensions_and_properties() {
        let source = "package app\n\nval limit = 5\ntypealias Names = List<String>\n\
            fun String.shout(): String { val local = 1; return uppercase() }\n\
            interface Store { fun get(key: String): String? }\n\
            enum class Suit { HEARTS; fun label() = name }\n\
            data class Order(val id: Int) {\n  val total by lazy { 1 }\n  companion object { fun of() = Order(1) }\n}\n\
            object Registry { fun add() {} }\n";
        let expected = [
            ("property", "limit"),
            ("type", "Names"),
            ("function", "shout"),
            ("type", "Store"),
            ("method", "get"),
            ("class", "Suit"),
            ("method", "label"),
            ("class", "Order"),
            ("property", "total"),
            ("method", "of"),
            ("class", "Registry"),
            ("method", "add"),
        ];
        assert_eq!(outline("Order.kt", source), list(&expected));
    }

    #[test]
    fn ruby_modules_classes_methods_and_the_ones_written_by_symbols() {
        let source = "module Shop\n  LIMIT = 5\n  class Shop::Order < Base\n    attr_reader :id, :total\n    \
            def initialize(id); @id = id; end\n    def self.find(id) = new(id)\n    class << self\n      def all; end\n    end\n    \
            define_method(:label) { :other }\n    alias_method :name, :label\n    puts :nothing\n  end\nend\ndef helper; end\n";
        let expected = [
            ("module", "Shop"),
            ("constant", "LIMIT"),
            ("class", "Order"),
            ("method", "id"),
            ("method", "total"),
            ("method", "initialize"),
            ("method", "find"),
            ("method", "all"),
            ("method", "label"),
            ("method", "name"),
            ("function", "helper"),
        ];
        assert_eq!(outline("order.rb", source), list(&expected));
    }

    #[test]
    fn cpp_class_and_free_function() {
        let result = analyze(
            Path::new("app.cpp"),
            "class Driver {};\nint connect(int code) { return code; }\n",
        )
        .expect("parse")
        .expect("cpp");
        assert!(result.symbols.iter().any(|symbol| symbol.name == "Driver"));
        assert!(result.symbols.iter().any(|symbol| symbol.name == "connect"));
    }

    #[test]
    fn javascript_arrow_function_is_a_named_definition_not_a_constant() {
        let analysis = analyze(
            Path::new("app.ts"),
            "const execute = (x: number) => x + 1;\nconst setting = 10;\n",
        )
        .expect("parse")
        .expect("typescript");
        assert!(analysis
            .symbols
            .iter()
            .any(|s| s.name == "execute" && s.kind == "function"));
        assert!(!analysis.symbols.iter().any(|s| s.name == "setting"));
    }

    #[test]
    fn cpp_header_is_supported_for_definition_lookup() {
        let analysis = analyze(Path::new("engine.h"), "class Engine {};\n")
            .expect("parse")
            .expect("C++ header");
        assert!(analysis.symbols.iter().any(|s| s.name == "Engine"));
    }

    fn names(analysis: &Analysis) -> Vec<(&str, &str)> {
        analysis
            .symbols
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.kind))
            .collect()
    }

    #[test]
    fn go_types_receivers_and_interface_signatures() {
        let analysis = analyze(Path::new("store.go"),
            "package store\ntype Store[T any] struct {}\ntype Reader interface { Read() int }\ntype Alias = int\nfunc Open[T any](v T) T { return v }\nfunc (s *Store[T]) Read() int { return 1 }\n")
            .expect("parse").expect("Go grammar");
        assert_eq!(analysis.language, "Go");
        assert!(!analysis.has_syntax_errors);
        for expected in [
            ("Store", "type"),
            ("Reader", "type"),
            ("Alias", "type"),
            ("Open", "function"),
            ("Read", "method"),
        ] {
            assert!(
                names(&analysis).contains(&expected),
                "{expected:?}: {:?}",
                names(&analysis)
            );
        }
        assert_eq!(
            analysis.symbols.iter().filter(|s| s.name == "Read").count(),
            2
        );
        assert_eq!(
            analysis
                .symbols
                .iter()
                .find(|s| s.name == "Open")
                .expect("function")
                .start_line,
            5
        );
    }

    #[test]
    fn java_records_annotations_constructors_and_methods() {
        let analysis = analyze(Path::new("Store.JAVA"),
            "package demo;\n@interface Marker {}\ninterface Reader { int read(); }\nrecord Item(int id) {}\nclass Store implements Reader {\n  Store() {}\n  public int read() { return 1; }\n}\n")
            .expect("parse").expect("Java grammar");
        assert_eq!(analysis.language, "Java");
        assert!(!analysis.has_syntax_errors);
        for expected in [
            ("Marker", "type"),
            ("Reader", "type"),
            ("Item", "class"),
            ("Store", "class"),
            ("Store", "method"),
            ("read", "method"),
        ] {
            assert!(
                names(&analysis).contains(&expected),
                "{expected:?}: {:?}",
                names(&analysis)
            );
        }
        let method = analysis
            .symbols
            .iter()
            .find(|s| s.name == "read" && s.start_line == 7)
            .expect("method");
        assert_eq!(method.end_line, 7);
    }

    #[test]
    fn csharp_records_properties_delegates_and_expression_methods() {
        let analysis = analyze(Path::new("Store.cs"),
            "namespace Demo;\npublic delegate int ReadDelegate();\npublic record Item(int Id);\npublic interface IReader { int Read(); }\npublic class Store : IReader {\n  public Store() {}\n  public int Count { get; set; }\n  public int Read() => Count;\n}\n")
            .expect("parse").expect("C# grammar");
        assert_eq!(analysis.language, "C#");
        assert!(!analysis.has_syntax_errors);
        for expected in [
            ("Demo", "module"),
            ("ReadDelegate", "type"),
            ("Item", "class"),
            ("IReader", "type"),
            ("Store", "class"),
            ("Store", "method"),
            ("Count", "property"),
            ("Read", "method"),
        ] {
            assert!(
                names(&analysis).contains(&expected),
                "{expected:?}: {:?}",
                names(&analysis)
            );
        }
    }

    #[test]
    fn c_definitions_skip_forward_declarations_and_function_pointer_variables() {
        let analysis = analyze(Path::new("engine.c"),
            "struct Engine;\nstruct Engine { int count; };\nenum Mode { ON, OFF };\ntypedef int (*Callback)(int);\nint (*callback)(int);\nint open_engine(int value) { return value; }\nconst char *name(void) { return \"engine\"; }\n")
            .expect("parse").expect("C grammar");
        assert_eq!(analysis.language, "C");
        assert!(!analysis.has_syntax_errors);
        assert_eq!(
            names(&analysis),
            vec![
                ("Engine", "type"),
                ("Mode", "type"),
                ("Callback", "type"),
                ("open_engine", "function"),
                ("name", "function")
            ]
        );
    }

    #[test]
    fn new_grammars_do_not_index_declarations_in_comments_or_strings() {
        for (path, source) in [
            ("main.go", "package main\n// func Ghost() {}\nvar text = `func Ghost() {}`\nfunc Actual() {}\n"),
            ("Main.java", "// class Ghost {}\nclass Actual { String text = \"class Ghost {}\"; }\n"),
            ("Main.cs", "// class Ghost {}\nclass Actual { string text = \"class Ghost {}\"; }\n"),
            ("main.c", "// int Ghost() {}\nchar *text = \"int Ghost() {}\";\nint Actual(void) { return 1; }\n"),
        ] {
            let analysis = analyze(Path::new(path), source).expect("parse").expect("grammar");
            assert!(!analysis.has_syntax_errors,"{path}");
            assert!(analysis.symbols.iter().any(|s|s.name=="Actual"),"{path}");
            assert!(!analysis.symbols.iter().any(|s|s.name=="Ghost"),"{path}");
        }
    }

    #[test]
    fn new_grammars_keep_large_definition_sets_bounded() {
        for (path, prefix, suffix) in [
            ("many.go", "package main\n", ""),
            ("Many.java", "class Many {\n", "}\n"),
            ("Many.cs", "class Many {\n", "}\n"),
            ("many.c", "", ""),
        ] {
            let mut source = String::from(prefix);
            for index in 0..MAX_SYMBOLS + 1 {
                if path.ends_with(".go") {
                    source.push_str(&format!("func f{index}() {{}}\n"));
                } else {
                    source.push_str(&format!("void f{index}() {{}}\n"));
                }
            }
            source.push_str(suffix);
            let analysis = analyze(Path::new(path), &source)
                .expect("parse")
                .expect("grammar");
            assert!(!analysis.has_syntax_errors, "{path}");
            assert_eq!(analysis.symbols.len(), MAX_SYMBOLS, "{path}");
            assert!(analysis.truncated, "{path}");
        }
    }

    #[test]
    fn cpp_forward_declarations_and_elaborated_types_are_not_definitions() {
        let analysis = analyze(
            Path::new("io.cpp"),
            "class Widget;\nstruct Options;\nint size(const char* p) { struct stat st; return 0; }\n",
        )
        .expect("parse")
        .expect("cpp");
        assert_eq!(names(&analysis), vec![("size", "function")]);
    }

    #[test]
    fn cpp_namespaces_enums_and_declared_methods_are_indexed() {
        let analysis = analyze(
            Path::new("engine.hpp"),
            "namespace net {\nenum class Mode { A };\nclass Socket {\n public:\n  void open(int port);\n  template <typename T> T read();\n};\n}\n",
        )
        .expect("parse")
        .expect("cpp");
        let found = names(&analysis);
        for expected in [
            ("net", "module"),
            ("Mode", "type"),
            ("Socket", "class"),
            ("open", "method"),
            ("read", "method"),
        ] {
            assert!(
                found.contains(&expected),
                "{expected:?} missing in {found:?}"
            );
        }
    }

    #[test]
    fn rust_macros_constants_impls_and_trait_signatures_are_indexed() {
        let analysis = analyze(
            Path::new("lib.rs"),
            "macro_rules! ensure { () => {} }\nconst LIMIT: usize = 1;\nstatic NAME: &str = \"x\";\ntrait Store { fn get(&self) -> u8; }\nstruct Disk;\nimpl Store for Disk { fn get(&self) -> u8 { 0 } }\nunion Bits { a: u8 }\n",
        )
        .expect("parse")
        .expect("rust");
        let found = names(&analysis);
        for expected in [
            ("ensure", "macro"),
            ("LIMIT", "constant"),
            ("NAME", "constant"),
            ("Store", "type"),
            ("get", "method"),
            ("Disk", "type"),
            ("Bits", "type"),
        ] {
            assert!(
                found.contains(&expected),
                "{expected:?} missing in {found:?}"
            );
        }
        assert!(
            found
                .iter()
                .any(|(name, kind)| *kind == "impl" && *name == "Disk"),
            "impl block missing in {found:?}"
        );
    }

    #[test]
    fn python_methods_are_distinguished_from_module_functions() {
        let analysis = analyze(
            Path::new("app.py"),
            "def top():\n    pass\nclass Service:\n    @staticmethod\n    def build():\n        pass\n",
        )
        .expect("parse")
        .expect("python");
        let found = names(&analysis);
        assert!(found.contains(&("top", "function")));
        assert!(found.contains(&("build", "method")));
    }

    #[test]
    fn javascript_jsx_parses_without_syntax_errors() {
        let analysis = analyze(
            Path::new("view.js"),
            "export function View() { return <div className=\"x\">hi</div>; }\n",
        )
        .expect("parse")
        .expect("javascript");
        assert!(!analysis.has_syntax_errors);
        assert_eq!(names(&analysis), vec![("View", "function")]);
    }

    #[test]
    fn functions_assigned_to_a_property_are_definitions() {
        let source = "exports.parse = function (text) {\n  return text;\n};\n\
            Router.prototype.find = function find(path) { return path; };\n\
            module.exports = {\n  run: function () {\n    return 1;\n  },\n  size: 3,\n  key: () => 1,\n};\n\
            total = count(3);\n";
        let found = analyze(Path::new("lib/router.js"), source)
            .expect("analysis")
            .expect("supported");
        let found: Vec<_> = found
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind, s.start_line, s.end_line))
            .collect();
        assert_eq!(
            found,
            [
                ("parse", "method", 1, 3),
                ("find", "method", 4, 4),
                ("run", "method", 6, 8)
            ]
        );
    }

    #[test]
    fn typescript_class_fields_with_arrow_functions_are_methods() {
        let analysis = analyze(
            Path::new("store.ts"),
            "export class Store {\n  load = async () => 1;\n  count = 0;\n}\n",
        )
        .expect("parse")
        .expect("ts");
        let found = names(&analysis);
        assert!(found.contains(&("load", "method")), "{found:?}");
        assert!(!found.iter().any(|(name, _)| *name == "count"));
    }

    #[test]
    fn c_macros_neither_hide_nor_escape_the_outline() {
        let header = "#define KIT_API\n#define TWICE(x) \\\n  ((x) * 2)\nnamespace kit {\nclass KIT_API Box {\npublic:\n  FAST Box(int n);\n  NODISCARD int depth() const;\n  WARNINGS_POP()\n};\ntypedef struct { int a; } pair;\n}\n";
        let result = analyze(Path::new("kit.h"), header)
            .expect("parse")
            .expect("c++");
        let found: Vec<(&str, &str, usize)> = result
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind, s.start_line))
            .collect();
        assert_eq!(
            found,
            [
                ("TWICE", "macro", 2),
                ("kit", "module", 4),
                ("Box", "class", 5),
                ("Box", "method", 7),
                ("depth", "method", 8),
                ("pair", "type", 11),
            ]
        );
    }

    #[test]
    fn long_source_is_read_and_long_data_is_not() {
        assert_eq!(size_limit(Path::new("httplib.h")), MAX_SOURCE_BYTES);
        assert_eq!(size_limit(Path::new("Cargo.lock")), MAX_TEXT_BYTES);
        let line = "int one(int two);\n";
        let long = line.repeat(MAX_TEXT_BYTES as usize / line.len() + 2);
        assert!(!is_packed(long.as_bytes()));
        assert!(is_packed(long.replace('\n', " ").as_bytes()));
        assert!(!is_packed("x".repeat(9_000).as_bytes()));
    }

    #[test]
    fn unsupported_extension_and_size_limit() {
        assert!(analyze(Path::new("README.md"), "# hi")
            .expect("unsupported")
            .is_none());
        assert!(analyze(
            Path::new("main.rs"),
            &"x".repeat(MAX_SOURCE_BYTES as usize + 1)
        )
        .is_err());
    }

    #[test]
    fn deeply_nested_declarators_do_not_exhaust_the_stack() {
        let nested = |open: &str, close: &str| {
            let depth = 50_000;
            format!("int {}f{}(){{}}\n", open.repeat(depth), close.repeat(depth))
        };
        for source in [nested("*", ""), nested("(", ")")] {
            for file in ["a.c", "a.cpp"] {
                let source = format!("{source}void plain() {{}}\n");
                assert!(analyze(Path::new(file), &source).expect("parser").is_some());
            }
        }
        let parsed = analyze(Path::new("a.c"), "int *(*(f))(int a) { return 0; }")
            .expect("parser")
            .expect("C");
        assert_eq!(parsed.symbols[0].name, "f");
    }

    #[test]
    fn file_access_rejects_traversal_and_secrets() {
        let workspace = tempdir().expect("workspace");
        assert!(inspect_file(workspace.path(), Path::new("../outside.rs")).is_err());
        std::fs::write(workspace.path().join(".env"), "secret").expect("write");
        assert!(inspect_file(workspace.path(), Path::new(".env")).is_err());
        std::fs::write(workspace.path().join("app.rs"), "fn start() {}").expect("write");
        let result = inspect_file(workspace.path(), Path::new("app.rs"))
            .expect("inspect")
            .expect("rust");
        assert_eq!(result.symbols[0].name, "start");
    }

    #[test]
    fn parser_reports_syntax_errors_without_claiming_type_resolution() {
        let parsed = analyze(Path::new("bad.py"), "def broken(:\n    pass\n")
            .expect("parser")
            .expect("python");
        assert!(parsed.has_syntax_errors);
        assert_eq!(parsed.capability, "syntax-definitions-only");
    }
}
