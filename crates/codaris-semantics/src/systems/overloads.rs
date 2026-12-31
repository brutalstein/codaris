//! Functions of one name that only their arguments, `const`, a reference or the system they are for tell apart.

use super::tests::each;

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
