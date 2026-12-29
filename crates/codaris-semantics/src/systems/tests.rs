//! What a call in Rust or Go is bound to, and what is left open.

use super::*;

struct Files(BTreeMap<String, String>);

impl Source for Files {
    fn paths(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
    fn version(&self, path: &str) -> Option<String> {
        self.0.get(path).cloned()
    }
}

fn files(all: &[(&str, &str)]) -> Files {
    let all = all.iter().map(|(p, t)| ((*p).to_owned(), (*t).to_owned()));
    Files(all.collect())
}

fn one(systems: &Systems, symbol: &str) -> Def {
    let found = match symbol.rsplit_once('.') {
        Some((owner, name)) => systems.named(name, Some(owner), None),
        None => systems.named(symbol, None, None),
    };
    assert_eq!(found.len(), 1, "{symbol}: {found:?}");
    found[0]
}

/// `path:line` of each use, with `?` where the target is not known and `~` where it is chosen at run time.
fn uses(systems: &mut Systems, files: &Files, symbol: &str) -> Vec<String> {
    let def = one(systems, symbol);
    let found = systems.uses(def, files).into_iter().map(|u| {
        let mark = match (u.bound, u.through) {
            (Bound::Unknown, _) => "?",
            (_, Some(_)) => "~",
            _ => "",
        };
        format!("{mark}{}:{}", u.path, u.line)
    });
    found.collect()
}

fn check(all: &[(&str, &str)], symbol: &str, wanted: &[&str]) {
    let files = files(all);
    let mut systems = Systems::default().renew(&files);
    assert_eq!(uses(&mut systems, &files, symbol), wanted, "{symbol}");
}

const CARGO: (&str, &str) = ("Cargo.toml", "[package]\nname = \"app\"\n");

#[test]
fn rust_methods_of_one_name_are_told_apart_by_their_receiver() {
    let main = "\
struct A;
struct B;
impl A { fn new() -> Self { A } fn go(&self) {} }
impl B { fn new() -> Self { B } fn go(&self) {} }
fn run(b: &B) {
    let a = A::new();
    a.go();
    b.go();
    let pair = (A::new(), B::new());
    pair.1.go();
}
";
    let all = [CARGO, ("src/main.rs", main)];
    check(&all, "A.go", &["src/main.rs:7"]);
    check(&all, "B.go", &["src/main.rs:8", "src/main.rs:10"]);
}

#[test]
fn rust_follows_modules_renames_and_re_exports() {
    let all = [
        CARGO,
        ("src/lib.rs", "mod deep;\nmod user;\npub use deep::work as labour;\n"),
        ("src/deep/mod.rs", "pub mod inner;\npub use self::inner::work;\n"),
        ("src/deep/inner.rs", "pub fn work() {}\n"),
        (
            "src/user.rs",
            "use crate::labour;\nuse super::deep::inner as i;\nfn a() { labour(); }\nfn b() { i::work(); }\nfn work() {}\nfn c() { work(); }\n",
        ),
    ];
    let files = files(&all);
    let mut systems = Systems::default().renew(&files);
    let inner = systems.named("work", None, Some("src/deep/inner.rs"))[0];
    let lines: Vec<u32> = systems
        .uses(inner, &files)
        .into_iter()
        .filter(|u| u.path == "src/user.rs" && u.kind == Use::Call)
        .map(|u| u.line)
        .collect();
    assert_eq!(lines, [3, 4]);
}

#[test]
fn rust_types_flow_through_fields_results_and_closures() {
    let main = "\
struct Item { size: usize }
impl Item { fn weigh(&self) -> usize { self.size } }
struct Shelf { items: Vec<Item>, first: Option<Item> }
impl Shelf {
    fn best(&self) -> Result<&Item, String> { self.first.as_ref().ok_or(String::new()) }
}
fn total(shelf: &Shelf) -> Result<usize, String> {
    let mut sum = shelf.best()?.weigh();
    for item in &shelf.items {
        sum += item.weigh();
    }
    if let Some(first) = &shelf.first { sum += first.weigh(); }
    sum += shelf.items.iter().map(|i| i.weigh()).sum::<usize>();
    sum += shelf.items.iter().map(Item::weigh).sum::<usize>();
    Ok(sum)
}
";
    let all = [CARGO, ("src/main.rs", main)];
    let lines = [8, 10, 12, 13, 14].map(|l| format!("src/main.rs:{l}"));
    check(&all, "Item.weigh", &lines.each_ref().map(String::as_str));
}

#[test]
fn rust_calls_inside_macros_are_seen() {
    let main = "\
fn depth() -> usize { 1 }
fn main() {
    println!(\"{}\", depth());
    assert_eq!(depth(), 1);
    let _ = vec![depth(), 2];
    report!().with(depth()).end();
}
";
    let all = [CARGO, ("src/main.rs", main)];
    check(
        &all,
        "depth",
        &[
            "src/main.rs:3",
            "src/main.rs:4",
            "src/main.rs:5",
            "src/main.rs:6",
        ],
    );
}

#[test]
fn rust_a_call_on_a_trait_may_reach_each_implementation() {
    let main = "\
trait Draw { fn draw(&self); fn twice(&self) { self.draw(); self.draw() } }
struct Dot;
struct Bar;
impl Draw for Dot { fn draw(&self) {} }
impl Draw for Bar { fn draw(&self) {} }
fn all(shapes: &[Box<dyn Draw>]) { for s in shapes { s.draw(); } }
fn any<T: Draw>(t: T) { t.draw(); }
fn dot() { Dot.draw(); }
";
    let all = [CARGO, ("src/main.rs", main)];
    let through = [
        "~src/main.rs:1",
        "~src/main.rs:1",
        "~src/main.rs:6",
        "~src/main.rs:7",
    ];
    check(&all, "Bar.draw", &through);
    check(
        &all,
        "Dot.draw",
        &[&through[..], &["src/main.rs:8"]].concat(),
    );
    let files = files(&all);
    let systems = Systems::default().renew(&files);
    let kinds = systems.implementors(one(&systems, "Draw"));
    let names: Vec<String> = kinds.iter().map(|d| systems.qualified(*d)).collect();
    assert_eq!(names, ["Dot", "Bar"]);
}

#[test]
fn rust_an_unknown_receiver_is_not_matched_by_name() {
    let main = "\
struct Tape;
impl Tape { fn rewind(&self) {} }
fn f(x: other::Thing) { x.part().rewind(); }
fn g(v: Vec<u8>) { v.len(); }
struct Own;
impl Own { fn len(&self) -> usize { 0 } }
";
    let all = [CARGO, ("src/main.rs", main)];
    check(&all, "Tape.rewind", &["?src/main.rs:3"]);
    // The length of a `Vec` is a call that leaves the project, not an open one.
    check(&all, "Own.len", &[]);
}

const MOD: (&str, &str) = ("go.mod", "module example.com/app\n\ngo 1.22\n");

#[test]
fn go_methods_are_told_apart_by_their_receiver() {
    let main = "\
package main

type A struct{}
type B struct{}

func (a *A) Go() {}
func (b B) Go()  {}
func NewA() (*A, error) { return &A{}, nil }

func main() {
	a, err := NewA()
	_ = err
	a.Go()
	for _, b := range []B{{}} {
		b.Go()
	}
	byName := map[string]*A{}
	byName[\"x\"].Go()
}
";
    let all = [MOD, ("main.go", main)];
    check(&all, "A.Go", &["main.go:13", "main.go:18"]);
    check(&all, "B.Go", &["main.go:15"]);
}

#[test]
fn go_follows_packages_and_embedded_types() {
    let all = [
        MOD,
        (
            "store/store.go",
            "package store\n\ntype Base struct{}\n\nfunc (b *Base) Close() {}\n\nfunc Open() *Base { return &Base{} }\n",
        ),
        (
            "main.go",
            "package main\n\nimport st \"example.com/app/store\"\n\ntype File struct {\n\t*st.Base\n}\n\nfunc main() {\n\tst.Open().Close()\n\tf := File{}\n\tf.Close()\n\tdefer f.Base.Close()\n}\n",
        ),
        ("other/open.go", "package other\n\nfunc Open() {}\n\nfunc use() { Open() }\n"),
    ];
    check(
        &all,
        "Base.Close",
        &["main.go:10", "main.go:12", "main.go:13"],
    );
    let files = files(&all);
    let mut systems = Systems::default().renew(&files);
    let open = systems.named("Open", None, Some("store/store.go"))[0];
    let found = systems.uses(open, &files);
    let places: Vec<_> = found.iter().map(|u| (u.path.as_str(), u.line)).collect();
    assert_eq!(places, [("main.go", 10)]);
}

#[test]
fn go_a_call_on_an_interface_may_reach_each_type_that_has_its_methods() {
    let main = "\
package main

type Shape interface{ Area() int }
type Square struct{}
type Half struct{}

func (Square) Area() int { return 1 }
func (Half) Area(x int) int { return x }

func sum(all []Shape) (n int) {
	for _, s := range all {
		n += s.Area()
	}
	return
}
";
    let all = [MOD, ("main.go", main)];
    check(&all, "Square.Area", &["~main.go:12"]);
    // Another signature does not implement the interface.
    check(&all, "Half.Area", &[]);
}

#[test]
fn an_edit_is_taken_in_and_other_files_stay_bound() {
    let mut files = files(&[
        CARGO,
        ("src/main.rs", "mod a;\nfn main() { a::one(); }\n"),
        ("src/a.rs", "pub fn one() {}\npub fn two() { one(); }\n"),
    ]);
    let mut systems = Systems::default().renew(&files);
    let before = uses(&mut systems, &files, "one");
    assert_eq!(before, ["src/a.rs:2", "src/main.rs:2"]);
    // Only a body changes: the call in it is gone, the one in the other file is not.
    let text = "pub fn one() {}\n\npub fn two() { }\n";
    files.0.insert("src/a.rs".into(), text.into());
    let mut systems = systems.renew(&files);
    assert_eq!(uses(&mut systems, &files, "one"), ["src/main.rs:2"]);
    // A definition goes away, and with it what was bound to it.
    files
        .0
        .insert("src/a.rs".into(), "pub fn two() {}\n".into());
    let systems = systems.renew(&files);
    assert!(systems.named("one", None, None).is_empty());
    files.0.insert("src/a.rs".into(), text.into());
    let mut systems = systems.renew(&files);
    assert_eq!(uses(&mut systems, &files, "one"), ["src/main.rs:2"]);
}

#[test]
fn a_way_prefers_steps_without_a_choice() {
    let main = "\
trait Step { fn step(&self); }
struct S;
impl Step for S { fn step(&self) { end(); } }
fn end() {}
fn middle(s: &S) { s.step(); }
fn start(d: &dyn Step, s: &S) { d.step(); middle(s); }
fn alone(d: &dyn Step) { d.step(); }
";
    let files = files(&[CARGO, ("src/main.rs", main)]);
    let mut systems = Systems::default().renew(&files);
    let names = |systems: &mut Systems, from: &str| {
        let (from, to) = (one(systems, from), one(systems, "end"));
        let (way, capped) = systems.way(from, &[to], 8, 100, &files);
        assert!(!capped);
        let way = way.unwrap_or_default().into_iter();
        way.map(|(_, usage, to)| (systems.qualified(to), usage.through.is_some()))
            .collect::<Vec<_>>()
    };
    let sure = [("middle", false), ("S.step", false), ("end", false)];
    let sure = sure.map(|(n, d)| (n.to_owned(), d));
    assert_eq!(names(&mut systems, "start"), sure);
    let chosen = [("S.step".to_owned(), true), ("end".to_owned(), false)];
    assert_eq!(names(&mut systems, "alone"), chosen);
}

#[test]
fn broken_and_deeply_nested_files_do_no_harm() {
    let deep = format!("fn f() {{ {}1{} }}", "(".repeat(5000), ")".repeat(5000));
    let all = [
        CARGO,
        MOD,
        (
            "src/main.rs",
            "fn ok() {}\nfn main() { ok(); let x = ; ok( }\nimpl {",
        ),
        ("src/deep.rs", deep.as_str()),
        ("a.go", "package\nfunc ( {}\nfunc f() { f( }"),
        ("empty.go", ""),
        (
            "loop.rs",
            "use self::a as b;\nuse self::b as a;\nfn g() { a(); }\ntype T = T;\n",
        ),
    ];
    let files = files(&all);
    let mut systems = Systems::default().renew(&files);
    for def in systems.functions() {
        systems.uses(def, &files);
        systems.inside(def, &files);
    }
}

#[test]
fn rust_an_import_may_pass_by_the_module_it_stands_in() {
    let flags =
        "pub use crate::flags::{hi::Args, low::{make as make_low, low}};\nmod hi;\nmod low;\n";
    let all = [
        CARGO,
        ("src/main.rs", "mod flags;\nuse crate::flags::Args;\nfn a(x: &Args) { x.quit(); }\nfn b() { flags::make_low(); }\nfn c() { flags::low(); }\n"),
        ("src/flags/mod.rs", flags),
        ("src/flags/hi.rs", "pub struct Args { quit: bool }\nimpl Args { pub fn quit(&self) {} }\n"),
        ("src/flags/low.rs", "pub fn make() {}\npub fn low() {}\n"),
    ];
    check(&all, "Args.quit", &["src/main.rs:3"]);
    check(&all, "make", &["src/main.rs:4"]);
    // A function named like the module it is written in.
    check(&all, "low", &["src/main.rs:5"]);
}

#[test]
fn go_table_tests_and_explicit_type_arguments() {
    let main = "\
package main

type Flag struct{ Name string }

func (f Flag) String() string { return f.Name }

type Box[T any] struct{ item T }

func (b *Box[T]) Get() T { return b.item }

func NewBox[T any, C any](x T) *Box[T] { return &Box[T]{x} }

func As[T any](v any) (t T) { return }

func main() {
	tests := []struct {
		name string
		flag Flag
	}{{\"a\", Flag{}}}
	for _, tt := range tests {
		run(func() { _ = tt.flag.String() })
	}
	NewBox[Flag, int](Flag{}).Get().String()
	As[Flag](1).String()
	type local struct{ f Flag }
	l := local{}
	l.f.String()
	Make(Flag{}).Get().String()
}

var Make = NewBox[Flag, int]

func run(f func()) { f() }
";
    let all = [MOD, ("main.go", main)];
    let lines = [
        "main.go:21",
        "main.go:23",
        "main.go:24",
        "main.go:27",
        "main.go:28",
    ];
    check(&all, "Flag.String", &lines);
    check(&all, "NewBox", &["main.go:23", "main.go:31"]);
    check(&all, "As", &["main.go:24"]);
}

#[test]
fn rust_the_value_of_an_own_macro_has_a_type() {
    let main = "\
struct A;
struct B;
impl A { fn go(&self) {} }
impl B { fn go(&self) {} }
macro_rules! first {
    (@pick $x:ident) => { $x };
    ($x:ident $(, $rest:ident)*) => {{ first!(@pick $x) }};
}
macro_rules! open { ($e:expr) => { match $e { Ok(v) => v, Err(_) => panic!() } }; }
macro_rules! looped { ($e:expr) => { looped!($e) }; }
fn main() {
    let (a, b) = (A, B);
    first!(a, b).go();
    first!(b, a).go();
    open!(Ok::<A, ()>(A)).go();
    let r: Result<A, ()> = Ok(A);
    open!(r).go();
    looped!(a).go();
}
";
    let all = [CARGO, ("src/main.rs", main)];
    check(
        &all,
        "A.go",
        &[
            "src/main.rs:13",
            "src/main.rs:15",
            "src/main.rs:17",
            "?src/main.rs:18",
        ],
    );
}

#[test]
fn rust_of_several_traits_the_one_in_scope_is_meant() {
    let lib = "\
pub trait P { fn end(&self); }
pub trait Q { fn end(&self); }
pub struct S;
impl P for S { fn end(&self) {} }
impl Q for S { fn end(&self) {} }
pub mod user {
    use crate::{P as _, S};
    pub fn f(s: &S) { s.end(); }
}
pub struct W(S);
impl other::R for S { fn stop(&self) {} }
impl other::T for S { fn stop(&self) { other::R::stop(self) } }
impl other::R for W { fn stop(&self) { self.0.stop() } }
fn both(f: impl Fn()) { f() }
trait Called { fn called(&self) {} }
impl<F: Fn()> Called for F {}
fn text(s: &String) { s.called(); both(|| ()); }
";
    let files = files(&[CARGO, ("src/lib.rs", lib)]);
    let mut systems = Systems::default().renew(&files);
    let mut at = |line| {
        let Some(def) = systems.at("src/lib.rs", line) else {
            panic!("no definition in line {line}")
        };
        let all = systems.uses(def, &files).into_iter();
        all.filter(|u| u.bound == Bound::Known && u.through.is_none())
            .map(|u| u.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(at(4), [8]);
    assert_eq!(at(5), [0u32; 0]);
    assert_eq!(at(11), [12, 13]);
    assert_eq!(at(15), [0u32; 0]);
}

#[test]
fn rust_library_iterators_included_files_and_functions_beside() {
    let lib = "\
use std::collections::{btree_map, BTreeMap};
use std::path::PathBuf;
pub struct Item;
impl Item { fn hit(&self) {} }
pub struct Table { map: BTreeMap<String, Item> }
impl Table { fn values(&self) -> btree_map::Values<'_, String, Item> { self.map.values() } }
fn each(t: &Table) { for i in t.values() { i.hit(); } t.values().filter(|i| { i.hit(); true }); }
trait Clean { fn hit(&self); }
impl Clean for std::path::Path { fn hit(&self) {} }
fn path(p: PathBuf) { p.join(\"a\").hit(); }
fn outer() {
    fn low(n: u32) { if n > 0 { low(n - 1); } }
    low(3);
}
";
    let build = "include!(\"src/shared.rs\");\nfn main() { shared(); }\n";
    let all = [
        CARGO,
        ("build.rs", build),
        ("src/lib.rs", lib),
        ("src/shared.rs", "pub fn shared() {}\n"),
    ];
    check(&all, "Item.hit", &["src/lib.rs:7", "src/lib.rs:7"]);
    check(&all, "Path.hit", &["src/lib.rs:10"]);
    check(&all, "low", &["src/lib.rs:12", "src/lib.rs:13"]);
    check(&all, "shared", &["build.rs:2"]);
}

#[test]
fn rust_an_impl_of_a_library_trait_says_nothing_about_other_arguments() {
    let lib = "\
use bytes::Bytes;
pub struct Text;
impl From<Text> for Bytes { fn from(t: Text) -> Self { t.0 } }
fn f(v: Vec<u8>) { Bytes::from(Text); Bytes::from(v); Bytes::from(other::thing()); }
trait Go { fn go(&self); }
impl Go for () { fn go(&self) {} }
impl Go for (Text, u8) { fn go(&self) {} }
struct Ask;
struct Answer;
impl std::future::IntoFuture for Ask { type Output = Answer; }
impl Ask { fn text(&self) {} }
impl Answer { fn text(&self) {} }
async fn g() {
    ().go(); (Text, 1u8).go();
    Ask.text(); Ask.await.text();
    let v = vec![Text, serde_json::json!({ \"a\": 1 })]; print!(\"{}\", f(vec![]));
}
";
    let files = files(&[CARGO, ("src/lib.rs", lib)]);
    let mut systems = Systems::default().renew(&files);
    let mut at = |line| {
        let Some(def) = systems.at("src/lib.rs", line) else {
            panic!("no definition in line {line}")
        };
        let all = systems.uses(def, &files).into_iter();
        all.filter(|u| u.bound == Bound::Known).count()
    };
    let counts = [3, 4, 6, 7, 11, 12].map(&mut at);
    assert_eq!(counts, [1; 6]);
}
