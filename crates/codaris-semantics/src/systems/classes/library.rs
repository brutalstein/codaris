//! What has to be known of the Java and .NET libraries to follow a value through them: which types hold items, what
//! their methods hand on, and what a lambda given to them receives. Everything else of a library stays opaque.

use super::super::{arc, Ty};
use std::cell::Cell;
use std::sync::Arc;

const BASIC: &[&str] = &[
    "bool", "byte", "sbyte", "short", "ushort", "int", "uint", "long", "ulong", "nint", "nuint",
    "char", "float", "double", "decimal", "string", "object", "void",
];

/// Numbers by how much they take in.
const NUMBERS: &[&str] = &[
    "ubyte", "byte", "sbyte", "short", "ushort", "char", "int", "uint", "long", "ulong", "float",
    "double", "decimal",
];

/// Types that no other can stand in for.
const CLOSED: &[&str] = &[
    "CancellationToken",
    "Class",
    "DateOnly",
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
    "TimeOnly",
    "TimeSpan",
    "UUID",
];

/// `DateTime`, `Guid`: nothing extends them.
pub(super) fn is_closed(name: &str) -> bool {
    CLOSED.contains(&name)
}

pub(super) fn is_basic(name: &str) -> bool {
    BASIC.contains(&name)
}

/// Marks a number that may be missing: `Integer` beside `int`, `int?` in C#. It stands where a type argument would.
pub(super) const BOXED: &str = "boxed@";

/// `Order?` in C#, where `Order` is a `struct`.
pub(super) const MAYBE: &str = "maybe@";
/// Function types of Kotlin: `(Int) -> Unit`, `Order.(Int) -> Unit` that hands an order over as `this`, and each with `suspend`.
pub(super) const FUNS: [&str; 4] = ["fun", "fun@", "fun!", "fun@!"];

pub(super) fn is_fun(name: &str) -> bool {
    FUNS.contains(&name)
}

/// What `where T : struct` asks for.
pub(super) const VALUE: &str = "struct@";

pub(super) fn is_boxed(args: &[Ty]) -> bool {
    matches!(args, [Ty::Ext(name, _)] if &**name == BOXED)
}

/// Java's names of the types that stand for basic ones.
pub(super) fn boxes(name: &str) -> bool {
    matches!(
        name,
        "Boolean" | "Integer" | "Character" | "Long" | "Double" | "Float" | "Short" | "Byte"
    )
}

/// Java's types that need no import, where one with the same name inside another class would be written with that class.
pub(super) fn everywhere(name: &str) -> bool {
    boxes(name)
        || matches!(
            name,
            "String"
                | "Object"
                | "Class"
                | "Math"
                | "System"
                | "Thread"
                | "Number"
                | "Iterable"
                | "Runnable"
                | "Exception"
                | "RuntimeException"
        )
}

/// Library types whose constants and makers give the type itself: `TimeSpan.FromSeconds(3)`, `Instant.now()`, `Double.NaN`.
fn makes_itself(holder: &str, name: &str) -> bool {
    let number = NUMBERS.contains(&holder);
    match name {
        "MAX_VALUE" | "MIN_VALUE" | "MaxValue" | "MinValue" | "NaN" | "POSITIVE_INFINITY"
        | "NEGATIVE_INFINITY" | "PositiveInfinity" | "NegativeInfinity" | "Epsilon"
        | "MIN_NORMAL" => number || CLOSED.contains(&holder),
        "Zero" | "One" | "MinusOne" | "ZERO" | "ONE" | "TWO" | "TEN" | "Empty" | "Now"
        | "UtcNow" | "Today" | "NewGuid" | "now" | "randomUUID" | "fromString" | "valueOf"
        | "between" | "Parse" | "parse" | "ParseExact" => {
            number || CLOSED.contains(&holder) || matches!(holder, "BigDecimal" | "BigInteger")
        }
        "None" => holder == "CancellationToken",
        name => {
            let made =
                name.starts_with("From") || name.starts_with("of") || name.starts_with("Add");
            made && matches!(
                holder,
                "TimeSpan"
                    | "DateTime"
                    | "DateTimeOffset"
                    | "Duration"
                    | "Instant"
                    | "LocalDate"
                    | "LocalDateTime"
                    | "Optional"
            ) && holder != "Optional"
        }
    }
}

/// `MemoryStream` is a `Stream`, `ArrayList` a `List`, `Dictionary` an `IDictionary`: libraries name a type after what it is.
fn kind_of(given: &str, wanted: &str) -> bool {
    let bare = |name: &str| {
        let interface = name.strip_prefix('I');
        let interface = interface.filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase()));
        interface.map_or_else(|| name.to_owned(), str::to_owned)
    };
    let (given, wanted) = (bare(given), bare(wanted));
    if wanted.len() < 3 {
        return false;
    }
    if given == "Class" {
        return matches!(
            &*wanted,
            "Type" | "GenericDeclaration" | "AnnotatedElement" | "Serializable"
        );
    }
    let above = match &*given {
        "StreamReader" | "StringReader" if wanted == "TextReader" => true,
        "StreamWriter" | "StringWriter" if wanted == "TextWriter" => true,
        _ => matches!(&*wanted, "Throwable") && given.ends_with("Exception"),
    };
    above || given.ends_with(&wanted)
}

/// The type of `a + b`: the wider number, and at least an `int`.
pub(super) fn wider(left: Ty, right: Ty) -> Ty {
    let rank = |ty: &Ty| match ty {
        Ty::Ext(name, _) => NUMBERS.iter().position(|n| **n == **name),
        _ => None,
    };
    match (rank(&left), rank(&right)) {
        (Some(a), Some(b)) => {
            let int = NUMBERS.iter().position(|n| *n == "int").unwrap_or(0);
            Ty::ext(NUMBERS[a.max(b).max(int)], Vec::new())
        }
        _ => left.or(|| right),
    }
}

thread_local! {
    /// Kotlin turns no number into another by itself.
    static STRICT: Cell<bool> = const { Cell::new(false) };
}

/// Is it Kotlin that is being read?
pub(super) fn numbers_are_strict() -> bool {
    STRICT.get()
}

/// While it runs, no number stands for one of another type.
pub(super) fn with_strict_numbers<T>(run: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            STRICT.set(self.0);
        }
    }
    let _back = Back(STRICT.replace(true));
    run()
}

/// A whole number that is written out, which Kotlin takes for whichever type is asked for.
pub(super) const WHOLE: &str = "int#";

/// Can a library value of one type be given where another is asked for? `None` where it cannot.
pub(super) fn converts(given: &str, wanted: &str) -> Option<u32> {
    if given == "?" || wanted == "?" {
        return Some(0);
    }
    if wanted == "object" {
        return Some(1);
    }
    if given == WHOLE {
        return match wanted {
            "int" => Some(4),
            "long" => Some(3),
            "short" | "byte" => Some(2),
            "Number" | "Comparable" => Some(1),
            _ => None,
        };
    }
    // `java.lang.reflect.Type` is what a class is, and little else.
    if wanted == "Type" {
        return (given == "Class" || given.ends_with("Type")).then_some(2);
    }
    if wanted == "Appendable" {
        let writes = ["Writer", "PrintStream", "Builder", "Buffer", "Appendable"];
        return writes.iter().any(|w| given.ends_with(w)).then_some(2);
    }
    let rank = |name: &str| NUMBERS.iter().position(|n| *n == name);
    match (rank(given), rank(wanted)) {
        (Some(_), Some(_)) if STRICT.get() => return None,
        // The nearest wider number wins.
        (Some(a), Some(b)) => {
            // A character is a number, and no number a character without a cast.
            let signed = ["sbyte", "short", "int", "long"].contains(&given);
            if signed && ["ushort", "uint", "ulong", "byte"].contains(&wanted) {
                return (a < b).then_some(1); // a constant that is not below zero
            }
            return (a < b && wanted != "char").then(|| 3 - u32::from(b - a > 2));
        }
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
        ("Class", other) if !kind_of(given, other) => None,
        ("Type", _) if !matches!(wanted, "MemberInfo" | "Type") => None,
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
        // An interface of Java is none of the classes that fill it in.
        (
            "Iterable" | "Collection" | "List" | "Set" | "Map" | "Queue" | "Deque",
            "ArrayList" | "LinkedList" | "HashSet" | "LinkedHashSet" | "TreeSet" | "HashMap"
            | "LinkedHashMap" | "TreeMap" | "ArrayDeque" | "PriorityQueue" | "Vector" | "Stack",
        ) => None,
        // Items to go through are not yet being gone through.
        (given, "Iterator" | "ListIterator" | "Enumeration")
            if holds_items(given)
                && !matches!(given, "Iterator" | "ListIterator" | "Enumeration") =>
        {
            None
        }
        // What LINQ hands back can be gone through, and no more.
        (
            "IEnumerable" | "IOrderedEnumerable" | "IQueryable",
            "ICollection"
            | "IList"
            | "List"
            | "IReadOnlyList"
            | "IReadOnlyCollection"
            | "HashSet"
            | "ISet"
            | "Dictionary"
            | "IDictionary"
            | "Array",
        ) => None,
        // Nothing extends these, so only one of them can be given.
        (_, other) if CLOSED.contains(&other) => None,
        (given, wanted) if kind_of(given, wanted) => Some(3),
        // Which other library type extends which is not known here.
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
        name if is_fun(name) => args[..args.len().saturating_sub(1)].to_vec(),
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
        "Func" => args.last().cloned(),
        name if is_fun(name) => args.last().cloned(),
        "Expression" => match args {
            [Ty::Ext(inner, args)] => handed_back(inner, args),
            _ => None,
        },
        _ => None,
    }
}

/// Function types without a result.
pub(super) fn gives_nothing(name: &str) -> bool {
    matches!(
        name,
        "Action" | "Runnable" | "Consumer" | "BiConsumer" | "IntConsumer" | "ThreadStart"
    )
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
    if method == "getClass" && given.is_empty() {
        return Ty::ext("Class", vec![on.clone()]);
    }
    let Ty::Ext(name, args) = on else {
        return Ty::Unknown;
    };
    if makes_itself(name, method) {
        let boxed = method == "valueOf" && is_basic(name);
        return Ty::ext(
            name,
            boxed
                .then(|| Ty::ext(BOXED, Vec::new()))
                .into_iter()
                .collect(),
        );
    }
    match (&**name, method) {
        ("Optional", "isPresent" | "isEmpty") => return Ty::ext("bool", Vec::new()),
        ("Optional", "orElse" | "orElseThrow" | "orElseGet") => return first(args),
        ("OptionalInt", "getAsInt" | "orElse" | "orElseThrow") => {
            return Ty::ext("int", Vec::new())
        }
        ("OptionalLong", "getAsLong" | "orElse" | "orElseThrow") => {
            return Ty::ext("long", Vec::new())
        }
        ("OptionalDouble", "getAsDouble" | "orElse" | "orElseThrow") => {
            return Ty::ext("double", Vec::new())
        }
        ("OptionalInt" | "OptionalLong" | "OptionalDouble", "isPresent" | "isEmpty") => {
            return Ty::ext("bool", Vec::new())
        }
        (_, "asType") => return Ty::ext("TypeMirror", Vec::new()),
        ("Method" | "Field" | "Parameter", "getReturnType" | "getType" | "getDeclaringClass") => {
            return Ty::ext("Class", vec![Ty::Unknown])
        }
        ("Method" | "Field", "getGenericReturnType" | "getGenericType") => {
            return Ty::ext("Type", Vec::new())
        }
        ("bool" | "char", "valueOf") => return Ty::ext(name, vec![Ty::ext(BOXED, Vec::new())]),
        (_, "hashCode" | "GetHashCode") if given.is_empty() => return Ty::ext("int", Vec::new()),
        (
            "Class",
            "getEnclosingClass" | "getSuperclass" | "getComponentType" | "getDeclaringClass"
            | "asSubclass",
        ) => return Ty::ext("Class", vec![Ty::Unknown]),
        (_, "annotationType") => return Ty::ext("Class", vec![Ty::Unknown]),
        ("Class", "getName" | "getSimpleName" | "getCanonicalName" | "getPackageName") => {
            return Ty::ext("string", Vec::new())
        }
        ("Class", "getMethod" | "getDeclaredMethod") => return Ty::ext("Method", Vec::new()),
        ("Class", "getField" | "getDeclaredField") => return Ty::ext("Field", Vec::new()),
        ("Pattern", "compile") | ("Charset", "forName" | "defaultCharset") => {
            return Ty::ext(name, Vec::new())
        }
        (holder, "size") if holds_items(holder) || maps(holder) => {
            return Ty::ext("int", Vec::new())
        }
        (
            "StringBuilder" | "StringBuffer",
            "Append" | "AppendLine" | "AppendFormat" | "AppendJoin" | "Insert" | "Replace"
            | "Remove" | "Clear" | "append" | "insert" | "replace" | "reverse" | "deleteCharAt"
            | "delete",
        ) => return on.clone(),
        ("Enumerable", "Empty" | "Repeat" | "Range") => {
            return Ty::ext(
                "IEnumerable",
                vec![given.first().cloned().unwrap_or(Ty::Unknown)],
            )
        }
        (_, "toString" | "ToString") => return Ty::ext("string", Vec::new()),
        (
            "string",
            "repeat" | "replace" | "replaceAll" | "replaceFirst" | "substring" | "trim" | "strip"
            | "concat" | "format" | "join" | "valueOf" | "toLowerCase" | "toUpperCase" | "intern"
            | "Replace" | "Substring" | "Trim" | "Format" | "Join" | "Concat" | "ToLower"
            | "ToUpper" | "ToLowerInvariant" | "ToUpperInvariant" | "Insert" | "PadLeft"
            | "PadRight" | "TrimEnd" | "TrimStart" | "Remove",
        ) => return on.clone(),
        ("string" | "StringBuilder", "charAt") => return Ty::ext("char", Vec::new()),
        (
            "string" | "StringBuilder",
            "length"
            | "indexOf"
            | "lastIndexOf"
            | "IndexOf"
            | "LastIndexOf"
            | "compareToIgnoreCase",
        ) => return Ty::ext("int", Vec::new()),
        (
            "string",
            "equals" | "isEmpty" | "startsWith" | "endsWith" | "contains" | "StartsWith"
            | "EndsWith" | "Contains" | "Equals" | "matches",
        ) => return Ty::ext("bool", Vec::new()),
        ("string", "toCharArray" | "ToCharArray") => {
            return Ty::ext("[]", vec![Ty::ext("char", Vec::new())])
        }
        ("Set" | "List", "of" | "copyOf") | ("EnumSet", _)
            if !given.is_empty() || matches!(method, "of" | "noneOf") =>
        {
            let item = given
                .first()
                .filter(|_| &**name != "EnumSet")
                .cloned()
                .unwrap_or(Ty::Unknown);
            return Ty::ext(name, vec![item]);
        }
        ("Map", "of" | "ofEntries" | "copyOf") => {
            return Ty::ext("Map", vec![Ty::Unknown, Ty::Unknown])
        }
        ("Arrays", "asList") => {
            // `asList(names)` of a `String[]` has its items.
            let item = match given {
                [Ty::Ext(array, item)] if &**array == "[]" => first(item),
                _ => first(given),
            };
            return Ty::ext("List", vec![item]);
        }
        ("Convert", to) if to.starts_with("To") => {
            let made = match &to[2..] {
                "Int32" => "int",
                "Int64" => "long",
                "Double" => "double",
                "Decimal" => "decimal",
                "Boolean" => "bool",
                "String" | "Base64String" => "string",
                "Byte" => "byte",
                "Char" => "char",
                "Single" => "float",
                "Int16" => "short",
                "DateTime" => "DateTime",
                _ => return opaque(on),
            };
            return Ty::ext(made, Vec::new());
        }
        ("Task", "Delay" | "WhenAll" | "Yield") => return Ty::ext("Task", Vec::new()),
        ("string", "getBytes") => return Ty::ext("[]", vec![Ty::ext("byte", Vec::new())]),
        ("Class", "forName") => return Ty::ext("Class", vec![Ty::Unknown]),
        ("int", "parseInt" | "intValue") => return Ty::ext("int", Vec::new()),
        (_, "intValue" | "hashCode" | "GetHashCode" | "compareTo" | "CompareTo") => {
            return Ty::ext("int", Vec::new())
        }
        (_, "longValue") | ("long", "parseLong") => return Ty::ext("long", Vec::new()),
        (_, "doubleValue") | ("double", "parseDouble") => return Ty::ext("double", Vec::new()),
        _ => {}
    }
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
/// Names that many library types have too: that the project adds one of them says little about a value of a library.
pub(super) fn is_common(name: &str) -> bool {
    matches!(
        name,
        "Add"
            | "AddRange"
            | "Aggregate"
            | "All"
            | "Any"
            | "Append"
            | "Average"
            | "Cast"
            | "Close"
            | "Concat"
            | "Contains"
            | "Copy"
            | "CopyTo"
            | "Count"
            | "Distinct"
            | "ElementAt"
            | "Equals"
            | "Except"
            | "First"
            | "FirstOrDefault"
            | "Flush"
            | "ForEach"
            | "Format"
            | "Get"
            | "GetAttribute"
            | "GetCustomAttribute"
            | "GetCustomAttributes"
            | "GetEnumerator"
            | "GetString"
            | "GetType"
            | "GetValue"
            | "GroupBy"
            | "IndexOf"
            | "Insert"
            | "Invoke"
            | "Join"
            | "Last"
            | "LastOrDefault"
            | "Max"
            | "Min"
            | "OfType"
            | "OrderBy"
            | "Parse"
            | "Read"
            | "ReadAsync"
            | "Remove"
            | "RemoveAll"
            | "Replace"
            | "Reverse"
            | "Select"
            | "SelectMany"
            | "SequenceEqual"
            | "Set"
            | "SetValue"
            | "Single"
            | "Skip"
            | "Split"
            | "StartsWith"
            | "Sum"
            | "Take"
            | "ToArray"
            | "ToDictionary"
            | "ToList"
            | "ToString"
            | "Trim"
            | "TryAdd"
            | "TryGetValue"
            | "Union"
            | "Where"
            | "Write"
            | "WriteAsync"
            | "WriteLine"
            | "Zip"
    )
}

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
    if makes_itself(holder, name) {
        return Ty::ext(holder, Vec::new());
    }
    match (&**holder, name) {
        (holder, "TYPE") if is_basic(holder) => Ty::ext("Class", Vec::new()),
        ("string", "Empty") => on.clone(),
        ("CancellationTokenSource", "Token") => Ty::ext("CancellationToken", Vec::new()),
        ("TimeSpan" | "DateTime", "Ticks") => Ty::ext("long", Vec::new()),
        ("TimeSpan", name) if name.starts_with("Total") => Ty::ext("double", Vec::new()),
        ("StandardCharsets", _) => Ty::ext("Charset", Vec::new()),
        ("System", "out" | "err") => Ty::ext("PrintStream", Vec::new()),
        ("Task" | "ValueTask", "CompletedTask") => Ty::ext(holder, Vec::new()),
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
