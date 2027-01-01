//! What functions and methods of the standard library make, for those that hand on types of the project.

use super::super::{arc, Ty};
use super::names::Rust;
use super::walk::Walk;
use std::sync::Arc;
use tree_sitter::Node;

/// Types that stand for what they hold when a method is looked for.
pub(super) fn is_holder(name: &str) -> bool {
    matches!(
        name,
        "Box"
            | "Rc"
            | "Arc"
            | "Cow"
            | "Pin"
            | "Ref"
            | "RefMut"
            | "MutexGuard"
            | "RwLockReadGuard"
            | "RwLockWriteGuard"
            | "ManuallyDrop"
            | "LazyLock"
            | "LazyCell"
            | "Lazy"
            | "MappedMutexGuard"
            | "CachePadded"
    )
}

pub(super) fn is_list(name: &str) -> bool {
    matches!(
        name,
        "Vec"
            | "VecDeque"
            | "HashSet"
            | "BTreeSet"
            | "IndexSet"
            | "BinaryHeap"
            | "LinkedList"
            | "SmallVec"
            | "ArrayVec"
            | "FxHashSet"
            | "ThinVec"
    )
}

/// Ranges that can be gone over.
pub(super) fn is_range(name: &str) -> bool {
    matches!(name, "Range" | "RangeInclusive" | "RangeFrom")
}

pub(super) fn is_map(name: &str) -> bool {
    matches!(name, "HashMap" | "BTreeMap" | "IndexMap" | "FxHashMap")
}

const PRIMITIVE: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
    "i128", "isize", "f32", "f64",
];

/// Methods that the library itself gives a type come before those of a trait of the project.
pub(super) fn has_itself(of: &str, name: &str) -> bool {
    let text = matches!(of, "str" | "String");
    let list = of != "String" && is_list(of);
    match name {
        "len" | "is_empty" => text || list || is_map(of),
        "as_str" | "into_bytes" | "push_str" => of == "String",
        "as_bytes" | "chars" | "trim" | "to_lowercase" | "to_uppercase" | "parse" => text,
        "as_slice" | "first" | "last" | "push" | "pop" | "to_vec" => list,
        "is_ascii" | "to_ascii_lowercase" | "to_ascii_uppercase" | "eq_ignore_ascii_case" => {
            text || matches!(of, "char" | "u8")
        }
        "is_ascii_digit" | "is_ascii_alphabetic" | "is_ascii_alphanumeric" => {
            matches!(of, "char" | "u8")
        }
        "abs" | "pow" | "min_value" | "max_value" | "checked_add" | "wrapping_add" => {
            is_primitive(of) && !matches!(of, "char" | "bool" | "str")
        }
        _ => false,
    }
}

pub(super) fn is_primitive(name: &str) -> bool {
    PRIMITIVE.contains(&name)
}

/// The type a number says it has: `1u64`.
pub(super) fn number(word: &str) -> &'static str {
    let named = PRIMITIVE.iter().find(|p| word.ends_with(**p));
    named.copied().unwrap_or("i32")
}

pub(super) fn ext(name: &str) -> Ty {
    Ty::ext(name, Vec::new())
}

fn option(ty: Ty) -> Ty {
    Ty::ext("Option", vec![ty])
}

fn result(good: Ty, bad: Ty) -> Ty {
    Ty::ext("Result", vec![good, bad])
}

fn items(ty: Ty) -> Ty {
    Ty::ext("Iterator", vec![ty])
}

fn takes(params: Vec<Ty>) -> Ty {
    Ty::Fn(params, Box::new(Ty::Unknown))
}

/// What a closure among the arguments makes.
fn made(args: &[Ty], at: usize) -> Ty {
    match args.get(at) {
        Some(Ty::Fn(_, result)) => (**result).clone(),
        _ => Ty::Unknown,
    }
}

/// Puts what `other` knows into the open places of a type.
pub(super) fn fill(ty: Ty, other: &Ty) -> Ty {
    let each = |left: Vec<Ty>, right: &[Ty]| -> Vec<Ty> {
        let count = left.len().max(right.len());
        let mut left = left.into_iter();
        let both = (0..count).map(|at| {
            let own = left.next().unwrap_or(Ty::Unknown);
            match right.get(at) {
                Some(other) => fill(own, other),
                None => own,
            }
        });
        both.collect()
    };
    match (ty, other) {
        (Ty::Unknown, other) => other.clone(),
        (Ty::Ext(a, left), Ty::Ext(b, right)) if a == *b => Ty::Ext(a, each(left, right)),
        (Ty::Own(a, left), Ty::Own(b, right)) if a == *b => Ty::Own(a, each(left, right)),
        (Ty::Tuple(left), Ty::Tuple(right)) if left.len() == right.len() => {
            Ty::Tuple(each(left, right))
        }
        (ty, _) => ty,
    }
}

/// `collect` into a type whose items may be left out: `Vec<_>`, `Result<Vec<_>, _>`.
fn collected(into: Ty, item: &Ty) -> Ty {
    match into {
        Ty::Ext(name, mut args) if matches!(&*name, "Result" | "Option") => {
            if args.is_empty() {
                args.push(Ty::Unknown);
            }
            args[0] = collected(std::mem::replace(&mut args[0], Ty::Unknown), &item.arg(0));
            Ty::Ext(name, args)
        }
        Ty::Ext(name, args) if is_list(&name) => {
            let known = Ty::Ext(name.clone(), vec![item.clone()]);
            fill(Ty::Ext(name, args), &known)
        }
        Ty::Ext(name, args) if is_map(&name) => {
            let known = Ty::Ext(name.clone(), vec![item.arg(0), item.arg(1)]);
            fill(Ty::Ext(name, args), &known)
        }
        into => into,
    }
}

impl Rust {
    /// `Holder::name(args)` of a library, or `name(args)` without a holder.
    pub(super) fn outside(&self, holder: Option<&Ty>, name: &str, args: &[Ty], wanted: &Ty) -> Ty {
        let first = || args.first().cloned().unwrap_or(Ty::Unknown);
        let Some(holder) = holder else {
            return match name {
                "Some" => option(first()),
                "Ok" => result(first(), wanted.arg(1)),
                "Err" => result(wanted.arg(0), first()),
                _ => Ty::Unknown,
            };
        };
        let Ty::Ext(of, given) = holder else {
            // By a derive, or by a trait of a library.
            return match name {
                "default" | "new" | "clone" | "from" => holder.clone(),
                _ => Ty::Unknown,
            };
        };
        match (&**of, name) {
            ("mem", "take" | "replace") | ("Rc" | "Arc" | "Clone", "clone") => first(),
            ("Default", "default") => wanted.clone(),
            ("tempfile", "tempdir") => result(ext("TempDir"), ext("Error")),
            ("env", "current_dir") => result(ext("PathBuf"), ext("Error")),
            ("env", "var") => result(ext("String"), ext("VarError")),
            ("env", "var_os") => option(ext("OsString")),
            ("env", "args") => items(ext("String")),
            ("fs", "read_to_string") => result(ext("String"), ext("Error")),
            ("fs", "canonicalize") => result(ext("PathBuf"), ext("Error")),
            ("fs", "read_dir") => {
                let entry = result(ext("DirEntry"), ext("Error"));
                result(items(entry), ext("Error"))
            }
            ("dirs", _) => option(ext("PathBuf")),
            ("iter", "once" | "repeat") => items(first()),
            ("iter", "empty") => items(Ty::Unknown),
            ("Option", "Some") => option(first()),
            ("Result", "Ok") => result(first(), Ty::Unknown),
            ("Mutex" | "RwLock" | "RefCell" | "Cell", "new") => Ty::Ext(of.clone(), vec![first()]),
            (own, "new" | "from" | "pin" | "new_unchecked") if is_holder(own) => {
                Ty::Ext(of.clone(), vec![first()])
            }
            (_, "new" | "with_capacity" | "default" | "from" | "from_iter") => {
                fill(Ty::Ext(of.clone(), given.clone()), wanted)
            }
            _ => Ty::Unknown,
        }
    }
}

/// One call of a library's method.
pub(super) struct Asked<'t, 'n> {
    /// What it is called on, as written and as a type.
    pub value: Node<'t>,
    pub on: &'n Ty,
    pub name: &'n str,
    pub list: &'n [Node<'t>],
    pub explicit: &'n [Ty],
    pub wanted: &'n Ty,
}

impl Walk<'_> {
    /// Walks the arguments and says what the call makes.
    pub(super) fn library_method(&mut self, asked: &Asked) -> Ty {
        let Asked { on, name, list, .. } = *asked;
        let of: Arc<str> = match on {
            Ty::Ext(of, _) if is_range(of) => arc("Iterator"),
            Ty::Ext(of, _) => of.clone(),
            // An own iterator has the adapters of the trait.
            Ty::Own(..) | Ty::Param(..) if self.rust.item(on).is_known() => arc("Iterator"),
            _ => arc(""),
        };
        let keeps = matches!(
            name,
            "clone" | "to_owned" | "cloned" | "copied" | "by_ref" | "as_deref" | "as_deref_mut"
        );
        if keeps {
            self.arguments(list, &[]);
            return match &*of {
                "str" if name == "to_owned" => ext("String"),
                _ => on.clone(),
            };
        }
        let lends = matches!(
            name,
            "borrow" | "borrow_mut" | "as_ref" | "as_mut" | "get_mut" | "deref"
        );
        if lends && (is_holder(&of) || matches!(&*of, "RefCell" | "Cell")) {
            self.arguments(list, &[]);
            return on.arg(0);
        }
        match &*of {
            "Option" | "Result" => self.option_method(asked, &*of == "Result"),
            "Iterator" => self.iterator_method(asked),
            one if is_map(one) => self.map_method(asked, &of),
            one if is_list(one) => self.list_method(asked, &of),
            _ => {
                self.arguments(list, &[]);
                self.plain_method(asked, &of)
            }
        }
    }

    fn option_method(&mut self, asked: &Asked, is_result: bool) -> Ty {
        let Asked { on, name, list, .. } = *asked;
        let (good, bad) = (on.arg(0), on.arg(1));
        let expects = match name {
            "map_or" => vec![Ty::Unknown, takes(vec![good.clone()])],
            "map_or_else" => vec![takes(vec![bad.clone()]), takes(vec![good.clone()])],
            _ if name.ends_with("_err") || is_result && name.ends_with("_else") => {
                vec![takes(vec![bad.clone()])]
            }
            _ if name.ends_with("_else") => vec![takes(Vec::new())],
            _ => vec![takes(vec![good.clone()])],
        };
        let args = self.arguments(list, &expects);
        let first = args.first().cloned().unwrap_or(Ty::Unknown);
        match name {
            "unwrap" | "expect" | "unwrap_or_default" | "unwrap_unchecked" | "insert"
            | "get_or_insert_with" | "get_or_insert" | "flatten" => good,
            "unwrap_or" => good.or(|| first),
            "unwrap_or_else" => good.or(|| made(&args, 0)),
            "unwrap_err" | "expect_err" => bad,
            "map" if is_result => result(made(&args, 0), bad),
            "map" => option(made(&args, 0)),
            "map_err" => result(good, made(&args, 0)),
            "and_then" => made(&args, 0),
            "map_or" => first.or(|| made(&args, 1)),
            "map_or_else" => made(&args, 0).or(|| made(&args, 1)),
            "ok" => option(good),
            "err" => option(bad),
            "ok_or" => result(good, first),
            "ok_or_else" => result(good, made(&args, 0)),
            "iter" | "iter_mut" | "into_iter" => items(good),
            "transpose" if is_result => option(result(good.arg(0), bad)),
            "transpose" => result(option(good.arg(0)), good.arg(1)),
            "zip" => option(Ty::Tuple(vec![good, first.arg(0)])),
            "or" | "or_else" | "filter" | "take" | "replace" | "as_ref" | "as_mut" | "xor"
            | "inspect" | "inspect_err" | "context" | "with_context" | "wrap_err" | "take_if" => {
                on.clone()
            }
            _ => Ty::Unknown,
        }
    }

    fn map_method(&mut self, asked: &Asked, of: &Arc<str>) -> Ty {
        let Asked { on, name, list, .. } = *asked;
        let args = self.arguments(list, &[]);
        let (key, value) = (on.arg(0), on.arg(1));
        match name {
            "get" | "get_mut" | "remove" => option(value),
            "insert" => {
                self.learn(asked.value, &Ty::Ext(of.clone(), args));
                option(value)
            }
            "entry" => Ty::ext("Entry", vec![key, value]),
            "keys" | "into_keys" => items(key),
            "values" | "values_mut" | "into_values" => items(value),
            "iter" | "iter_mut" | "into_iter" | "drain" | "range" => {
                items(Ty::Tuple(vec![key, value]))
            }
            "first_key_value" | "last_key_value" | "pop_first" | "pop_last" | "get_key_value" => {
                option(Ty::Tuple(vec![key, value]))
            }
            _ => Ty::Unknown,
        }
    }

    fn list_method(&mut self, asked: &Asked, of: &Arc<str>) -> Ty {
        let Asked { on, name, list, .. } = *asked;
        let item = on.arg(0);
        let pair = (name.starts_with("sort") || name.starts_with("dedup")) && !name.contains("key");
        let function = takes(vec![item.clone(); if pair { 2 } else { 1 }]);
        let args = self.arguments(list, &[function.clone(), function]);
        match name {
            "iter" | "iter_mut" | "into_iter" | "drain" | "union" | "intersection"
            | "difference" => items(item),
            "first" | "last" | "first_mut" | "last_mut" | "pop" | "pop_front" | "pop_back"
            | "front" | "back" | "front_mut" | "back_mut" | "peek" => option(item),
            "get" | "get_mut" => {
                let sliced = list.first().is_some_and(|a| a.kind() == "range_expression");
                option(if sliced { on.clone() } else { item })
            }
            "remove" | "swap_remove" if &**of == "Vec" => item,
            "remove" | "take" => option(item),
            "push" | "push_back" | "push_front" | "insert" => {
                let given = args.last().cloned().unwrap_or(Ty::Unknown);
                self.learn(asked.value, &Ty::Ext(of.clone(), vec![given]));
                Ty::Tuple(Vec::new())
            }
            "extend" => {
                let given = args.first().map_or(Ty::Unknown, |a| self.rust.item(a));
                self.learn(asked.value, &Ty::Ext(of.clone(), vec![given]));
                Ty::Tuple(Vec::new())
            }
            "as_slice" | "as_mut_slice" | "to_vec" | "into_boxed_slice" | "split_off" => on.clone(),
            "chunks" | "windows" | "chunks_exact" | "split" => items(on.clone()),
            "split_at" | "split_at_mut" => Ty::Tuple(vec![on.clone(), on.clone()]),
            "split_first" | "split_last" => option(Ty::Tuple(vec![item, on.clone()])),
            "len" => ext("usize"),
            _ => Ty::Unknown,
        }
    }

    fn iterator_method(&mut self, asked: &Asked) -> Ty {
        let Asked { on, name, list, .. } = *asked;
        let item = self.rust.item(on);
        if matches!(name, "fold" | "try_fold") {
            let start = list.first().map_or(Ty::Unknown, |n| self.go(*n));
            let function = takes(vec![start.clone(), item]);
            self.arguments(list.get(1..).unwrap_or_default(), &[function]);
            return start;
        }
        let pair = matches!(name, "max_by" | "min_by" | "sorted_by" | "reduce");
        let function = takes(vec![item.clone(); if pair { 2 } else { 1 }]);
        let args = self.arguments(list, &[function]);
        let made = made(&args, 0);
        match name {
            "next" | "last" | "nth" | "find" | "max_by" | "min_by" | "max_by_key"
            | "min_by_key" | "max" | "min" | "peek" | "next_back" | "reduce" | "rfind"
            | "peek_mut" | "next_if" => option(item),
            "map" => items(made),
            "find_map" => option(made.arg(0)),
            "filter_map" | "map_while" | "scan" => items(made.arg(0)),
            "flat_map" => items(self.rust.item(&made)),
            "flatten" => items(self.rust.item(&item)),
            "enumerate" => items(Ty::Tuple(vec![ext("usize"), item])),
            "zip" => {
                let other = args.first().map_or(Ty::Unknown, |a| self.rust.item(a));
                items(Ty::Tuple(vec![item, other]))
            }
            "collect" | "try_collect" => {
                let into = asked.explicit.first().cloned().unwrap_or(Ty::Unknown);
                collected(into.or(|| asked.wanted.clone()), &item)
            }
            "partition" => {
                let all = Ty::ext("Vec", vec![item]);
                Ty::Tuple(vec![all.clone(), all])
            }
            "all" | "any" => ext("bool"),
            "count" | "position" | "for_each" | "sum" | "product" => Ty::Unknown,
            _ => items(item),
        }
    }

    fn plain_method(&self, asked: &Asked, of: &str) -> Ty {
        let Asked { on, name, .. } = *asked;
        match of {
            "Mutex" | "RwLock" => match name {
                "lock" | "read" | "write" | "into_inner" | "get_mut" | "try_lock" | "try_read"
                | "try_write" => result(on.arg(0), on.arg(0)),
                _ => Ty::Unknown,
            },
            "RefCell" | "Cell" | "OnceCell" | "OnceLock" => match name {
                "into_inner" | "take" | "replace" | "get_or_init" => on.arg(0),
                "get" if of == "Cell" => on.arg(0),
                "get" => option(on.arg(0)),
                _ => Ty::Unknown,
            },
            "Entry" | "OccupiedEntry" | "VacantEntry" => match name {
                "and_modify" => on.clone(),
                "key" => on.arg(0),
                _ => on.arg(1),
            },
            // `http::Response<Body>`
            "Response" | "Request" if matches!(name, "body" | "body_mut" | "into_body") => {
                on.arg(0)
            }
            "str" | "String" if matches!(name, "as_bytes" | "into_bytes") => {
                Ty::ext("Vec", vec![ext("u8")])
            }
            "Arena" if name == "alloc" => on.arg(0),
            "DirEntry" | "TempDir" if name == "path" => ext("PathBuf"),
            "Utf8Path" | "Utf8PathBuf" => match name {
                "join" | "with_extension" | "with_file_name" | "to_path_buf" => ext("Utf8PathBuf"),
                "parent" => option(ext("Utf8Path")),
                "file_name" | "extension" | "file_stem" => option(ext("str")),
                "as_std_path" => ext("Path"),
                "as_str" | "to_string" => ext("str"),
                "into" => asked.wanted.clone(),
                _ => Ty::Unknown,
            },
            "str" | "String" | "Path" | "PathBuf" | "OsStr" | "OsString" => match name {
                "to_string" | "trim" | "trim_start" | "trim_end" | "to_lowercase"
                | "to_uppercase" | "replace" | "as_str" | "to_ascii_lowercase" => ext("str"),
                "chars" => items(ext("char")),
                "bytes" => items(ext("u8")),
                "lines" | "split" | "split_whitespace" | "splitn" | "rsplit" => items(ext("str")),
                "len" => ext("usize"),
                "join" | "with_extension" | "to_path_buf" => ext("PathBuf"),
                "parent" => option(ext("Path")),
                "file_name" | "extension" | "file_stem" => option(ext("OsStr")),
                "strip_prefix" | "strip_suffix" | "to_str" => option(ext("str")),
                "parse" => {
                    let into = asked.explicit.first().cloned().unwrap_or(Ty::Unknown);
                    let into = into.or(|| asked.wanted.arg(0));
                    let bad = self.rust.assoc(&into, None, "Err", 0);
                    result(into, bad)
                }
                "into" => asked.wanted.clone(),
                _ => Ty::Unknown,
            },
            _ => match name {
                // `T: Into<Value>`
                "into" | "as_ref" | "borrow" | "as_mut" if matches!(on, Ty::Param(..)) => {
                    let Ty::Param(_, bounds) = on else {
                        return Ty::Unknown;
                    };
                    let mut held = bounds.iter().filter_map(|b| match b {
                        Ty::Ext(of, args)
                            if matches!(&**of, "Into" | "AsRef" | "Borrow" | "AsMut") =>
                        {
                            args.first().cloned()
                        }
                        _ => None,
                    });
                    held.next().unwrap_or_else(|| asked.wanted.clone())
                }
                "to_string" => ext("String"),
                "into" | "try_into" => asked.wanted.clone(),
                "cmp" | "partial_cmp" => ext("Ordering"),
                "eq" | "ne" | "is_empty" => ext("bool"),
                "then" if of == "bool" => Ty::Unknown,
                // Numbers stay numbers.
                _ if is_primitive(of) => ext(of),
                _ => Ty::Unknown,
            },
        }
    }
}
