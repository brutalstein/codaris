//! The languages Codaris knows, in one table: every other part asks here which language a file is written in and what
//! can be done with it. A new language starts as a row of [`LANGUAGES`]; its grammar lives in `codaris-syntax/src/grammars`
//! and its call binder in `codaris-semantics/src/systems`.

/// How comments and plain strings are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comments {
    /// `//` and `/* */`. `nested`: block comments hold others. `single_quoted`: `'…'` is a string, not one character.
    Slashes { nested: bool, single_quoted: bool },
    /// `#` to the end of the line.
    Hash,
    /// Nothing is taken for a comment.
    None,
}

/// What answers questions about calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Calls {
    /// The TypeScript, JavaScript and Python program model.
    Typed,
    /// The binders of `codaris_semantics::systems`.
    Bound,
    /// Only what an imported SCIP or LSP index says.
    Imported,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Language {
    /// Name in answers for programs: `csharp`.
    pub id: &'static str,
    /// Name in answers for people: `C#`.
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    pub comments: Comments,
    /// Definitions are read with a grammar.
    pub parsed: bool,
    pub calls: Calls,
}

const PLAIN: Comments = Comments::Slashes {
    nested: false,
    single_quoted: false,
};
const NESTED: Comments = Comments::Slashes {
    nested: true,
    single_quoted: false,
};
const QUOTED: Comments = Comments::Slashes {
    nested: false,
    single_quoted: true,
};

const fn parsed(
    id: &'static str,
    name: &'static str,
    extensions: &'static [&'static str],
    comments: Comments,
    calls: Calls,
) -> Language {
    Language {
        id,
        name,
        extensions,
        comments,
        parsed: true,
        calls,
    }
}

/// Searched as text; definitions and calls are not read.
const fn searched(
    id: &'static str,
    name: &'static str,
    extensions: &'static [&'static str],
    comments: Comments,
) -> Language {
    Language {
        id,
        name,
        extensions,
        comments,
        parsed: false,
        calls: Calls::Imported,
    }
}

/// Every language, each extension once.
#[rustfmt::skip]
pub const LANGUAGES: &[Language] = &[
    parsed("rust", "Rust", &["rs"], NESTED, Calls::Bound),
    parsed("python", "Python", &["py", "pyi"], Comments::Hash, Calls::Typed),
    parsed("typescript", "TypeScript", &["ts", "tsx", "mts", "cts"], QUOTED, Calls::Typed),
    parsed("javascript", "JavaScript", &["js", "jsx", "mjs", "cjs"], QUOTED, Calls::Typed),
    // `.h` is read as C++, which most C headers are too.
    parsed("cpp", "C++", &["cc", "cpp", "cxx", "hpp", "hxx", "hh", "h"], PLAIN, Calls::Bound),
    parsed("c", "C", &["c"], PLAIN, Calls::Bound),
    parsed("go", "Go", &["go"], PLAIN, Calls::Bound),
    parsed("java", "Java", &["java"], PLAIN, Calls::Bound),
    parsed("csharp", "C#", &["cs"], PLAIN, Calls::Bound),
    parsed("php", "PHP", &["php"], QUOTED, Calls::Imported),
    parsed("kotlin", "Kotlin", &["kt", "kts"], NESTED, Calls::Imported),
    parsed("ruby", "Ruby", &["rb", "rake"], Comments::Hash, Calls::Imported),
    searched("swift", "Swift", &["swift"], NESTED),
    searched("scala", "Scala", &["scala"], NESTED),
    searched("shell", "Shell", &["sh", "bash", "bats", "zsh"], Comments::Hash),
    searched("powershell", "PowerShell", &["ps1", "psm1"], Comments::Hash),
    searched("perl", "Perl", &["pl", "pm"], Comments::Hash),
    searched("r", "R", &["r"], Comments::Hash),
    // Its comments are `--`, and `//` divides.
    searched("lua", "Lua", &["lua"], Comments::None),
    searched("vue", "Vue", &["vue"], PLAIN),
    searched("svelte", "Svelte", &["svelte"], PLAIN),
    searched("dart", "Dart", &["dart"], PLAIN),
    searched("clojure", "Clojure", &["clj"], PLAIN),
    searched("erlang", "Erlang", &["erl"], PLAIN),
    searched("elixir", "Elixir", &["ex", "exs"], PLAIN),
    searched("fsharp", "F#", &["fs"], PLAIN),
    searched("haskell", "Haskell", &["hs"], PLAIN),
    searched("julia", "Julia", &["jl"], PLAIN),
    searched("lex", "Lex", &["l"], PLAIN),
    searched("yacc", "Yacc", &["y"], PLAIN),
    searched("objective-c", "Objective-C", &["m", "mm"], PLAIN),
    searched("ocaml", "OCaml", &["ml"], PLAIN),
    searched("nim", "Nim", &["nim"], PLAIN),
    searched("zig", "Zig", &["zig"], PLAIN),
];

impl Language {
    /// The language of a file, by its extension.
    #[must_use]
    pub fn of(path: &str) -> Option<&'static Self> {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let (_, end) = name.rsplit_once('.')?;
        let all = LANGUAGES.iter();
        // Extensions are short; one that is not in lower case is rare.
        match end.bytes().any(|b| b.is_ascii_uppercase()) {
            true => {
                let end = end.to_ascii_lowercase();
                all.into_iter().find(|l| l.extensions.contains(&&*end))
            }
            false => all.into_iter().find(|l| l.extensions.contains(&end)),
        }
    }

    /// The identifiers of the languages for which something holds.
    #[must_use]
    pub fn ids(holds: impl Fn(&Self) -> bool) -> Vec<&'static str> {
        let all = LANGUAGES.iter().filter(|l| holds(l));
        all.map(|l| l.id).collect()
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_extension_and_name_stands_once() {
        let mut ends = HashSet::new();
        let mut names = HashSet::new();
        for language in LANGUAGES {
            assert!(names.insert(language.id), "{}", language.id);
            assert!(names.insert(language.name) || language.name == language.id);
            assert!(!language.extensions.is_empty());
            for end in language.extensions {
                assert!(ends.insert(end), "{end}");
                assert_eq!(*end, end.to_ascii_lowercase());
            }
            // Calls are bound from a tree, so a grammar comes first.
            assert!(language.parsed || language.calls == Calls::Imported);
        }
    }

    #[test]
    fn a_file_is_known_by_its_extension_alone() {
        let id = |path| Language::of(path).map(|l| l.id);
        assert_eq!(id("src/main.rs"), Some("rust"));
        assert_eq!(id("OLD.CPP"), Some("cpp"));
        assert_eq!(id(r"a\b\Program.cs"), Some("csharp"));
        assert_eq!(id("types.d.ts"), Some("typescript"));
        assert_eq!(id("lib.rs/readme"), None);
        assert_eq!(id("Makefile"), None);
        assert_eq!(id(".rs"), Some("rust"));
    }
}
