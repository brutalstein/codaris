//! What a call is bound to in Rust, Go, Java, Kotlin, C#, C, C++, PHP and Ruby, and what is left open.

use super::*;

pub(super) struct Files(BTreeMap<String, String>);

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

pub(super) fn files(all: &[(&str, &str)]) -> Files {
    let all = all.iter().map(|(p, t)| ((*p).to_owned(), (*t).to_owned()));
    Files(all.collect())
}

pub(super) fn one(systems: &Systems, symbol: &str) -> Def {
    let found = match symbol.rsplit_once('.') {
        Some((owner, name)) => systems.named(name, Some(owner), None),
        None => systems.named(symbol, None, None),
    };
    assert_eq!(found.len(), 1, "{symbol}: {found:?}");
    found[0]
}

/// `path:line` of each use, with `?` where the target is not known and `~` where it is chosen at run time.
fn uses(systems: &mut Systems, files: &Files, def: Def) -> Vec<String> {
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

fn named_uses(systems: &mut Systems, files: &Files, symbol: &str) -> Vec<String> {
    let def = one(systems, symbol);
    uses(systems, files, def)
}

pub(super) fn check(all: &[(&str, &str)], symbol: &str, wanted: &[&str]) {
    let files = files(all);
    let mut systems = Systems::default().renew(&files);
    assert_eq!(named_uses(&mut systems, &files, symbol), wanted, "{symbol}");
}

/// Every definition of a name, by where it stands, with its uses.
pub(super) fn each(all: &[(&str, &str)], name: &str) -> Vec<(String, Vec<String>)> {
    let files = files(all);
    let mut systems = Systems::default().renew(&files);
    let mut out = Vec::new();
    for def in systems.named(name, None, None) {
        let (path, line, _) = systems.place(def);
        out.push((format!("{path}:{line}"), uses(&mut systems, &files, def)));
    }
    out.sort();
    out
}

pub(super) fn told_apart(all: &[(&str, &str)], name: &str, wanted: &[(&str, &[&str])]) {
    let found = each(all, name);
    let found: Vec<(&str, Vec<&str>)> = found
        .iter()
        .map(|(at, uses)| (at.as_str(), uses.iter().map(String::as_str).collect()))
        .collect();
    let wanted: Vec<(&str, Vec<&str>)> = wanted.iter().map(|(a, u)| (*a, u.to_vec())).collect();
    assert_eq!(found, wanted, "{name}");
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
    let before = named_uses(&mut systems, &files, "one");
    assert_eq!(before, ["src/a.rs:2", "src/main.rs:2"]);
    // Only a body changes: the call in it is gone, the one in the other file is not.
    let text = "pub fn one() {}\n\npub fn two() { }\n";
    files.0.insert("src/a.rs".into(), text.into());
    let mut systems = systems.renew(&files);
    assert_eq!(named_uses(&mut systems, &files, "one"), ["src/main.rs:2"]);
    // A definition goes away, and with it what was bound to it.
    files
        .0
        .insert("src/a.rs".into(), "pub fn two() {}\n".into());
    let systems = systems.renew(&files);
    assert!(systems.named("one", None, None).is_empty());
    files.0.insert("src/a.rs".into(), text.into());
    let mut systems = systems.renew(&files);
    assert_eq!(named_uses(&mut systems, &files, "one"), ["src/main.rs:2"]);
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
fn go_a_constant_has_the_type_of_the_line_it_repeats() {
    let main = "\
package main
import \"sync\"
type Key int
func (k Key) Name() string { return \"\" }
const (
	First Key = iota
	// The second.
	Second
	Third
)
type Engine struct{}
func (e *Engine) Run() {}
var engine = sync.OnceValue(func() *Engine { return &Engine{} })
func main() {
	Third.Name()
	const (
		a Key = iota
		b
	)
	b.Name()
	engine().Run()
}
";
    let all = [MOD, ("main.go", main)];
    check(&all, "Key.Name", &["main.go:15", "main.go:20"]);
    check(&all, "Engine.Run", &["main.go:21"]);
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
fn rust_what_the_standard_library_writes_with_a_projects_impl_is_a_use_of_it() {
    let main = "\
use std::{fmt, ops::{Range, RangeInclusive}, str::FromStr};
mod r#match;
struct Name(String);
impl From<&'static str> for Name { fn from(s: &'static str) -> Self { Name(s.to_owned()) } }
impl From<&&'static str> for Name { fn from(s: &&'static str) -> Self { Name(s.to_string()) } }
impl fmt::Display for Name { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { f.pad(&self.0) } }
impl FromStr for Name { type Err = (); fn from_str(s: &str) -> Result<Self, ()> { Ok(Name(s.into())) } }
trait Par { fn par(self) -> Name; }
impl Par for Range<usize> { fn par(self) -> Name { \"a\".into() } }
impl Par for RangeInclusive<usize> { fn par(self) -> Name { \"b\".into() } }
trait Bits { fn bits(self) -> u64; }
impl Bits for f64 { fn bits(self) -> u64 { f64::bits(self) } }
struct Args { name: Name }
fn make() -> Result<Name, ()> { Ok(\"c\".into()) }
macro_rules! stop { ($e:expr, $why:expr) => { { log($e); return } } }
fn log(_: u64) {}
fn main() {
    let mut args = Args { name: Name::from(\"d\") };
    args.name = \"e\".into();
    let all: Vec<Name> = vec![\"f\".into()];
    args.name.to_string();
    let read = \"g\".parse::<Name>();
    (0..3).par();
    (0..=3).par();
    1.5f64.bits();
    r#match::of(2);
    stop! { 1.5f64.bits(), \"no\" }
}
";
    let of = "pub fn of(_: u8) {}\n";
    // A file that never says `from`.
    let other = "pub fn other() -> crate::Name { \"h\".into() }\n";
    let main = main.replacen("mod r#match;", "mod r#match; mod z;", 1);
    let all = [
        CARGO,
        ("src/main.rs", &*main),
        ("src/match.rs", of),
        ("src/z.rs", other),
    ];
    let at = |name: &str, lines: &[&str]| check(&all, name, lines);
    let written = [
        "main.rs:9",
        "main.rs:10",
        "main.rs:14",
        "main.rs:18",
        "main.rs:19",
        "main.rs:20",
        "z.rs:1",
    ];
    let written = written.map(|l| format!("src/{l}"));
    let written = written.each_ref().map(String::as_str);
    let from = [("src/main.rs:4", &written[..]), ("src/main.rs:5", &[])];
    told_apart(&all, "from", &from);
    at("Name.fmt", &["src/main.rs:21"]);
    at("Name.from_str", &["src/main.rs:22"]);
    at("f64.bits", &["src/main.rs:25", "src/main.rs:27"]);
    at("of", &["src/main.rs:26"]);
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
pub(super) fn each(t: &Table) { for i in t.values() { i.hit(); } t.values().filter(|i| { i.hit(); true }); }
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

#[test]
fn java_overloads_are_chosen_by_what_is_given() {
    let show = "\
package a;
class Show {
    void show(int size) {}
    void show(String text) {}
    void show(Object any) {}
    void show(long[] all) {}
    void show(String first, Object... rest) {}
    static <T> T same(T value) { return value; }
    static String same(String value) { return value; }
}
";
    let user = "\
package b;
import a.Show;
class User {
    void run(Show show, int[] numbers, long[] longs) {
        show.show(1);
        show.show(\"text\");
        show.show(longs);
        show.show(numbers);
        show.show(\"text\", 1, 2);
        show.show(Show.same(\"text\"));
        show.show(Show.same(4));
    }
}
";
    let all = [("a/Show.java", show), ("b/User.java", user)];
    let files = files(&all);
    let mut systems = Systems::default().renew(&files);
    let mut at = |line| {
        let def = systems.at("a/Show.java", line).expect("a method");
        uses(&mut systems, &files, def)
    };
    assert_eq!(at(3), ["b/User.java:5", "b/User.java:11"]);
    assert_eq!(at(4), ["b/User.java:6", "b/User.java:10"]);
    assert_eq!(at(5), ["b/User.java:8"]);
    assert_eq!(at(6), ["b/User.java:7"]);
    assert_eq!(at(7), ["b/User.java:9"]);
    assert_eq!(at(9), ["b/User.java:10"]);
}

#[test]
fn java_follows_fields_inheritance_generics_and_lambdas() {
    let shapes = "\
package shop;
interface Priced { int price(); }
abstract class Item implements Priced {
    Item self() { return this; }
}
class Book extends Item {
    public int price() { return 1; }
    void read() {}
}
class Shelf<T extends Item> {
    java.util.List<T> all;
    T first() { return all.get(0); }
}
";
    let user = "\
package shop;
class User {
    Shelf<Book> shelf;
    void run(Priced priced) {
        shelf.first().read();
        for (Book book : shelf.all) { book.read(); }
        shelf.all.forEach(book -> book.read());
        priced.price();
        shelf.first().self().price();
        new Book().read();
    }
}
";
    let all = [("shop/Shapes.java", shapes), ("shop/User.java", user)];
    let here = |lines: &[u32]| -> Vec<String> {
        lines
            .iter()
            .map(|l| format!("shop/User.java:{l}"))
            .collect()
    };
    let read = here(&[5, 6, 7, 10]);
    let read: Vec<&str> = read.iter().map(String::as_str).collect();
    check(&all, "Book.read", &read);
    // Through the interface and the abstract class only the run-time choice reaches it.
    check(
        &all,
        "Book.price",
        &["~shop/User.java:8", "~shop/User.java:9"],
    );
    check(
        &all,
        "Priced.price",
        &["shop/User.java:8", "shop/User.java:9"],
    );
}

#[test]
fn java_local_classes_and_annotations_keep_to_their_place() {
    let main = "\
import java.lang.annotation.*;
@interface Named { String value() default \"\"; }
class Main {
    void one() {
        class Local { void go() {} }
        new Local().go();
    }
    void two(Class<?> type) {
        record Local(int x) { void go() {} }
        new Local(1).go();
        type.getAnnotation(Named.class).value();
    }
}
";
    let all = [("Main.java", main)];
    let files = files(&all);
    let mut systems = Systems::default().renew(&files);
    let mut at = |line| {
        let found = systems.in_file("Main.java").into_iter();
        let mut found = found.filter(|d| {
            systems.place(*d).1 == line && matches!(&*systems.qualified(*d), "Local.go")
        });
        let def = found.next().expect("a method");
        uses(&mut systems, &files, def)
    };
    assert_eq!(at(5), ["Main.java:6"]);
    assert_eq!(at(9), ["Main.java:10"]);
    check(&all, "Named.value", &["Main.java:11"]);
}

#[test]
fn a_name_from_a_library_is_not_taken_for_the_projects() {
    let own = "package a;\npublic class List { public void add(int x) {} }\n";
    let user = "\
package b;
import java.util.List;
class User {
    void run(List<Integer> list) { list.add(1); }
}
";
    check(
        &[("a/List.java", own), ("b/User.java", user)],
        "List.add",
        &[],
    );
}

#[test]
fn sharp_finds_extensions_named_arguments_and_local_functions() {
    let lib = "\
namespace Shop;
public class Token { public static Token Of(string s) => new Token(); }
public class Token<T> { public T Value; public void Go() {} }
public static class More {
    public static int Twice(this int x) => x * 2;
    public static Token Named(this Token t, string name = \"\", bool deep = false) => t;
    public static Token Named(this Token t, int size, string name = \"\") => t;
}
";
    let user = "\
using Shop;
class User {
    Token<Token> held;
    void Run() {
        4.Twice();
        Token.Of(\"a\").Named(deep: true);
        Token.Of(\"a\").Named(name: \"b\", size: 2);
        held.Go();
        held.Value.Named();
        int Local(int x) => x;
        Local(3);
    }
}
";
    let all = [("Lib.cs", lib), ("User.cs", user)];
    check(&all, "More.Twice", &["User.cs:5"]);
    check(&all, "Token.Go", &["User.cs:8"]);
    check(&all, "Token.Of", &["User.cs:6", "User.cs:7"]);
    check(&all, "Local", &["User.cs:11"]);
    let files = files(&all);
    let mut systems = Systems::default().renew(&files);
    let mut at = |line| {
        let def = systems.at("Lib.cs", line).expect("a method");
        uses(&mut systems, &files, def)
    };
    assert_eq!(at(6), ["User.cs:6", "User.cs:9"]);
    assert_eq!(at(7), ["User.cs:7"]);
}

#[test]
fn sharp_reads_what_an_if_directive_splits() {
    let lib = "\
namespace Shop
{
    public interface ILog
    {
        ILog With(string name)
#if DEFAULTS
        { return this; }
#else
        ;
#endif
        void Write(string text)
#if DEFAULTS
        { }
#else
        ;
#endif
    }
    public partial class Log : ILog { public void Write(string text) { } }
    public partial class Log { public ILog With(string name) => this; }
}
";
    let user = "\
using Shop;
class User { void Run(ILog log) { log.With(\"a\").Write(\"b\"); } }
";
    let all = [("Lib.cs", lib), ("User.cs", user)];
    check(&all, "ILog.Write", &["User.cs:2"]);
    check(&all, "Log.Write", &["~User.cs:2"]);
}

#[test]
fn c_calls_go_through_headers_and_stay_in_their_file() {
    let header = "#ifndef SHELF_H\n#define SHELF_H\ntypedef struct shelf { int size; int (*hook)(int); } shelf;\nint shelf_size(const shelf *s);\nvoid shelf_drop(shelf *s);\n#endif\n";
    let shelf = "\
#include \"shelf.h\"
static int check(int n) { return n; }
int shelf_size(const shelf *s) { return check(s->size); }
void shelf_drop(shelf *s) { s->hook(1); }
";
    let user = "\
#include <lib/shelf.h>
static int check(int n) { return -n; }
int main(void) {
    shelf s = {0};
    shelf_drop(&s);
    return check(shelf_size(&s));
}
";
    let all = [
        ("lib/shelf.h", header),
        ("lib/shelf.c", shelf),
        ("app/main.c", user),
    ];
    check(&all, "shelf_size", &["app/main.c:6"]);
    check(&all, "shelf_drop", &["app/main.c:5"]);
    told_apart(
        &all,
        "check",
        &[
            ("app/main.c:2", &["app/main.c:6"]),
            ("lib/shelf.c:2", &["lib/shelf.c:3"]),
        ],
    );
}

#[test]
fn cpp_overloads_bases_and_templates_are_told_apart() {
    let shapes = "\
#pragma once
#include <memory>
#include <vector>
namespace shop {
struct Priced { virtual ~Priced() = default; virtual int price() const = 0; };
class Item : public Priced {
public:
    explicit Item(int cost);
    int price() const override { return cost_; }
    void mark(int n);
    void mark(const char* text);
    int read() const { return 1; }
private:
    int cost_;
};
class Book final : public Item {
public:
    using Item::Item;
    int read() const { return 2; }
};
template <typename T>
class Shelf {
public:
    const T& first() const { return all_.front(); }
    std::vector<T> all_;
};
int total(const Priced& one);
}
";
    let shapes_cpp = "\
#include \"shop/shapes.hpp\"
namespace shop {
Item::Item(int cost) : cost_(cost) {}
void Item::mark(int n) { cost_ = n; }
void Item::mark(const char* text) { mark(text[0] - '0'); }
int total(const Priced& one) { return one.price(); }
}
";
    let user = "\
#include <shop/shapes.hpp>
int run(const shop::Shelf<shop::Book>& shelf, std::unique_ptr<shop::Item> item) {
    using namespace shop;
    item->mark(3);
    item->mark(\"3\");
    int sum = shelf.first().read() + item->read();
    for (const auto& book : shelf.all_) sum += book.read();
    auto ask = [&](const Priced& p) { return total(p); };
    return sum + ask(*item) + shelf.first().price();
}
";
    let all = [
        ("include/shop/shapes.hpp", shapes),
        ("src/shapes.cpp", shapes_cpp),
        ("app/user.cpp", user),
    ];
    check(&all, "Book.read", &["app/user.cpp:6", "app/user.cpp:7"]);
    check(&all, "Item.read", &["app/user.cpp:6"]);
    check(&all, "total", &["app/user.cpp:8"]);
    check(&all, "Item.price", &["app/user.cpp:9", "~src/shapes.cpp:6"]);
    told_apart(
        &all,
        "mark",
        &[
            ("src/shapes.cpp:4", &["app/user.cpp:4", "src/shapes.cpp:5"]),
            ("src/shapes.cpp:5", &["app/user.cpp:5"]),
        ],
    );
}

#[test]
fn cpp_using_lines_in_a_function_count_there_only() {
    let header = "\
namespace a::text { struct View { int size() const { return 1; } }; int trim(View v); View operator\"\"_v(const char* s, unsigned long n); }
namespace b { int trim(int n); }
";
    let body = "\
#include \"names.hpp\"
int a::text::trim(View v) { return v.size(); }
int b::trim(int n) { return n; }
int one() {
    using a::text::trim;
    using namespace a::text;
    return trim(View()) + \"x\"_v.size();
}
int two() {
    namespace t = a::text;
    { using b::trim; trim(1); }
    return t::trim(t::View());
}
TEST_CASE(\"macros open bodies too\") {
    using b::trim;
    CHECK(trim(2) == 2);
}
";
    let all = [("names.hpp", header), ("names.cpp", body)];
    check(&all, "View.size", &["names.cpp:2", "names.cpp:7"]);
    told_apart(
        &all,
        "trim",
        &[
            ("names.cpp:2", &["names.cpp:7", "names.cpp:12"]),
            ("names.cpp:3", &["names.cpp:11", "names.cpp:16"]),
        ],
    );
}

#[test]
fn c_a_header_that_names_something_template_is_still_read_as_c() {
    let header = "\
char *join(char *s, const char *fmt, ...);
int same(const char *a);
typedef char *(*filled)(const char *name, void *arg);
char *fill(const char *template, filled each, void *arg);
int last(const char *a);
";
    let source = "\
#include \"text.h\"
char *join(char *s, const char *fmt, ...) { return s; }
int last(const char *a) { return 0; }
";
    let user = "#include \"text.h\"\nvoid f(void) { join(\"a\", \"b\", 1); last(\"a\"); }\n";
    let all = [("text.h", header), ("text.c", source), ("a.c", user)];
    check(&all, "join", &["a.c:2"]);
    check(&all, "last", &["a.c:2"]);
}

#[test]
fn cpp_macros_around_declarations_hide_nothing() {
    let header = "\
#define BEGIN_NS namespace kit { inline namespace v1 {
#define END_NS }}
#ifdef _WIN32
#  define API __declspec(dllexport)
#else
#  define API
#endif
#define CHECK_ALL(x) \\
    do { /* a \"note\" */ \\
        use(x); \\
    } while (0)
BEGIN_NS
class API Box {
public:
    FAST Box(int n) noexcept
        : n_(n) {}
    NODISCARD int depth() const NOEXCEPT { return n_; }
  PRIVATE_UNLESS_TESTED:
    int n_;
    WARNINGS_POP()
};
#if defined(_WIN32)
API int open(const wchar_t* path);
#else
API int open(const char* path);
#endif
END_NS
";
    let user = "#include \"kit.h\"\nint main() {\n    kit::Box box(2);\n    return box.depth() + kit::open(\"a\");\n}\nint kit::open(const char* path) { return 0; }\n";
    let all = [("kit.h", header), ("main.cpp", user)];
    check(&all, "Box.depth", &["main.cpp:4"]);
    check(&all, "open", &["main.cpp:4"]);
}

#[test]
fn cpp_a_template_line_belongs_to_its_function() {
    let code = "struct A {\n  template <typename T>\n  int one(T t) { return 1; }\n  int two() { return one(2); }\n};\n";
    let files = files(&[("a.hpp", code)]);
    let mut systems = Systems::default().renew(&files);
    let def = systems.at("a.hpp", 2).expect("a method");
    assert_eq!(systems.qualified(def), "A.one");
    assert_eq!(uses(&mut systems, &files, def), ["a.hpp:4"]);
}

#[test]
fn the_engines_and_the_language_table_agree() {
    use codaris_core::languages::Calls;
    let mut told = codaris_core::Language::ids(|l| l.calls == Calls::Bound);
    let mut bound: Vec<&str> = TONGUES
        .iter()
        .flat_map(|t| t.languages())
        .copied()
        .collect();
    told.sort_unstable();
    bound.sort_unstable();
    assert_eq!(told, bound);
}

/// `path:line names` for each file that one needs.
fn needs(all: &[(&str, &str)], path: &str) -> Vec<String> {
    let files = files(all);
    let systems = Systems::default().renew(&files);
    let source = files.read(path).expect("file");
    let needs = systems.needs(path, &source).into_iter();
    let shown = needs.map(|n| format!("{}:{} {}", n.path, n.line, n.names.join(",")));
    shown.map(|s| s.trim_end().to_owned()).collect()
}

#[test]
fn a_file_needs_the_files_whose_types_it_names() {
    let java = [
        ("src/shop/Order.java", "package shop;\npublic class Order {}\n"),
        ("src/shop/Price.java", "package shop;\npublic class Price {}\n"),
        ("src/other/Price.java", "package other;\npublic class Price {}\n"),
        (
            "src/web/Page.java",
            "package web;\nimport shop.Order;\nimport java.util.List;\n// other.Price\nclass Page {\n  String text = \"other.Price\";\n  shop.Price price(List<Order> all) { return null; }\n}\n",
        ),
    ];
    assert_eq!(
        needs(&java, "src/web/Page.java"),
        ["src/shop/Order.java:2 Order", "src/shop/Price.java:7 Price"]
    );
    assert!(needs(&java, "src/shop/Order.java").is_empty());

    let kotlin = [
        (
            "a/Rules.kt",
            "package rules\nfun check(n: Int) = n\nfun near(n: Int) = n\n",
        ),
        ("a/More.kt", "package rules\nfun use() = near(1)\n"),
        (
            "b/Main.kt",
            "package app\nimport rules.check\nval near = 1\nfun main() { check(near) }\n",
        ),
    ];
    assert_eq!(needs(&kotlin, "b/Main.kt"), ["a/Rules.kt:2 check"]);
    assert_eq!(needs(&kotlin, "a/More.kt"), ["a/Rules.kt:2 near"]);

    let sharp = [
        (
            "Cart.cs",
            "namespace Shop;\npublic partial class Cart { }\n",
        ),
        (
            "Cart.Async.cs",
            "namespace Shop;\npublic partial class Cart { class Row { } }\n",
        ),
        ("Box.cs", "namespace Shop;\npublic class Box<T> { }\n"),
        (
            "Web/Page.cs",
            "using Shop;\nnamespace Web;\nclass Page {\n  Box<Cart> all;\n}\n",
        ),
    ];
    assert_eq!(
        needs(&sharp, "Web/Page.cs"),
        ["Box.cs:4 Box", "Cart.cs:4 Cart"]
    );
}

#[test]
fn a_file_needs_what_its_imports_and_includes_lead_to() {
    let go = [
        ("go.mod", "module example.com/shop\n"),
        ("stock/count.go", "package stock\nfunc Count() int { return 1 }\n"),
        ("stock/item.go", "package stock\ntype Item struct{}\nvar None Item\n"),
        (
            "main.go",
            "package main\nimport (\n\t\"fmt\"\n\t\"example.com/shop/stock\"\n)\nfunc main() {\n\tfmt.Println(stock.Count(), stock.None)\n}\n",
        ),
    ];
    assert_eq!(
        needs(&go, "main.go"),
        ["stock/count.go:7 Count", "stock/item.go:7 None"]
    );

    let c = [
        ("include/shop/order.h", "int total(void);\n"),
        ("src/order.c", "#include <stdio.h>\n#include \"shop/order.h\"\n  # include \"rows.h\"\nint total(void) { return 1; }\n"),
        ("src/rows.h", "struct row { int n; };\n"),
        ("tests/rows.h", "struct row { int n; };\n"),
    ];
    assert_eq!(
        needs(&c, "src/order.c"),
        ["include/shop/order.h:2 shop/order.h", "src/rows.h:3 rows.h"]
    );
}

#[test]
fn a_file_needs_what_it_loads() {
    let php = [
        ("src/Order.php", "<?php\nnamespace Shop;\nclass Order {}\n"),
        ("src/helpers.php", "<?php\nfunction help() {}\n"),
        (
            "src/Page.php",
            "<?php\nnamespace Web;\nuse Shop\\Order;\nrequire_once __DIR__ . '/helpers.php';\nclass Page { function show(Order $order) { $Order = 1; } }\n",
        ),
    ];
    assert_eq!(
        needs(&php, "src/Page.php"),
        ["src/Order.php:3 Order", "src/helpers.php:4"]
    );

    let ruby = [
        (
            "lib/shop.rb",
            "require \"json\"\nrequire \"shop/order\"\nmodule Shop; end\n",
        ),
        (
            "lib/shop/order.rb",
            "module Shop\n  class Order; end\nend\n",
        ),
        ("test/helper.rb", "HELP = 1\n"),
        (
            "test/order_test.rb",
            "require_relative \"helper\"\nclass OrderTest\n  def test_it = Shop::Order.new\nend\n",
        ),
    ];
    assert_eq!(needs(&ruby, "lib/shop.rb"), ["lib/shop/order.rb:2"]);
    assert_eq!(
        needs(&ruby, "test/order_test.rb"),
        ["test/helper.rb:1", "lib/shop/order.rb:3 Order"]
    );
}

#[test]
fn odd_text_leads_nowhere_and_breaks_nothing() {
    for text in [
        "",
        "\"",
        "/*",
        "\"\"\"",
        "import ",
        "a.",
        "$",
        "é.É(",
        "'\\",
        "#include",
        "#include \"",
    ] {
        for path in [
            "a.java", "a.kt", "a.cs", "a.c", "a.php", "a.rb", "a.go", "a.rs",
        ] {
            assert!(needs(&[(path, text)], path).is_empty(), "{path}: {text}");
        }
    }
}
