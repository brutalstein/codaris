//! What a call is bound to in Kotlin, and between Kotlin and Java.

use super::super::super::tests::{check, told_apart};

#[test]
fn overloads_defaults_named_and_trailing_arguments() {
    let code = "package shop
class Order(val id: Int) {
    constructor(name: String) : this(name.length)
}
fun find(id: Int, deep: Boolean = false): Order = Order(id)
fun find(name: String, done: (Order) -> Unit): Order = Order(name)
fun Order.close() {}
fun Order.close(reason: String) {}
fun run() {
    find(1).close()
    find(deep = true, id = 2).close(\"late\")
    find(\"a\") { it.close() }
    find(\"b\", { order -> order.close(\"now\") })
}
";
    let all = [("shop/Shop.kt", code)];
    told_apart(
        &all,
        "find",
        &[
            ("shop/Shop.kt:5", &["shop/Shop.kt:10", "shop/Shop.kt:11"]),
            ("shop/Shop.kt:6", &["shop/Shop.kt:12", "shop/Shop.kt:13"]),
        ],
    );
    told_apart(
        &all,
        "close",
        &[
            ("shop/Shop.kt:7", &["shop/Shop.kt:10", "shop/Shop.kt:12"]),
            ("shop/Shop.kt:8", &["shop/Shop.kt:11", "shop/Shop.kt:13"]),
        ],
    );
    told_apart(
        &all,
        "Order",
        &[
            ("shop/Shop.kt:2", &["shop/Shop.kt:5"]),
            ("shop/Shop.kt:3", &["shop/Shop.kt:6"]),
        ],
    );
}

#[test]
fn receivers_scopes_and_smart_casts() {
    let code = "class Page { fun title() {} ; fun size() = 1 }
class Book { fun title() {} ; val pages: List<Page> = listOf() ; val cover by lazy { Page() } }
fun page(build: Page.() -> Unit) = Page().apply(build)
fun run(any: Any, book: Book?) {
    page { title() }
    with(book!!) { title(); cover.title() }
    book.pages.filter { it.size() > 1 }.forEach { p -> p.title() }
    if (any is Page) any.title() else if (any is Book) { any.title() }
    if (any !is Book) return
    any.title()
    when (val it = any as Any) { is Page -> it.title(); else -> {} }
    book?.let { b -> b.title() }
}
";
    told_apart(
        &[("a.kt", code)],
        "title",
        &[
            (
                "a.kt:1",
                &["a.kt:5", "a.kt:6", "a.kt:7", "a.kt:8", "a.kt:11"],
            ),
            ("a.kt:2", &["a.kt:6", "a.kt:8", "a.kt:10", "a.kt:12"]),
        ],
    );
}

#[test]
fn companions_objects_enums_and_other_names() {
    let all = [
        (
            "a/Kinds.kt",
            "package a
interface Named { fun label(): String }
class Kind private constructor() {
    companion object { fun of(): Kind = Kind() }
    fun print() {}
}
object Registry : Named { override fun label() = \"\"; val first = Kind.of() }
enum class Suit : Named { RED { override fun label() = \"r\" }, BLACK; override fun label() = name }
typealias Handler = (Kind) -> Unit
fun helper() {}
",
        ),
        (
            "b/Use.kt",
            "package b
import a.Kind as Sort
import a.Registry
import a.Registry.label
import a.Suit
import a.Handler
import a.helper as help
fun handle(done: Handler) {}
fun run(n: a.Named) {
    Sort.of().print()
    Registry.first.print()
    label()
    Suit.RED.label()
    n.label()
    handle { it.print() }
    help()
}
",
        ),
    ];
    check(
        &all,
        "print",
        &["b/Use.kt:10", "b/Use.kt:11", "b/Use.kt:15"],
    );
    check(&all, "Registry.label", &["b/Use.kt:12", "~b/Use.kt:14"]);
    check(&all, "Suit.label", &["b/Use.kt:13", "~b/Use.kt:14"]);
    check(&all, "helper", &["b/Use.kt:16"]);
}

#[test]
fn kotlin_and_java_call_each_other() {
    let all = [
        (
            "j/Store.java",
            "package j;
public class Store {
    private final Item item = new Item();
    public Item getItem() { return item; }
    public void each(Visitor v) { v.visit(item); }
    public interface Visitor { void visit(Item i); }
    void back() { ToolsKt.clean(item); k.Box.make().open(); }
}
",
        ),
        (
            "j/Item.java",
            "package j;\npublic class Item { public void use() {} }\n",
        ),
        (
            "k/Tools.kt",
            "@file:JvmName(\"ToolsKt\")\npackage j\nfun clean(item: Item) { item.use() }\n",
        ),
        (
            "k/Box.kt",
            "package k
import j.Store
class Box {
    companion object { @JvmStatic fun make() = Box() }
    fun open() { Store().item.use(); Store().each { it.use() } }
}
",
        ),
    ];
    check(&all, "use", &["k/Box.kt:5", "k/Box.kt:5", "k/Tools.kt:3"]);
    check(&all, "clean", &["j/Store.java:7"]);
    check(&all, "open", &["j/Store.java:7"]);
    check(&all, "Store.each", &["k/Box.kt:5"]);
}

#[test]
fn what_the_grammar_reads_otherwise_is_still_a_call() {
    let code = "class A { fun go() {} }
inline fun <reified T> make(): T = TODO()
inline fun <reified T> make(n: Int, then: T.() -> Unit = {}): T = TODO()
fun ok(a: A) = true
fun run(a: A) {
    val b = make<A>(1)
    b.go()
    if (!ok(a)) return
    fun near() { a.go() }
    near()
    val go = ::near
}
";
    let all = [("a.kt", code)];
    check(&all, "go", &["a.kt:7", "a.kt:9"]);
    check(&all, "ok", &["a.kt:8"]);
    check(&all, "near", &["a.kt:10", "a.kt:11"]);
}

#[test]
fn a_name_of_the_library_is_left_to_it() {
    let code = "class Bag { fun add(x: Int) {} ; infix fun and(b: Bag) {} }
infix fun Byte.and(mask: Int): Int = 0
fun run(list: MutableList<Int>, bag: Bag, n: Int) {
    list.add(1)
    bag.add(2)
    n and 3
    val flags = n.unknown().add(4)
}
";
    let all = [("a.kt", code)];
    check(&all, "Bag.add", &["a.kt:5"]);
    check(&all, "Bag.and", &[]);
}

#[test]
fn broken_and_circular_code_ends() {
    let deep = format!("fun f() {{ {}1{} }}\n", "g(".repeat(3000), ")".repeat(3000));
    told_apart(&[("deep.kt", &deep)], "other", &[]);
    let code = "val a = b\nval b = a\nclass C : D()\nopen class D : C()\nfun f() { a.x(); C().y() }\ntypealias T = T\nfun g(t: T) { t.z() }\nclass {";
    check(&[("a.kt", code)], "f", &[]);
}
