//! What has to be known of Kotlin's own library to follow a value through it: functions that run a block on a value,
//! and those of collections. The rest is the library of Java's.

use super::super::super::Ty;
use super::super::{is_outside, library, outside};

fn ext(name: &str, args: Vec<Ty>) -> Ty {
    Ty::ext(name, args)
}

fn list(item: Ty) -> Ty {
    ext("List", vec![item])
}

fn pair(a: Ty, b: Ty) -> Ty {
    ext("Pair", vec![a, b])
}

/// Key and value of a map.
fn entry(on: &Ty) -> Option<(Ty, Ty)> {
    match (library::items(on), on) {
        (Ty::Ext(name, args), Ty::Ext(..)) if &*name == "Entry" && args.len() == 2 => {
            Some((args[0].clone(), args[1].clone()))
        }
        _ => None,
    }
}

/// A name of the library that is brought in without an import.
pub(super) fn is_known(name: &str) -> bool {
    made(name, &[], None).is_known()
        || block(name).is_some()
        || matches!(
            name,
            "println" | "error" | "TODO" | "check" | "require" | "minOf" | "maxOf"
        )
}

/// Functions that every value has and that only run a block.
pub(super) fn runs_block(name: &str) -> bool {
    matches!(
        name,
        "let" | "also" | "apply" | "run" | "with" | "takeIf" | "takeUnless" | "use" | "repeat"
    )
}

pub(super) fn of_numbers(name: &str) -> bool {
    matches!(
        name,
        "and"
            | "or"
            | "xor"
            | "inv"
            | "shl"
            | "shr"
            | "ushr"
            | "toInt"
            | "toLong"
            | "toByte"
            | "toShort"
            | "toDouble"
            | "toFloat"
    )
}

/// Functions that stand outside classes, by the types they are given and what a block among them hands back.
pub(super) fn made(name: &str, given: &[Ty], back: Option<&Ty>) -> Ty {
    let first = || given.first().cloned().unwrap_or(Ty::Unknown);
    let item = || {
        let mut all = given.iter().filter(|t| t.is_known());
        all.next().cloned().unwrap_or(Ty::Unknown)
    };
    let back = || back.cloned().unwrap_or(Ty::Unknown);
    match name {
        "listOf" | "mutableListOf" | "arrayListOf" | "listOfNotNull" | "emptyList"
        | "ArrayList" => list(item()),
        "setOf" | "mutableSetOf" | "hashSetOf" | "linkedSetOf" | "emptySet" | "sortedSetOf" => {
            ext("Set", vec![item()])
        }
        "sequenceOf" | "emptySequence" => ext("Sequence", vec![item()]),
        "arrayOf" | "emptyArray" | "arrayOfNulls" => ext("[]", vec![item()]),
        "mapOf" | "mutableMapOf" | "hashMapOf" | "linkedMapOf" | "sortedMapOf" | "emptyMap" => {
            match item() {
                Ty::Ext(name, args) if &*name == "Pair" => ext("Map", args),
                _ => ext("Map", vec![Ty::Unknown, Ty::Unknown]),
            }
        }
        "Pair" => pair(first(), given.get(1).cloned().unwrap_or(Ty::Unknown)),
        "requireNotNull" | "checkNotNull" => first(),
        "lazy" => ext("Lazy", vec![back()]),
        "run" | "with" | "synchronized" | "runBlocking" | "runTest" | "withContext"
        | "coroutineScope" | "supervisorScope" => back(),
        "runCatching" => ext("Result", vec![back()]),
        "generateSequence" => ext("Sequence", vec![back()]),
        "List" | "MutableList" => list(back()),
        "Array" => ext("[]", vec![back()]),
        "buildString" => ext("string", Vec::new()),
        "async" => ext("Deferred", vec![back()]),
        _ => Ty::Unknown,
    }
}

/// What a block given to such a function sees: what it is handed, and what `this` is in it.
type Seen = (Vec<Ty>, Option<Ty>);

fn block(name: &str) -> Option<Seen> {
    let seen = match name {
        "buildString" => (Vec::new(), Some(ext("StringBuilder", Vec::new()))),
        "buildList" | "buildSet" => (Vec::new(), Some(list(Ty::Unknown))),
        "run" | "lazy" | "synchronized" | "runCatching" | "repeat" | "generateSequence"
        | "require" | "check" | "requireNotNull" | "checkNotNull" => (Vec::new(), None),
        "launch" | "async" | "runBlocking" | "runTest" | "withContext" | "coroutineScope"
        | "supervisorScope" | "flow" | "sequence" => (Vec::new(), Some(outside())),
        _ => return None,
    };
    Some(seen)
}

/// The same for functions outside classes; the first argument of `with` is what its block runs on.
pub(super) fn sees(name: &str, given: &[Ty]) -> Seen {
    match (name, given.first()) {
        ("with", Some(on)) => (Vec::new(), Some(on.clone())),
        ("List" | "MutableList" | "Array" | "repeat", _) => (vec![ext("int", Vec::new())], None),
        ("generateSequence", Some(first)) => (vec![first.clone()], None),
        _ => block(name).unwrap_or_default(),
    }
}

/// What a block sees that is given to a function called on a value.
pub(super) fn receives(on: &Ty, name: &str, given: &[Ty]) -> Seen {
    let this = |on: &Ty| (Vec::new(), Some(on.clone()));
    match name {
        "let" | "also" | "takeIf" | "takeUnless" | "use" => return (vec![on.clone()], None),
        "apply" | "run" => return this(on),
        "launch" | "async" => return this(&outside()),
        _ => {}
    }
    if let Some((key, value)) = entry(on) {
        return match name {
            "getOrPut" | "getOrElse" => (Vec::new(), None),
            "computeIfAbsent" => (vec![key], None),
            "filterKeys" => (vec![key], None),
            "filterValues" => (vec![value], None),
            "compute" | "computeIfPresent" => (vec![key, value], None),
            "forEach" => (vec![ext("Entry", vec![key, value])], None),
            _ => (vec![ext("Entry", vec![key, value])], None),
        };
    }
    let item = library::items(on);
    let int = || ext("int", Vec::new());
    let all = match name {
        "forEachIndexed" | "mapIndexed" | "filterIndexed" | "mapIndexedNotNull"
        | "onEachIndexed" => vec![int(), item],
        "fold" | "runningFold" | "foldRight" | "scan" => {
            vec![given.first().cloned().unwrap_or(Ty::Unknown), item]
        }
        "reduce" | "sortedWith" | "sortWith" | "zipWithNext" | "maxWith" | "minWith" => {
            vec![item.clone(), item]
        }
        "zip" => vec![item, given.first().map_or(Ty::Unknown, library::items)],
        "getOrElse" | "elementAtOrElse" => vec![int()],
        _ => vec![item],
    };
    (all, None)
}

/// What a function of the library hands back that is called on a value.
pub(super) fn call(on: &Ty, name: &str, given: &[Ty], back: Option<&Ty>) -> Ty {
    let made = || back.cloned().unwrap_or(Ty::Unknown);
    match name {
        "let" | "run" | "use" | "useLines" => return made(),
        "also" | "apply" | "takeIf" | "takeUnless" | "onEach" | "clone" | "onSuccess"
        | "onFailure" => return on.clone(),
        "to" => return pair(on.clone(), given.first().cloned().unwrap_or(Ty::Unknown)),
        "toString" | "joinToString" => return ext("string", Vec::new()),
        "hashCode" | "size" | "count" | "indexOf" | "length" => return ext("int", Vec::new()),
        "equals" | "contains" | "isEmpty" | "isNotEmpty" | "any" | "all" | "none"
        | "containsKey" => return ext("bool", Vec::new()),
        _ => {}
    }
    let Ty::Ext(kind, args) = on else {
        return Ty::Unknown;
    };
    let arg = |n: usize| args.get(n).cloned().unwrap_or(Ty::Unknown);
    match (&**kind, name) {
        ("Pair" | "Triple" | "Entry", "first" | "key" | "component1") => return arg(0),
        ("Pair" | "Triple" | "Entry", "second" | "value" | "component2") => return arg(1),
        ("Triple", "third" | "component3") => return arg(2),
        ("Pair", "toList") => return list(arg(0)),
        ("IndexedValue", "value" | "component2") => return arg(0),
        ("IndexedValue", "index" | "component1") => return ext("int", Vec::new()),
        (
            "Lazy" | "Deferred" | "Result" | "StateFlow" | "MutableStateFlow",
            "value" | "await" | "getOrNull" | "getOrThrow" | "getOrDefault" | "getCompleted",
        ) => return arg(0),
        ("KClass", "java" | "javaObjectType" | "javaPrimitiveType") => {
            return ext("Class", args.clone())
        }
        (_, "toInt") if library::is_basic(kind) => return ext("int", Vec::new()),
        (_, "toLong") if library::is_basic(kind) => return ext("long", Vec::new()),
        (_, "toShort") if library::is_basic(kind) => return ext("short", Vec::new()),
        (_, "toByte") if library::is_basic(kind) => return ext("byte", Vec::new()),
        (_, "toDouble") if library::is_basic(kind) => return ext("double", Vec::new()),
        (_, "toFloat") if library::is_basic(kind) => return ext("float", Vec::new()),
        (_, "toUInt") if library::is_basic(kind) => return ext("uint", Vec::new()),
        (_, "toULong") if library::is_basic(kind) => return ext("ulong", Vec::new()),
        (_, "toUShort") if library::is_basic(kind) => return ext("ushort", Vec::new()),
        (_, "toUByte") if library::is_basic(kind) => return ext("ubyte", Vec::new()),
        (_, "toChar") if library::is_basic(kind) => return ext("char", Vec::new()),
        (
            "int" | "long" | "uint" | "ulong" | "bool" | "byte" | "short",
            "and" | "or" | "xor" | "inv" | "shl" | "shr" | "ushr" | "not" | "coerceIn"
            | "coerceAtLeast" | "coerceAtMost",
        ) => return on.clone(),
        ("string", "encodeToByteArray" | "toByteArray") => {
            return ext("[]", vec![ext("byte", Vec::new())])
        }
        ("string", "toCharArray") => return ext("[]", vec![ext("char", Vec::new())]),
        ("Class", "kotlin") => return ext("KClass", args.clone()),
        ("KClass" | "Class", "cast" | "safeCast" | "createInstance" | "newInstance") => {
            return arg(0)
        }
        (
            "string",
            "substring" | "trim" | "replace" | "lowercase" | "uppercase" | "removePrefix"
            | "removeSuffix" | "trimIndent" | "trimMargin" | "substringBefore" | "substringAfter"
            | "padStart" | "plus",
        ) => return on.clone(),
        ("string", "lines" | "split") => return list(on.clone()),
        _ => {}
    }
    if let Some((key, value)) = entry(on) {
        let same = || on.clone();
        match name {
            "get" | "getValue" | "getOrPut" | "getOrElse" | "remove" | "put" | "getOrDefault" => {
                return value
            }
            "keys" => return ext("Set", vec![key]),
            "values" => return ext("Collection", vec![value]),
            "entries" => return ext("Set", vec![ext("Entry", vec![key, value])]),
            "filterValues" | "filterKeys" | "filter" | "filterNot" | "toMap" | "toMutableMap"
            | "plus" | "minus" | "toSortedMap" => return same(),
            "mapValues" => return ext("Map", vec![key, made()]),
            "mapKeys" => return ext("Map", vec![made(), value]),
            "toList" => return list(pair(key, value)),
            _ => {}
        }
    }
    let item = library::items(on);
    // `Flow` and `Sequence` stay what they are.
    let same = |item: Ty| match &**kind {
        "Sequence" | "Flow" | "Set" => ext(kind, vec![item]),
        _ => list(item),
    };
    if library::holds_items(kind) || entry(on).is_some() || &**kind == "string" {
        return match name {
            "filter" | "filterNot" | "filterNotNull" | "filterIndexed" | "sortedBy"
            | "sortedByDescending" | "sorted" | "sortedWith" | "sortedDescending" | "take"
            | "takeLast" | "takeWhile" | "drop" | "dropLast" | "dropWhile" | "distinct"
            | "distinctBy" | "reversed" | "asReversed" | "shuffled" | "plus" | "minus"
            | "subList" | "slice" | "ifEmpty" | "orEmpty" | "intersect" | "union" | "subtract"
            | "constrainOnce" => same(item),
            "toList" | "toMutableList" | "asList" | "toCollection" => list(item),
            "toSet" | "toMutableSet" | "toHashSet" | "toSortedSet" => ext("Set", vec![item]),
            "asSequence" => ext("Sequence", vec![item]),
            "asIterable" | "asFlow" => list(item),
            "toTypedArray" => ext("[]", vec![item]),
            "first" | "last" | "firstOrNull" | "lastOrNull" | "single" | "singleOrNull"
            | "find" | "findLast" | "maxBy" | "minBy" | "maxByOrNull" | "minByOrNull"
            | "maxOrNull" | "minOrNull" | "max" | "min" | "random" | "randomOrNull"
            | "elementAt" | "elementAtOrNull" | "getOrNull" | "getOrElse" | "removeAt"
            | "removeFirst" | "removeLast" | "removeFirstOrNull" | "removeLastOrNull"
            | "reduce" | "get" | "next" | "previous" | "poll" | "peek" | "pop" | "component1"
            | "component2" | "component3" | "maxWith" | "minWith" | "set" => item,
            "map" | "mapNotNull" | "mapIndexed" | "mapIndexedNotNull" | "transform" => same(made()),
            "flatMap" | "flatMapTo" => same(library::items(&made())),
            "flatten" => same(library::items(&item)),
            "filterIsInstance" => same(given.first().cloned().unwrap_or(Ty::Unknown)),
            "associateBy" => ext("Map", vec![made(), item]),
            "associateWith" => ext("Map", vec![item, made()]),
            "associate" => match made() {
                Ty::Ext(name, args) if &*name == "Pair" => ext("Map", args),
                _ => Ty::Unknown,
            },
            "toMap" => match item {
                Ty::Ext(name, args) if &*name == "Pair" => ext("Map", args),
                _ => Ty::Unknown,
            },
            "groupBy" => ext("Map", vec![made(), list(item)]),
            "partition" => pair(list(item.clone()), list(item)),
            "zip" => list(pair(
                item,
                given.first().map_or(Ty::Unknown, library::items),
            )),
            "zipWithNext" => list(pair(item.clone(), item)),
            "withIndex" => list(ext("IndexedValue", vec![item])),
            "chunked" | "windowed" => list(list(item)),
            "fold" | "foldRight" => given.first().cloned().unwrap_or(Ty::Unknown).or(made),
            "firstNotNullOf"
            | "firstNotNullOfOrNull"
            | "maxOf"
            | "minOf"
            | "maxOfOrNull"
            | "minOfOrNull" => made(),
            "iterator" | "listIterator" => ext("Iterator", vec![item]),
            _ => java(on, name, given, back),
        };
    }
    java(on, name, given, back)
}

fn java(on: &Ty, name: &str, given: &[Ty], back: Option<&Ty>) -> Ty {
    match library::call(on, name, given, back) {
        Ty::Unknown if is_outside(on) => outside(),
        ty => ty,
    }
}
