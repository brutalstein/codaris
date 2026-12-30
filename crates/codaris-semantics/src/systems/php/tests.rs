//! What a call is bound to in PHP.

use super::super::tests::{check, told_apart};

#[test]
fn methods_are_told_apart_by_what_a_variable_holds() {
    let code = "<?php
namespace App;
class Cat { public function call(): static { return $this; } }
class Dog { public function call(): self { return new self(); } }
function run(Dog $dog, $any) {
    $pet = new Cat();
    $pet->call()->call();
    $dog->call();
    $any->call();
    if ($any instanceof Dog) { $any->call(); }
    $pet = $dog;
    $pet->call();
    foreach ([new Cat, new Cat] as $one) $one->call();
}
";
    told_apart(
        &[("a.php", code)],
        "call",
        &[
            ("a.php:3", &["a.php:7", "a.php:7", "?a.php:9", "a.php:13"]),
            ("a.php:4", &["a.php:8", "?a.php:9", "a.php:10", "a.php:12"]),
        ],
    );
}

#[test]
fn names_go_through_namespaces_imports_and_nearness() {
    let all = [
        ("src/Store.php", "<?php\nnamespace App;\nclass Store { public function get() {} }\nfunction open() {}\n"),
        ("lib/Store.php", "<?php\nnamespace Lib;\nclass Store { public function get() {} }\n"),
        ("tests/old/Store.php", "<?php\nnamespace App;\nclass Store { public function get() {} }\n"),
        (
            "src/main.php",
            "<?php\nnamespace App\\Web;\nuse App\\Store;\nuse Lib\\{Store as Other};\nuse function App\\open;\n(new Store)->get();\n(new Other)->get();\n(new \\Lib\\Store)->get();\nopen();\n\\App\\open();\nstrlen('');\n",
        ),
    ];
    told_apart(
        &all,
        "get",
        &[
            ("lib/Store.php:3", &["src/main.php:7", "src/main.php:8"]),
            ("src/Store.php:3", &["src/main.php:6"]),
            ("tests/old/Store.php:3", &[]),
        ],
    );
    check(&all, "open", &["src/main.php:9", "src/main.php:10"]);
}

#[test]
fn inheritance_traits_and_interfaces() {
    let code = "<?php
interface Shape { public function draw(); }
trait Logs {
    abstract public function name(): string;
    public function log() { $this->name(); }
}
abstract class Base implements Shape {
    use Logs { log as write; }
    public function name(): string { return ''; }
    public function twice() { $this->draw(); $this->write(); }
}
class Dot extends Base {
    public function draw() { parent::twice(); self::log(); }
}
function run(Shape $s, Dot $d) { $s->draw(); $d->draw(); $d->name(); }
";
    let all = [("a.php", code)];
    check(&all, "Dot.draw", &["~a.php:10", "~a.php:15", "a.php:15"]);
    check(&all, "Base.name", &["a.php:5", "a.php:15"]);
    check(&all, "Logs.log", &["a.php:10", "a.php:13"]);
    check(&all, "twice", &["a.php:13"]);
}

#[test]
fn comments_say_what_declarations_leave_out() {
    let code = "<?php
class Model { public function save() {} }
class Order extends Model { public function save() {} }
/** @template T of Model */
class Repo {
    /** @param class-string<T> $class */
    public function __construct(private string $class) {}
    /** @return list<T> */
    public function all(): array { return []; }
    /** @return T|null */
    public function first() {}
}
class App {
    /** @var Order[] */
    private array $orders = [];
    private $last;
    public function __construct() { $this->last = new Order(); }
    /** @return array{order: Order, size: int} */
    public function pick() { return []; }
    public function run() {
        foreach ($this->orders as $order) { $order->save(); }
        $this->last->save();
        $this->pick()['order']->save();
        $repo = new Repo(Order::class);
        /** @var Repo<Order> $typed */
        $typed = other();
        $typed->first()->save();
        array_map(fn($o) => $o->save(), $typed->all());
    }
}
";
    let wanted = ["a.php:21", "a.php:22", "a.php:23", "a.php:27", "a.php:28"];
    check(&[("a.php", code)], "Order.save", &wanted);
}

#[test]
fn a_comment_counts_only_where_it_narrows() {
    let code = "<?php
class A { public function go() {} }
class B extends A { public function go() {} }
class C { public function go() {} }
class Make {
    /** @return B */
    public function better(): A {}
    /** @return C */
    public function stale(): A {}
}
function run(Make $m) { $m->better()->go(); $m->stale()->go(); }
";
    let all = [("a.php", code)];
    check(&all, "B.go", &["a.php:11", "~a.php:11"]);
    check(&all, "C.go", &[]);
}

#[test]
fn constructors_are_called_by_their_class() {
    let code = "<?php
class Store { public function __construct(int $size) {} }
class Big extends Store { public function __construct() { parent::__construct(9); } }
class Same extends Store {}
class Plain {}
new Store(1);
new Big();
new Same(2);
new Plain;
enum Suit { case Red; public function mark() {} }
Suit::Red->mark();
Suit::from('Red')->mark();
";
    let all = [("a.php", code)];
    check(
        &all,
        "Store.__construct",
        &["a.php:3", "a.php:6", "a.php:8"],
    );
    check(&all, "Big.__construct", &["a.php:7"]);
    check(&all, "Plain", &["a.php:9"]);
    check(&all, "mark", &["a.php:11", "a.php:12"]);
}

#[test]
fn closures_references_and_conditions() {
    let code = "<?php
class Job { public function run() {} public static function make(): ?self { return null; } }
class Task { public function run() {} }
class Host {
    private ?Job $job = null;
    public function go(Job|Task $either, array $list) {
        $all = [];
        $add = function (Job $j) use (&$all) { $all[] = $j; };
        $all[0]->run();
        if (!$either instanceof Job) { $either->run(); return; }
        $either->run();
        $this->job ??= Job::make();
        $this->job?->run();
        $call = [$this, 'later'];
        usort($list, fn(Task $a, Task $b) => $a->run());
        $made = match (true) { default => new Task };
        $made->run();
    }
    public function later() {}
}
";
    let all = [("a.php", code)];
    check(&all, "Job.run", &["a.php:9", "a.php:11", "a.php:13"]);
    check(&all, "Task.run", &["a.php:10", "a.php:15", "a.php:17"]);
    check(&all, "later", &["a.php:14"]);
}

#[test]
fn what_is_not_the_projects_is_said_so() {
    let code = "<?php
namespace App;
use Vendor\\Client;
class Mine extends Client { public function send() {} }
class Magic { public function __call($name, $args) {} }
function run(Client $c, Mine $m, Magic $x) { $c->send(); $m->close(); $x->send(); }
class Shut { public function close() {} }
";
    let all = [("a.php", code)];
    // A value of the library's class, and a method that is inherited from it, are none of the project's.
    check(&all, "Mine.send", &["?a.php:6"]);
    check(&all, "Shut.close", &[]);
}

#[test]
fn broken_and_deeply_nested_code_ends() {
    let deep = format!(
        "<?php\nfunction f() {{ return {}1{}; }}\nf();\n",
        "[".repeat(3000),
        "]".repeat(3000)
    );
    told_apart(&[("a.php", &deep)], "other", &[]);
    let circle = "<?php\nclass A extends B { function a() { $this->b(); } }\nclass B extends A { function b() {} }\n/** @return array<";
    check(&[("a.php", circle)], "b", &["a.php:2"]);
}
