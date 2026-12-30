//! What has to be known of the Java and .NET libraries to follow a value through them: which types hold items, what
//! their methods hand on, and what a lambda given to them receives. Everything else of a library stays opaque.

use super::super::{arc, Ty};
use std::sync::Arc;

const BASIC: &[&str] = &[
    "bool", "byte", "sbyte", "short", "ushort", "int", "uint", "long", "ulong", "nint", "nuint",
    "char", "float", "double", "decimal", "string", "object", "void",
];

/// Numbers by how much they take in.
const NUMBERS: &[&str] = &[
    "byte", "sbyte", "short", "ushort", "char", "int", "uint", "long", "ulong", "float", "double",
    "decimal",
];

/// Types that no other can stand in for.
const CLOSED: &[&str] = &[
    "Class",
    "DateTime",
    "DateTimeOffset",
    "Duration",
    "Guid",
    "Instant",
    "LocalDate",
    "LocalDateTime",
    "Locale",
    "Optional",
    "Pattern",
    "StringBuffer",
    "StringBuilder",
    "TimeSpan",
    "UUID",
];

pub(super) fn is_basic(name: &str) -> bool {
    BASIC.contains(&name)
}

/// Can a library value of one type be given where another is asked for? `None` where it cannot.
pub(super) fn converts(given: &str, wanted: &str) -> Option<u32> {
    if given == "?" || wanted == "?" {
        return Some(0);
    }
    if wanted == "object" {
        return Some(1);
    }
    let rank = |name: &str| NUMBERS.iter().position(|n| *n == name);
    match (rank(given), rank(wanted)) {
        // The nearest wider number wins.
        (Some(a), Some(b)) => return (a < b).then(|| 3 - u32::from(b - a > 2)),
        (Some(_), None) if is_basic(wanted) => return None,
        (None, Some(_)) if is_basic(given) => return None,
        (Some(_), None) => {
            return matches!(wanted, "Number" | "Comparable" | "IComparable").then_some(1)
        }
        (None, Some(_)) => return None,
        _ => {}
    }
    let text = |name: &str| {
        matches!(
            name,
            "CharSequence"
                | "Comparable"
                | "Serializable"
                | "IEnumerable"
                | "IComparable"
                | "ReadOnlySpan"
        )
    };
    match (given, wanted) {
        ("string", other) => text(other).then_some(1),
        ("bool", _) | (_, "string" | "bool" | "void") => None,
        ("[]", other) => {
            let holds = matches!(
                other,
                "IEnumerable"
                    | "IList"
                    | "ICollection"
                    | "IReadOnlyList"
                    | "IReadOnlyCollection"
                    | "Span"
                    | "ReadOnlySpan"
                    | "ReadOnlyMemory"
                    | "Memory"
                    | "Array"
            );
            holds.then_some(1)
        }
        (_, "[]") => None,
        // Nothing extends these, so only one of them can be given.
        (_, other) if CLOSED.contains(&other) => None,
        // Which library type extends which is not known here.
        _ => Some(0),
    }
}

/// Types with one kind of item.
pub(super) fn holds_items(name: &str) -> bool {
    const HOLDERS: &[&str] = &[
        "[]",
        "Iterable",
        "Iterator",
        "ListIterator",
        "Collection",
        "List",
        "ArrayList",
        "LinkedList",
        "CopyOnWriteArrayList",
        "Set",
        "HashSet",
        "LinkedHashSet",
        "TreeSet",
        "SortedSet",
        "NavigableSet",
        "EnumSet",
        "Queue",
        "Deque",
        "ArrayDeque",
        "PriorityQueue",
        "BlockingQueue",
        "Stack",
        "Vector",
        "Optional",
        "Stream",
        "ImmutableList",
        "ImmutableSet",
        "ConcurrentLinkedQueue",
        "Enumeration",
        "IEnumerable",
        "IEnumerator",
        "ICollection",
        "IList",
        "IReadOnlyList",
        "IReadOnlyCollection",
        "ISet",
        "IReadOnlySet",
        "IQueryable",
        "IOrderedEnumerable",
        "ConcurrentQueue",
        "ConcurrentBag",
        "ConcurrentStack",
        "ObservableCollection",
        "Collection",
        "ReadOnlyCollection",
        "ImmutableArray",
        "IAsyncEnumerable",
        "Span",
        "ReadOnlySpan",
        "Memory",
        "ReadOnlyMemory",
        "SortedList",
        "BlockingCollection",
        "Sequence",
        "Flow",
        "SharedFlow",
        "Channel",
        "ReceiveChannel",
    ];
    HOLDERS.contains(&name)
}

/// Types that wrap one value.
fn wraps(name: &str) -> bool {
    matches!(
        name,
        "Supplier"
            | "AtomicReference"
            | "ThreadLocal"
            | "WeakReference"
            | "SoftReference"
            | "Future"
            | "CompletableFuture"
            | "CompletionStage"
            | "Callable"
            | "Provider"
            | "Reference"
            | "Task"
            | "ValueTask"
            | "Lazy"
            | "Nullable"
            | "AsyncLocal"
            | "IOptions"
            | "IOptionsMonitor"
            | "IOptionsSnapshot"
            | "TaskCompletionSource"
            | "KeyValuePair"
    )
}

fn maps(name: &str) -> bool {
    matches!(
        name,
        "Map"
            | "HashMap"
            | "LinkedHashMap"
            | "TreeMap"
            | "ConcurrentHashMap"
            | "ConcurrentMap"
            | "SortedMap"
            | "NavigableMap"
            | "EnumMap"
            | "IdentityHashMap"
            | "WeakHashMap"
            | "ImmutableMap"
            | "Hashtable"
            | "Dictionary"
            | "IDictionary"
            | "IReadOnlyDictionary"
            | "ConcurrentDictionary"
            | "SortedDictionary"
            | "ImmutableDictionary"
            | "FrozenDictionary"
    )
}

fn first(args: &[Ty]) -> Ty {
    args.first().cloned().unwrap_or(Ty::Unknown)
}

fn last(args: &[Ty]) -> Ty {
    args.last().cloned().unwrap_or(Ty::Unknown)
}

/// What going over a value yields, one by one.
pub(super) fn items(ty: &Ty) -> Ty {
    match ty {
        Ty::Ext(name, args) if maps(name) && args.len() == 2 => Ty::Ext(arc("Entry"), args.clone()),
        Ty::Ext(name, args) if &**name == "Lookup" || &**name == "ILookup" => {
            Ty::Ext(arc("IGrouping"), args.clone())
        }
        Ty::Ext(name, args) if &**name == "IGrouping" => last(args),
        Ty::Ext(name, args) if holds_items(name) => first(args),
        Ty::Ext(name, _) if &**name == "string" => Ty::ext("char", Vec::new()),
        Ty::Ext(name, _) if &**name == "?" => super::outside(),
        _ => Ty::Unknown,
    }
}

/// Parameters of the function a library's functional type stands for.
pub(super) fn handed(name: &Arc<str>, args: &[Ty]) -> Option<Vec<Ty>> {
    let at = |n: usize| args.get(n).cloned().unwrap_or(Ty::Unknown);
    let out = match &**name {
        "Supplier" | "Callable" | "Runnable" | "BooleanSupplier" | "IntSupplier"
        | "LongSupplier" | "DoubleSupplier" | "ThreadStart" => Vec::new(),
        "Function" | "Consumer" | "Predicate" | "UnaryOperator" | "ToIntFunction"
        | "ToLongFunction" | "ToDoubleFunction" | "Converter" => vec![at(0)],
        "BiFunction" | "BiConsumer" | "BiPredicate" | "ToIntBiFunction" => vec![at(0), at(1)],
        "BinaryOperator" | "Comparator" | "Comparison" => vec![at(0), at(0)],
        "IntFunction" | "IntPredicate" | "IntConsumer" | "IntUnaryOperator" => {
            vec![Ty::ext("int", Vec::new())]
        }
        "Func" => args[..args.len().saturating_sub(1)].to_vec(),
        "Action" => args.to_vec(),
        // A function type of Kotlin; the first of `fun@` is what `this` is in it.
        "fun" | "fun@" => args[..args.len().saturating_sub(1)].to_vec(),
        "Expression" => match args {
            [Ty::Ext(inner, args)] => return handed(inner, args),
            _ => return None,
        },
        _ => return None,
    };
    Some(out)
}

/// The type argument that stands for what such a function returns.
pub(super) fn handed_back(name: &Arc<str>, args: &[Ty]) -> Option<Ty> {
    match &**name {
        "Supplier" | "Callable" | "UnaryOperator" | "BinaryOperator" | "IntFunction" => {
            args.first().cloned()
        }
        "Function" => args.get(1).cloned(),
        "BiFunction" => args.get(2).cloned(),
        "Func" | "fun" | "fun@" => args.last().cloned(),
        "Expression" => match args {
            [Ty::Ext(inner, args)] => handed_back(inner, args),
            _ => None,
        },
        _ => None,
    }
}

/// What a lambda given to a library's method receives.
pub(super) fn receives(on: &Ty, method: &str) -> Vec<Ty> {
    let Ty::Ext(name, args) = on else {
        return Vec::new();
    };
    if maps(name) && args.len() == 2 {
        let (key, value) = (args[0].clone(), args[1].clone());
        return match method {
            "forEach" | "replaceAll" | "compute" | "computeIfPresent" => vec![key, value],
            "computeIfAbsent" | "GetOrAdd" => vec![key],
            "merge" => vec![value.clone(), value],
            _ => vec![items(on)],
        };
    }
    if !holds_items(name) && !wraps(name) && &**name != "IGrouping" {
        return Vec::new();
    }
    let item = match &**name {
        "IGrouping" => last(args),
        _ => first(args),
    };
    match method {
        "reduce" | "Aggregate" | "sort" | "sorted" | "Sort" | "max" | "min" => {
            vec![item.clone(), item]
        }
        // C# hands the position on as well.
        _ => vec![item, Ty::ext("int", Vec::new())],
    }
}

/// What a method of a library hands back, where project types pass through it.
/// `back`: what a lambda among the arguments returns; `args`: types of the arguments.
pub(super) fn call(on: &Ty, method: &str, given: &[Ty], back: Option<&Ty>) -> Ty {
    // `type.getAnnotation(Named.class)`
    if matches!(method, "getAnnotation" | "getDeclaredAnnotation") {
        if let Some(Ty::Ext(class, of)) = given.first() {
            if &**class == "Class" {
                return first(of);
            }
        }
    }
    let Ty::Ext(name, args) = on else {
        return Ty::Unknown;
    };
    if &**name == "Class" && method == "cast" {
        return first(args);
    }
    let word = |name: &str, args| Ty::ext(name, args);
    if maps(name) && args.len() == 2 {
        let (key, value) = (args[0].clone(), args[1].clone());
        return match method {
            "get" | "getOrDefault" | "put" | "putIfAbsent" | "remove" | "computeIfAbsent"
            | "compute" | "computeIfPresent" | "merge" | "replace" | "GetOrAdd" | "AddOrUpdate"
            | "GetValueOrDefault" => value,
            "keySet" | "navigableKeySet" => word("Set", vec![key]),
            "values" => word("Collection", vec![value]),
            "entrySet" => word("Set", vec![word("Entry", args.clone())]),
            "firstKey" | "lastKey" | "floorKey" | "ceilingKey" => key,
            "firstEntry" | "lastEntry" | "floorEntry" | "ceilingEntry" => {
                word("Entry", args.clone())
            }
            _ => through(&items(on), name, method, given, back),
        };
    }
    match (&**name, method) {
        ("Entry" | "KeyValuePair" | "SimpleEntry", "getKey") => return first(args),
        ("Entry" | "KeyValuePair" | "SimpleEntry", "getValue" | "setValue") => return last(args),
        ("AtomicReference", _) | (_, "GetAwaiter" | "ConfigureAwait") if wraps(name) => {
            return match method {
                "ConfigureAwait" | "GetAwaiter" => on.clone(),
                _ => first(args),
            }
        }
        _ => {}
    }
    if wraps(name) {
        return match method {
            "get" | "join" | "call" | "GetResult" | "getNow" | "getAcquire" => first(args),
            "thenApply" | "thenApplyAsync" | "handle" => word(
                "CompletableFuture",
                vec![back.cloned().unwrap_or(Ty::Unknown)],
            ),
            "thenCompose" => back.cloned().unwrap_or(Ty::Unknown),
            "whenComplete" | "exceptionally" => on.clone(),
            _ => opaque(on),
        };
    }
    if holds_items(name) {
        return through(&first(args), name, method, given, back);
    }
    opaque(on)
}

/// Methods of something that holds items.
fn through(item: &Ty, name: &str, method: &str, given: &[Ty], back: Option<&Ty>) -> Ty {
    let word = |name: &str, args| Ty::ext(name, args);
    let same = |item: Ty| {
        let sharp =
            name.starts_with('I') && name.as_bytes().get(1).is_some_and(u8::is_ascii_uppercase);
        match name {
            "Stream" | "Optional" => word(name, vec![item]),
            _ if sharp
                || method
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_uppercase) =>
            {
                word("IEnumerable", vec![item])
            }
            _ => word("Stream", vec![item]),
        }
    };
    let made = || back.cloned().unwrap_or(Ty::Unknown);
    match method {
        "get" | "getFirst" | "getLast" | "removeFirst" | "removeLast" | "first" | "last"
        | "next" | "previous" | "poll" | "pollFirst" | "pollLast" | "peekFirst" | "peekLast"
        | "pop" | "element" | "take" | "set" | "orElse" | "orElseGet" | "orElseThrow"
        | "nextElement" | "elementAt" | "firstElement" | "lastElement" | "First"
        | "FirstOrDefault" | "Last" | "LastOrDefault" | "Single" | "SingleOrDefault"
        | "ElementAt" | "ElementAtOrDefault" | "Find" | "FindLast" | "Dequeue" | "Pop" | "Peek"
        | "MinBy" | "MaxBy" => item.clone(),
        // `list.remove(0)` and `queue.remove()` hand the item back, `list.remove(x)` a flag.
        "remove" => match given {
            [] => item.clone(),
            [Ty::Ext(n, _)] if &**n == "int" => item.clone(),
            _ => word("bool", Vec::new()),
        },
        "peek" if name != "Stream" => item.clone(),
        "iterator" | "listIterator" | "descendingIterator" | "GetEnumerator" => {
            word("Iterator", vec![item.clone()])
        }
        "stream" | "parallelStream" => word("Stream", vec![item.clone()]),
        "filter" | "sorted" | "distinct" | "limit" | "skip" | "peek" | "takeWhile"
        | "dropWhile" | "parallel" | "sequential" | "unordered" | "onClose" | "or" => {
            same(item.clone())
        }
        "Where" | "OrderBy" | "OrderByDescending" | "ThenBy" | "ThenByDescending" | "Distinct"
        | "DistinctBy" | "Take" | "Skip" | "TakeWhile" | "SkipWhile" | "Reverse" | "Concat"
        | "Union" | "Intersect" | "Except" | "Append" | "Prepend" | "AsEnumerable"
        | "DefaultIfEmpty" | "AsParallel" | "Order" | "AsQueryable" => same(item.clone()),
        "ToList" | "ToHashSet" | "ToImmutableList" | "ToImmutableArray" | "AsReadOnly"
        | "GetRange" | "FindAll" => word("List", vec![item.clone()]),
        "ToArray" | "toArray" | "AsSpan" => word("[]", vec![item.clone()]),
        "toList" | "subList" | "headSet" | "tailSet" | "subSet" | "reversed" | "copyOf" => {
            word("List", vec![item.clone()])
        }
        "findFirst" | "findAny" | "max" | "min" => word("Optional", vec![item.clone()]),
        "reduce" => match given.len() {
            1 => word("Optional", vec![item.clone()]),
            _ => item.clone(),
        },
        "map" | "mapToObj" | "Select" => same(made()),
        "flatMap" | "SelectMany" => match made() {
            Ty::Ext(inner, args) if holds_items(&inner) => same(first(&args)),
            _ => same(Ty::Unknown),
        },
        "OfType" | "Cast" => same(Ty::Unknown),
        "GroupBy" => word(
            "IEnumerable",
            vec![word("IGrouping", vec![made(), item.clone()])],
        ),
        "ToLookup" => word("ILookup", vec![made(), item.clone()]),
        "ToDictionary" => match given.len() {
            1 => word("Dictionary", vec![made(), item.clone()]),
            _ => word("Dictionary", vec![Ty::Unknown, made()]),
        },
        "Aggregate" => made(),
        "collect" => Ty::Unknown,
        _ => opaque(&word(name, vec![item.clone()])),
    }
}

/// The result of something unknown: of the library, unless a type of the project could come out of it.
pub(super) fn opaque(on: &Ty) -> Ty {
    fn own(ty: &Ty, depth: u32) -> bool {
        depth < 8
            && match ty {
                Ty::Own(..) | Ty::Unknown | Ty::Param(..) => true,
                Ty::Ext(_, args) | Ty::Tuple(args) => args.iter().any(|a| own(a, depth + 1)),
                _ => false,
            }
    }
    match own(on, 0) {
        true => Ty::Unknown,
        false => super::outside(),
    }
}

/// Properties and fields of library types that hand a project's value on.
pub(super) fn field(on: &Ty, name: &str) -> Ty {
    let Ty::Ext(holder, args) = on else {
        return Ty::Unknown;
    };
    match (&**holder, name) {
        ("Entry" | "KeyValuePair" | "IGrouping", "Key") => first(args),
        ("Entry" | "KeyValuePair", "Value") => last(args),
        ("Task" | "ValueTask", "Result")
        | ("Nullable" | "Lazy" | "IOptions" | "AsyncLocal", "Value")
        | ("IOptionsMonitor", "CurrentValue") => first(args),
        (_, "Current") if holds_items(holder) => first(args),
        (_, "Values") if maps(holder) => Ty::ext("ICollection", vec![last(args)]),
        (_, "Keys") if maps(holder) => Ty::ext("ICollection", vec![first(args)]),
        (_, "length" | "Length" | "Count") => Ty::ext("int", Vec::new()),
        ("LinkedListNode", "Value") => first(args),
        _ => opaque(on),
    }
}

/// `values[key]`
pub(super) fn index(on: &Ty) -> Ty {
    match on {
        Ty::Ext(name, args) if maps(name) => last(args),
        _ => items(on),
    }
}

/// `await value`
pub(super) fn awaited(on: &Ty) -> Ty {
    match on {
        Ty::Ext(name, args) if matches!(&**name, "Task" | "ValueTask") => match args.first() {
            Some(inner) => inner.clone(),
            None => Ty::ext("void", Vec::new()),
        },
        Ty::Ext(name, _) if &**name == "?" => super::outside(),
        _ => Ty::Unknown,
    }
}
