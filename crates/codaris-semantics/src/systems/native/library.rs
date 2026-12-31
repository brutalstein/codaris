//! What has to be known of the C++ library to follow a value through it.

use super::super::{arc, Ty};
use std::sync::Arc;

const NUMBERS: &[&str] = &[
    "bool", "char", "schar", "uchar", "short", "ushort", "int", "uint", "long", "ulong", "llong",
    "ullong", "float", "double",
];

pub(super) fn is_basic(name: &str) -> bool {
    NUMBERS.contains(&name)
        || matches!(
            name,
            "void" | "auto" | "wchar_t" | "char8_t" | "char16_t" | "char32_t"
        )
}

pub(super) fn is_number(name: &str) -> bool {
    NUMBERS.contains(&name)
        || matches!(
            name,
            "size_t" | "ssize_t" | "ptrdiff_t" | "wchar_t" | "char8_t" | "char16_t" | "char32_t"
        )
        || name.ends_with("_t") && (name.starts_with("int") || name.starts_with("uint"))
}

pub(super) fn is_text(name: &str) -> bool {
    matches!(
        name,
        "string" | "string_view" | "basic_string" | "basic_string_view" | "wstring"
    )
}

/// Can a library value of one type be given where another is asked for? `None` where it cannot.
pub(super) fn converts(given: &str, wanted: &str) -> Option<u32> {
    let rank = |name: &str| NUMBERS.iter().position(|n| *n == name);
    match (is_number(given), is_number(wanted)) {
        (true, true) => {
            return Some(match (rank(given), rank(wanted)) {
                // `char` and `short` are read as `int`.
                (Some(a), Some(b)) if a < 6 && NUMBERS[b] == "int" => 3,
                (Some(a), Some(b)) if a >= 12 && b == 13 => 3,
                (Some(a), Some(b)) if (a >= 12) != (b >= 12) => 1,
                (_, Some(0)) => 1,
                _ => 2,
            });
        }
        (true, false) => {
            return (wanted != "*" && !is_text(wanted) && !holds_items(wanted)).then_some(0)
        }
        (false, true) => {
            return (given != "*" || wanted == "bool")
                .then_some(0)
                .filter(|_| !is_text(given))
        }
        _ => {}
    }
    match (given, wanted) {
        ("nullptr", "*") => Some(3),
        ("*", other) if is_text(other) => Some(2),
        ("*", other) if holds_items(other) => None,
        (a, b) if is_text(a) && is_text(b) => Some(2),
        (a, "*") if is_text(a) || holds_items(a) => None,
        _ => Some(0),
    }
}

/// Functions of C and POSIX. A project that writes one of these keeps it for systems that lack it, so a call means the
/// system's own where nothing of the project declares it.
pub(super) fn is_system(name: &str) -> bool {
    let name = name.strip_prefix("pthread_").map_or(name, |_| "pthread");
    matches!(
        name,
        "pthread"
            | "fopen"
            | "fclose"
            | "fread"
            | "fwrite"
            | "fgets"
            | "fputs"
            | "fgetc"
            | "fputc"
            | "getc"
            | "putc"
            | "ferror"
            | "feof"
            | "clearerr"
            | "fflush"
            | "fseek"
            | "ftell"
            | "rewind"
            | "setvbuf"
            | "remove"
            | "rename"
            | "tmpfile"
            | "printf"
            | "fprintf"
            | "sprintf"
            | "snprintf"
            | "vprintf"
            | "vfprintf"
            | "vsprintf"
            | "vsnprintf"
            | "vasprintf"
            | "asprintf"
            | "scanf"
            | "sscanf"
            | "fscanf"
            | "puts"
            | "getline"
            | "getdelim"
            | "malloc"
            | "calloc"
            | "realloc"
            | "free"
            | "abort"
            | "exit"
            | "atexit"
            | "getenv"
            | "setenv"
            | "unsetenv"
            | "qsort"
            | "bsearch"
            | "strtol"
            | "strtoul"
            | "strtoll"
            | "strtoull"
            | "strtod"
            | "strtof"
            | "atoi"
            | "atol"
            | "atof"
            | "memcpy"
            | "memmove"
            | "memset"
            | "memcmp"
            | "memchr"
            | "memrchr"
            | "memmem"
            | "strlen"
            | "strnlen"
            | "strcpy"
            | "strncpy"
            | "strcat"
            | "strncat"
            | "strlcpy"
            | "strlcat"
            | "strcmp"
            | "strncmp"
            | "strcasecmp"
            | "strncasecmp"
            | "strchr"
            | "strrchr"
            | "strstr"
            | "strcasestr"
            | "strtok"
            | "strtok_r"
            | "strsep"
            | "strdup"
            | "strndup"
            | "strerror"
            | "strspn"
            | "strcspn"
            | "strpbrk"
            | "strptime"
            | "strftime"
            | "time"
            | "timegm"
            | "mktime"
            | "gmtime"
            | "gmtime_r"
            | "localtime"
            | "localtime_r"
            | "gettimeofday"
            | "clock_gettime"
            | "usleep"
            | "sleep"
            | "nanosleep"
            | "open"
            | "close"
            | "read"
            | "write"
            | "lseek"
            | "pread"
            | "pwrite"
            | "stat"
            | "fstat"
            | "lstat"
            | "mkdir"
            | "rmdir"
            | "unlink"
            | "access"
            | "isatty"
            | "mmap"
            | "munmap"
            | "poll"
            | "select"
            | "socket"
            | "accept"
            | "getopt"
            | "getopt_long"
            | "ftruncate"
            | "fsync"
            | "mkstemp"
            | "realpath"
            | "basename"
            | "dirname"
    )
}

/// Types that hold one kind of item, or stand for one.
pub(super) fn holds_items(name: &str) -> bool {
    matches!(
        name,
        "vector"
            | "list"
            | "deque"
            | "set"
            | "unordered_set"
            | "multiset"
            | "array"
            | "span"
            | "forward_list"
            | "initializer_list"
            | "queue"
            | "stack"
            | "priority_queue"
            | "optional"
            | "unique_ptr"
            | "shared_ptr"
            | "weak_ptr"
            | "reference_wrapper"
            | "atomic"
            | "future"
            | "iterator"
    )
}

fn maps(name: &str) -> bool {
    matches!(
        name,
        "map" | "unordered_map" | "multimap" | "unordered_multimap"
    )
}

/// One item, as a loop over the value gives it.
pub(super) fn items(ty: &Ty) -> Ty {
    match ty {
        Ty::Ext(name, args) if maps(name) => Ty::Ext(arc("pair"), args.clone()),
        Ty::Ext(name, args) if holds_items(name) || &**name == "*" => {
            args.first().cloned().unwrap_or(Ty::Unknown)
        }
        Ty::Ext(name, _) if is_text(name) => Ty::Ext(arc("char"), Vec::new()),
        _ => Ty::Unknown,
    }
}

/// What `*value` and `value->` lead to.
pub(super) fn behind(ty: &Ty) -> Ty {
    match ty {
        Ty::Ext(name, args)
            if matches!(
                &**name,
                "*" | "optional" | "unique_ptr" | "shared_ptr" | "iterator"
            ) =>
        {
            args.first().cloned().unwrap_or(Ty::Unknown)
        }
        _ => Ty::Unknown,
    }
}

/// `values[2]`
pub(super) fn index(ty: &Ty) -> Ty {
    match ty {
        Ty::Ext(name, args) if maps(name) => args.get(1).cloned().unwrap_or(Ty::Unknown),
        ty => items(ty),
    }
}

/// A value of the library that says nothing about the project's types.
fn plain(name: &str) -> Ty {
    Ty::Ext(arc(name), Vec::new())
}

pub(super) fn call(on: &Ty, method: &str) -> Ty {
    let Ty::Ext(name, args) = on else {
        return Ty::Unknown;
    };
    let point = |item: Ty| Ty::Ext(arc("iterator"), vec![item]);
    if maps(name) || holds_items(name) || is_text(name) {
        return match method {
            "at" | "operator[]" => index(on),
            "front" | "back" | "top" | "get" | "value" | "load" | "value_or" | "emplace_back"
            | "exchange" => items(on),
            "begin" | "end" | "cbegin" | "cend" | "rbegin" | "rend" | "find" | "erase"
            | "lower_bound" | "upper_bound" => point(items(on)),
            "data" => Ty::Ext(arc("*"), vec![items(on)]),
            "lock" => Ty::Ext(arc("shared_ptr"), args.clone()),
            "size" | "length" | "count" | "capacity" => plain("size_t"),
            "empty" | "has_value" | "contains" => plain("bool"),
            "substr" => on.clone(),
            "c_str" => Ty::Ext(arc("*"), vec![plain("char")]),
            _ => plain("?"),
        };
    }
    match args.iter().all(|a| !matches!(a, Ty::Own(..))) {
        true => plain("?"),
        false => Ty::Unknown,
    }
}

pub(super) fn field(on: &Ty, name: &str) -> Ty {
    match on {
        Ty::Ext(pair, args) if &**pair == "pair" => {
            let at = usize::from(name == "second");
            args.get(at).cloned().unwrap_or(Ty::Unknown)
        }
        _ => Ty::Unknown,
    }
}

/// `std::move(shelf)`
pub(super) fn free(name: &Arc<str>, explicit: &[Ty], args: &[Ty]) -> Ty {
    let first = || args.first().cloned().unwrap_or(Ty::Unknown);
    match &**name {
        "move" | "forward" | "as_const" | "ref" | "cref" | "min" | "max" | "exchange" => args
            .first()
            .or(explicit.first())
            .cloned()
            .unwrap_or(Ty::Unknown),
        "make_unique" => Ty::Ext(arc("unique_ptr"), explicit.to_vec()),
        "make_shared" => Ty::Ext(arc("shared_ptr"), explicit.to_vec()),
        "static_pointer_cast" | "dynamic_pointer_cast" => {
            Ty::Ext(arc("shared_ptr"), explicit.to_vec())
        }
        "begin" | "end" => Ty::Ext(arc("iterator"), vec![items(&first())]),
        "to_string" => plain("string"),
        "addressof" => Ty::Ext(arc("*"), vec![first()]),
        "declval" => explicit.first().cloned().unwrap_or(Ty::Unknown),
        // `std::vector<Shelf>()`
        name if is_text(name) => plain("string"),
        made if !explicit.is_empty() && (holds_items(made) || maps(made)) => {
            Ty::Ext(name.clone(), explicit.to_vec())
        }
        _ => Ty::Unknown,
    }
}
