//! Functions of one name that only their arguments, `const`, a reference or the system they are for tell apart.

use super::tests::{each, told_apart};

/// Lines of the uses of each definition of a name, in the order in which they are written.
fn lines(path: &str, source: &str, name: &str) -> Vec<Vec<u32>> {
    let found = each(&[(path, source)], name);
    let line = |place: &String| place.rsplit(':').next().and_then(|n| n.parse().ok());
    let uses = |uses: Vec<String>| uses.iter().filter_map(line).collect();
    found.into_iter().map(|(_, all)| uses(all)).collect()
}

#[test]
fn java_boxed_values_null_lambdas_and_classes_choose() {
    let source = "class Out {
  void put(int one) {}
  void put(Integer one) {}
  void put(String one) {}
  void put(Object one) {}
  void run(Runnable job) {}
  void run(java.util.function.Function<String, String> job) {}
  void test(Integer boxed, String text, java.util.List<String> all) {
    put(3);
    put(boxed);
    put(text + 1);
    put(all);
    run(() -> {});
    run(x -> x);
  }
}
";
    assert_eq!(
        lines("Out.java", source, "put"),
        [vec![9], vec![10], vec![11], vec![12]]
    );
    assert_eq!(lines("Out.java", source, "run"), [[13], [14]]);
}

#[test]
fn sharp_nullable_values_and_type_arguments_choose() {
    let source = "class Out {
  void Put(int one) {}
  void Put(int? one) {}
  void Put(string one) {}
  void Make(string one) {}
  T Make<T>(string one) { return default; }
  void Test(int? maybe) {
    Put(3);
    Put(maybe);
    Put(\"a\");
    Make(\"a\");
    Make<int>(\"a\");
  }
}
";
    assert_eq!(lines("Out.cs", source, "Put"), [[8], [9], [10]]);
    assert_eq!(lines("Out.cs", source, "Make"), [[11], [12]]);
}

#[test]
fn kotlin_types_and_names_of_arguments_choose() {
    let source = "class Out {
  fun put(one: Int) {}
  fun put(one: String) {}
  fun put(all: List<String>) {}
  fun test(text: String) {
    put(3)
    put(text)
    put(listOf(text))
  }
}
";
    assert_eq!(lines("Out.kt", source, "put"), [[6], [7], [8]]);
}

#[test]
fn cpp_const_and_references_choose() {
    let source = "struct Row { int size() const; };
struct Shelf {
  Row &at(int n) { return row; }
  const Row &at(int n) const { return row; }
  void add(const Row &one) {}
  void add(Row &&one) {}
  Row row;
  int sum() const { return at(1).size(); }
  void fill() { at(2); }
};
void test(Shelf &open, const Shelf &shut, Row row) {
  open.at(1);
  shut.at(1);
  open.add(row);
  open.add(Row());
  open.add(std::move(row));
  for (const auto &one : std::vector<Shelf>()) { one.at(3); }
}
";
    assert_eq!(lines("a.cpp", source, "at"), [vec![9, 12], vec![8, 13, 17]]);
    assert_eq!(lines("a.cpp", source, "add"), [vec![14], vec![15, 16]]);
}

#[test]
fn cpp_a_deleted_function_and_a_wrong_lambda_are_not_meant() {
    let source = "struct Server {
  using Handler = std::function<void(int)>;
  using Reader = std::function<void(int, int)>;
  void get(Handler run) {}
  void get(Reader run) {}
  void root() const & {}
  void root() const && = delete;
};
void test(Server server) {
  server.get([](int a) {});
  server.get([](int a, int b) {});
  server.root();
}
";
    assert_eq!(lines("a.cpp", source, "get"), [[10], [11]]);
    assert_eq!(lines("a.cpp", source, "root"), [vec![12], vec![]]);
}

#[test]
fn cpp_names_that_the_build_sets_still_choose() {
    let source = "#define CHAR_TYPE char
#define STR(x) x
typedef CHAR_TYPE char_t;
struct Row {
  void name(const char_t *text) {}
#ifdef HAS_VIEW
  void name(view_t text) {}
#endif
  void name(int id) {}
};
void test(Row row) {
  row.name(\"a\");
  row.name(STR(\"a\"));
  row.name(3);
}
";
    assert_eq!(
        lines("a.cpp", source, "name"),
        [vec![12, 13], vec![], vec![14]]
    );
}

#[test]
fn cpp_macros_that_open_a_block_hide_nothing() {
    let source = "namespace app {
void run() {
  TRY { stop(); }
  CATCH_ANY { again(); }
}
int stop(Row one = {}) { return 1; }
void again() { stop(); }
}
";
    assert_eq!(lines("a.cpp", source, "stop"), [[3, 7]]);
    assert_eq!(lines("a.cpp", source, "again"), [[4]]);
}

#[test]
fn rust_an_impl_for_a_reference_is_not_the_one_for_the_value() {
    let source = "trait Walk { fn walk(self); }
impl<T> Walk for Vec<T> { fn walk(self) {} }
impl<'a, T> Walk for &'a Vec<T> { fn walk(self) {} }
impl<'a, T> Walk for &'a mut Vec<T> { fn walk(self) {} }
fn test(own: Vec<u8>, lent: &Vec<u8>) {
    own.walk();
    lent.walk();
    let mut new = vec![1];
    (&mut new).walk();
    new.walk();
}
";
    assert_eq!(
        lines("src/lib.rs", source, "walk"),
        [vec![], vec![6, 10], vec![7], vec![9]]
    );
}

#[test]
fn a_function_for_this_system_is_meant_and_the_other_is_still_found() {
    let source = "#[cfg(windows)]
fn open() {}
#[cfg(not(windows))]
fn open() {}
fn run() { open(); }
";
    let files = super::tests::files(&[("src/lib.rs", source)]);
    let mut systems = super::Systems::default().renew(&files);
    let here = if cfg!(windows) { 2 } else { 4 };
    let run = super::tests::one(&systems, "run");
    let to = systems.inside(run, &files).remove(0).to;
    let at: Vec<u32> = to.into_iter().map(|def| systems.place(def).1).collect();
    assert_eq!(at, [here]);
    // Whoever changes either of them learns of the call.
    assert_eq!(lines("src/lib.rs", source, "open"), [[5], [5]]);
}

#[test]
fn sharp_the_value_an_extension_is_called_on_chooses_too() {
    let source = "static class Words {
  public static string Say(this int one, bool loud = false) { return \"\"; }
  public static string Say(this double one, bool loud = false) { return \"\"; }
  public static string Say(this DateOnly one) { return \"\"; }
  public static string Say<T>(this T one) where T : struct, Enum { return \"\"; }
  public static string Say(this TimeSpan one, int exact, bool loud = false) { return \"\"; }
  public static string Say(this TimeSpan one, bool loud = false) { return \"\"; }
}
enum Color { Red }
class Test {
  void Run(DateOnly day, Color color, TimeSpan span) {
    3.Say();
    2.5.Say(true);
    day.Say();
    color.Say();
    span.Say(loud: true);
    span.Say(3);
  }
}
";
    assert_eq!(
        lines("Out.cs", source, "Say"),
        [[12], [13], [14], [15], [17], [16]]
    );
}

#[test]
fn sharp_conversions_and_type_parameters_choose_as_the_compiler_does() {
    let source = "class Layout {
  public static implicit operator Layout(string text) { return null; }
}
class Log {
  void Check(Layout layout, string wanted) {}
  void Check(int one, string wanted) {}
  void Put(string text) {}
  void Put(object any) {}
  void Put<T>(T any) {}
  void Later(Order one, CancellationToken stop = default) {}
  void Later(Order one, Action<Order> job, CancellationToken stop = default) {}
  void Test(Order order) {
    Check(\"a\", \"b\");
    Put(\"a\");
    Put(order);
    Later(order, o => { });
    Later(order);
  }
}
class Order {}
";
    assert_eq!(lines("Log.cs", source, "Check"), [vec![13], vec![]]);
    assert_eq!(lines("Log.cs", source, "Put"), [vec![14], vec![], vec![15]]);
    assert_eq!(lines("Log.cs", source, "Later"), [[17], [16]]);
}

#[test]
fn sharp_a_private_type_of_a_parent_is_not_handed_down() {
    let source = "class Logger { public void Info() {} }
class Base { private class Logger { public void Info() {} } }
class Test : Base {
  Logger log = new Logger();
  void Run() { log.Info(); }
}
";
    assert_eq!(lines("Test.cs", source, "Info"), [vec![5], vec![]]);
}

#[test]
fn java_what_a_function_returns_tells_what_its_lambda_takes() {
    let source = "class Shelf extends java.util.ArrayList<String> {
  Shelf() {}
  Shelf(int size) {}
  Shelf(java.util.List<String> all) {}
  void put(Integer one) {}
  void put(String one) {}
  java.util.function.Predicate<String> test() { return one -> { put(one); return true; }; }
  Shelf copy() { return new Shelf(size()); }
}
";
    assert_eq!(lines("Shelf.java", source, "put"), [vec![], vec![7]]);
    let makers = lines("Shelf.java", source, "Shelf");
    assert!(makers.contains(&vec![8]), "{makers:?}");
}

#[test]
fn kotlin_functions_that_wait_are_others() {
    let source = "interface Raise<E>
typealias Effect<E, A> = suspend Raise<E>.() -> A
typealias Eager<E, A> = Raise<E>.() -> A
fun <E, A> Effect<E, A>.get(): A = TODO()
fun <E, A> Eager<E, A>.get(): A = TODO()
suspend fun <E, A> Effect<E, A>.go(): A = get()
fun <E, A> Eager<E, A>.go(): A = get()
fun <A, B, R> ((A, B) -> R).curried(): (A) -> (B) -> R = TODO()
fun <A, B, C, R> ((A, B, C) -> R).curried(): (A) -> (B) -> (C) -> R = TODO()
fun <A, B, R> ((A) -> (B) -> R).flat(): (A, B) -> R = TODO()
fun <A, B, C, R> ((A) -> (B) -> (C) -> R).flat(): (A, B, C) -> R = TODO()
fun test() {
  val two = { a: String, b: String -> a + b }
  two.curried().flat()
  val three = { a: String, b: String, c: String -> a + b + c }
  three.curried().flat()
}
";
    assert_eq!(lines("Out.kt", source, "get"), [[6], [7]]);
    assert_eq!(lines("Out.kt", source, "curried"), [[14], [16]]);
    assert_eq!(lines("Out.kt", source, "flat"), [[14], [16]]);
}

#[test]
fn rust_types_of_one_block_are_not_those_of_the_next() {
    let source = "type Outcome<T, E = Failure> = Result<T, E>;
struct Failure;
impl Failure { fn code(&self) {} }
fn fails() -> Outcome<()> { Err(Failure) }
fn one() {
    struct Foo;
    impl Foo { fn new() -> Self { Foo } }
    Foo::new();
}
fn two() {
    struct Foo;
    impl Foo { fn new() -> Self { Foo } }
    Foo::new();
    fails().unwrap_err().code();
}
";
    // In the order of their places as text: line 12 before line 7.
    assert_eq!(lines("src/lib.rs", source, "new"), [[13], [8]]);
    assert_eq!(lines("src/lib.rs", source, "code"), [[14]]);
}

#[test]
fn go_a_dot_import_needs_no_name() {
    let all = [
        ("go.mod", "module example.com/log\n"),
        ("log.go", "package log\n\nfunc New() *Log { return nil }\n\ntype Log struct{}\n\nfunc (l *Log) Info() {}\n"),
        (
            "log_test.go",
            "package log_test\n\nimport . \"example.com/log\"\n\nfunc test() {\n\tl := New()\n\tl.Info()\n}\n",
        ),
    ];
    told_apart(&all, "New", &[("log.go:3", &["log_test.go:6"])]);
    told_apart(&all, "Info", &[("log.go:7", &["log_test.go:7"])]);
}

#[test]
fn cpp_test_macros_are_functions_with_the_members_of_their_fixture() {
    let source = "class ShelfTest : public testing::Test {
 protected:
  void Fill(int n) {}
  Shelf shelf_;
};
TEST_F(ShelfTest, Opens) {
  Fill(3);
  Helper();
}
void Helper() {}
";
    assert_eq!(lines("shelf_test.cc", source, "Fill"), [[7]]);
    assert_eq!(lines("shelf_test.cc", source, "Helper"), [[8]]);
}

#[test]
fn c_a_definition_for_another_system_is_found_by_its_callers_too() {
    let away = match cfg!(windows) {
        true => "src/unix/fs.c",
        false => "src/win/fs.c",
    };
    let near = match cfg!(windows) {
        true => "src/win/fs.c",
        false => "src/unix/fs.c",
    };
    let body = "int fs_open(int n) { return n; }\n";
    let all = [
        (away, body),
        (near, body),
        (
            "src/core.c",
            "int fs_open(int n);\nint run(void) { return fs_open(1); }\n",
        ),
    ];
    let found = each(&all, "fs_open");
    let uses = |path: &str| {
        let own = found.iter().filter(|(at, _)| at.starts_with(path));
        own.flat_map(|(_, uses)| uses.clone()).collect::<Vec<_>>()
    };
    assert_eq!(uses(near), ["src/core.c:2"], "{found:?}");
    // Who asks for the one of the other system is told who would call it there.
    assert_eq!(uses(away), ["src/core.c:2"], "{found:?}");
}

#[test]
fn kotlin_a_companion_can_be_of_the_type_it_stands_in() {
    let source = "sealed class Format(val size: Int) {
  companion object Default : Format(3)
  fun write(text: String) {}
}
open class Left { companion object : Right() }
open class Right { companion object : Left() }
fun test(format: Format) {
  format.write(\"a\")
  Format.write(\"a\")
  format.missing(1)
  Left.missing(1)
}
";
    assert_eq!(lines("Out.kt", source, "write"), [[8, 9]]);
}

#[test]
fn kotlin_two_functions_each_have_a_class_of_one_name() {
    let source = "open class Base { fun run() {} }
fun one() {
  class Own : Base()
  Own().run()
}
fun two() {
  class Own : Base()
  Own().run()
}
";
    assert_eq!(lines("a.kt", source, "Own"), [vec![4], vec![8]]);
}

#[test]
fn kotlin_numbers_stay_what_they_are() {
    let source = "fun put(a: Long, b: Int) {}
fun put(a: Int, b: Long) {}
fun low(a: Byte) {}
fun low(a: String) {}
infix fun Byte.and(b: Int): Int = toInt() and b
fun test(a: Int, b: Long, c: Byte) {
  put(a, b)
  put(b, a)
  low(0x42)
  low(a.toByte())
  c and a
  a and a
}
";
    assert_eq!(lines("a.kt", source, "put"), [vec![8], vec![7]]);
    assert_eq!(lines("a.kt", source, "low"), [vec![9, 10], vec![]]);
    assert_eq!(lines("a.kt", source, "and"), [vec![11]]);
}

#[test]
fn kotlin_what_may_be_left_out_is_said_once() {
    let source = "interface Sink { fun write(a: ByteArray, from: Int = 0, to: Int = a.size) }
class Buffer : Sink { override fun write(a: ByteArray, from: Int, to: Int) {} }
fun Sink.write(a: java.nio.ByteBuffer) {}
fun test(b: Buffer) { b.write(ByteArray(3)) }
";
    assert_eq!(lines("a.kt", source, "write"), [vec![], vec![4], vec![]]);
}

#[test]
fn kotlin_some_functions_are_there_for_others() {
    let source = "class Date
@LowPriorityInOverloadResolution
fun go(a: Date) {}
fun <T> go(a: T) {}
@Deprecated(\"\", level = DeprecationLevel.HIDDEN)
fun Date.plus(n: Int) {}
fun Date.plus(n: Long) {}
fun test(a: Date) {
  go(a)
  a.plus(3)
}
";
    assert_eq!(lines("a.kt", source, "go"), [vec![], vec![9]]);
    assert_eq!(lines("a.kt", source, "plus"), [vec![], vec![10]]);
}

#[test]
fn kotlin_an_object_is_built_by_what_is_around_it() {
    let source = "open class Base(a: Int)
fun make(): Int = 1
fun test() = object : Base(make()) {
  val one = make()
  fun two() = make()
}
";
    assert_eq!(lines("a.kt", source, "make"), [vec![3, 4, 5]]);
}

#[test]
fn kotlin_type_arguments_rule_out() {
    let source = "class Id<T>
open class Expr<T>
class Column<T> : Expr<T>()
infix fun <T> Expr<T>.eq(a: T) {}
infix fun <T, E : Id<T>> Expr<E>.eq(a: T) {}
fun test(a: Column<String>, b: Column<Id<Int>>) {
  a eq \"x\"
}
";
    assert_eq!(lines("a.kt", source, "eq"), [vec![7], vec![]]);
}

#[test]
fn csharp_type_arguments_and_tasks_choose() {
    let source = "using System; using System.Collections.Generic; using System.Threading.Tasks;
class Parser {
  public object Parse<T>(string a) { return null; }
  public object Parse(string a, params Type[] all) { return null; }
  public void Run(Func<int, Task> job) {}
  public void Run<R>(Func<int, Task<R>> job) {}
}
static class More {
  public static object Parse<A, B>(this Parser one, string a) { return null; }
  public static object Ok<T>(T one) { return null; }
  public static object Ok<T>(IEnumerable<T> all) { return null; }
}
class Test {
  static Task Plain() { return null; }
  static Task<int> Value() { return null; }
  void Go(Parser one, IEnumerable<int> all) {
    one.Parse<int, long>(\"a\");
    one.Parse<int>(\"a\");
    one.Parse(\"a\", typeof(int));
    one.Run(_ => Plain());
    one.Run(_ => Value());
    More.Ok(all);
    More.Ok(3);
    Each(own => own.Run(_ => Value()));
    void Each(Action<Parser> then) {}
  }
  public static implicit operator int(Test a) { Plain(); return 1; }
  ~Test() { Plain(); }
}
";
    assert_eq!(
        lines("a.cs", source, "Parse"),
        [vec![18], vec![19], vec![17]]
    );
    assert_eq!(lines("a.cs", source, "Run"), [vec![20], vec![21, 24]]);
    assert_eq!(lines("a.cs", source, "Ok"), [vec![23], vec![22]]);
    assert_eq!(lines("a.cs", source, "Plain"), [vec![20, 27, 28]]);
}

#[test]
fn rust_the_form_of_an_argument_chooses_the_impl() {
    let source = "struct Row;
impl From<Vec<u8>> for Row { fn from(a: Vec<u8>) -> Row { Row } }
impl<'a> From<&'a [u8]> for Row { fn from(a: &'a [u8]) -> Row { Row } }
fn test(s: String) {
    let a = Row::from(vec![1]);
    let b = Row::from(s.as_bytes());
}
fn bound<T: AsRef<[u8]>>(s: T) { let a = Row::from(s.as_ref()); }
trait Area { fn area(&self) -> u8; fn is_ascii(&self) -> bool; }
impl Area for Row { fn area(&self) -> u8 { 1 } fn is_ascii(&self) -> bool { true } }
impl Area for u8 { fn area(&self) -> u8 { 1 } fn is_ascii(&self) -> bool { true } }
fn shapes(n: u8) { Area::area(&Row); Area::area(&n); n.is_ascii(); }
";
    let all = [
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        ("src/lib.rs", source),
    ];
    let of = |name| -> Vec<Vec<u32>> {
        let found = each(&all, name).into_iter();
        let line = |place: &String| place.rsplit(':').next().and_then(|n| n.parse().ok());
        found
            .map(|(_, all)| all.iter().filter_map(line).collect())
            .collect()
    };
    assert_eq!(of("from"), [vec![5], vec![6, 8]]);
    assert_eq!(of("area"), [vec![12], vec![12], vec![]]);
    assert_eq!(of("is_ascii").concat(), Vec::<u32>::new());
}

#[test]
fn rust_many_globs_do_not_hide_a_crate() {
    let test = "fn a() { use app::Kind::*; }
fn b() { use app::Kind::*; }
fn c() { use app::Kind::*; }
fn d() { use app::Kind::*; }
fn e() { app::Item::new(); }
";
    let all = [
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        (
            "src/lib.rs",
            "pub enum Kind { A }\npub struct Item;\nimpl Item { pub fn new() -> Item { Item } }\n",
        ),
        ("tests/all.rs", test),
    ];
    told_apart(&all, "new", &[("src/lib.rs:3", &["tests/all.rs:5"])]);
}

#[test]
fn rust_a_child_module_does_not_hide_a_function_of_its_name() {
    let parser = "use crate::write::*;
#[cfg(loom)]
use crate::other::save;
#[cfg(not(loom))]
use crate::write::save;
fn test() { put(); save(); }
mod put { use super::*; }
";
    let all = [
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        ("src/lib.rs", "mod write;\nmod other;\nmod parser;\n"),
        ("src/write.rs", "pub fn put() {}\npub fn save() {}\n"),
        ("src/other.rs", "pub fn save() {}\n"),
        ("src/parser.rs", parser),
    ];
    told_apart(&all, "put", &[("src/write.rs:1", &["src/parser.rs:6"])]);
    let saves = [
        ("src/other.rs:1", &[][..]),
        ("src/write.rs:2", &["src/parser.rs:6"]),
    ];
    told_apart(&all, "save", &saves);
}

#[test]
fn c_a_header_that_the_build_makes_hides_no_function() {
    let test = "#include \"kit.h\"\nint main(void) { return kit_open(); }\n";
    let all = [
        (
            "kit_open.c",
            "#include \"kit_open.h\"\nint kit_open(void) { return 1; }\n",
        ),
        ("kit_open.h", "int kit_open(void);\n"),
        ("tests/one.c", test),
    ];
    told_apart(&all, "kit_open", &[("kit_open.c:2", &["tests/one.c:2"])]);
    let other = "#include <kit.h>\nint main(void) { return kit_open(); }\n";
    let all = [all[0], all[1], ("tests/one.c", other)];
    told_apart(&all, "kit_open", &[("kit_open.c:2", &["?tests/one.c:2"])]);
}
