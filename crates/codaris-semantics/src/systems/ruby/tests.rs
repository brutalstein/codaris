//! What a call is bound to in Ruby.

use super::super::tests::{check, told_apart};

#[test]
fn methods_are_told_apart_by_the_values_that_reach_a_place() {
    let code = "\
class Cat
  def call = self
end
class Dog
  def call = Cat.new
end
def run(pet, any)
  pet.call
  any.call
end
run(Dog.new, gets)
pet = rand > 1 ? Cat.new : Dog.new
pet.call
Dog.new.call.call
[Cat.new, Cat.new].each { |one| one.call }
{ a: Dog.new, b: Cat.new }[:b].call
";
    told_apart(
        &[("a.rb", code)],
        "call",
        &[
            (
                "a.rb:2",
                &["?a.rb:9", "a.rb:13", "a.rb:14", "a.rb:15", "a.rb:16"],
            ),
            ("a.rb:5", &["a.rb:8", "?a.rb:9", "a.rb:13", "a.rb:14"]),
        ],
    );
}

#[test]
fn names_go_through_modules_and_reopened_classes() {
    let all = [
        ("lib/shop.rb", "module Shop\n  class Store\n    def get; end\n  end\n  Old = Store\nend\n"),
        ("lib/more.rb", "class Shop::Store\n  def more = get\nend\n"),
        ("lib/store.rb", "class Store\n  def get; end\nend\n"),
        (
            "lib/web.rb",
            "module Shop\n  class Web\n    def run\n      Store.new.get\n      ::Store.new.get\n      Old.new.get\n    end\n  end\nend\nStore.new.get\n",
        ),
    ];
    told_apart(
        &all,
        "get",
        &[
            (
                "lib/shop.rb:3",
                &["lib/more.rb:2", "lib/web.rb:4", "lib/web.rb:6"],
            ),
            ("lib/store.rb:2", &["lib/web.rb:5", "lib/web.rb:10"]),
        ],
    );
}

#[test]
fn methods_are_looked_up_in_the_order_ruby_does() {
    let code = "\
module Loud
  def name = super.upcase
end
module Tools
  def self.included(base)
    base.extend(Made)
  end
  module Made
    def build = new
  end
  def help; end
end
class Base
  def name = ''
  def run = draw
end
class Dot < Base
  include Tools
  prepend Loud
  def name = super
  def draw = help
end
Dot.build.name
Dot.build.run
";
    let all = [("a.rb", code)];
    told_apart(
        &all,
        "name",
        // What is asked for by the prepended module may be what runs for those it stands before.
        &[
            ("a.rb:14", &["a.rb:20"]),
            ("a.rb:2", &["~a.rb:2", "~a.rb:20", "a.rb:23"]),
            ("a.rb:20", &["a.rb:2"]),
        ],
    );
    check(&all, "build", &["a.rb:23", "a.rb:24"]);
    check(&all, "help", &["a.rb:21"]);
    check(&all, "run", &["a.rb:24"]);
    check(&all, "draw", &["a.rb:15"]);
}

#[test]
fn values_go_through_instance_variables_accessors_and_blocks() {
    let code = "\
class Line
  def total; end
end
class Order
  attr_reader :lines
  def initialize(owner:, **options)
    @lines = []
    @owner = owner
    @first = options[:first]
  end
  def add(line)
    @lines << line
    self
  end
  def each(&block)
    @lines.each(&block)
  end
  def self.open(*args, **options)
    order = new(*args, **options)
    yield order
  end
  def go
    @owner.total
    @first.total
    lines.map(&:total)
    each { |one| one.total }
  end
end
Order.open(owner: Line.new, first: Line.new) do |order|
  order.add(Line.new).lines.first.total
end
";
    let uses = ["a.rb:23", "a.rb:24", "a.rb:25", "a.rb:26", "a.rb:30"];
    check(&[("a.rb", code)], "total", &uses);
    check(&[("a.rb", code)], "add", &["a.rb:30"]);
}

#[test]
fn a_block_can_run_on_something_else_and_be_kept_for_later() {
    let code = "\
class Task
  def initialize(&block)
    @actions = []
    @actions << block
  end
  def run
    @actions.each { |action| action.call(self) }
  end
  def name; end
end
class Page
  def title; end
  def self.draw(&block)
    new.instance_eval(&block)
  end
end
Task.new { |task| task.name }
Page.draw { title }
Page.new.instance_eval do
  title
end
";
    let all = [("a.rb", code)];
    check(&all, "name", &["a.rb:17"]);
    check(&all, "title", &["a.rb:18", "a.rb:20"]);
}

#[test]
fn what_is_made_is_reached_by_new() {
    let code = "\
class Base
  def initialize(name); end
end
class Sub < Base
end
class Plain
end
Point = Struct.new(:x) do
  def far = x
end
Broken = Class.new(StandardError) do
  def why; end
end
Sub.new(1)
Base.new(2)
Plain.new
Point.new(1).far
begin
  raise Broken
rescue Broken => e
  e.why
end
local = Class.new(Base) do
  def deep; end
end
local.new(3).deep
";
    let all = [("a.rb", code)];
    check(&all, "Base.initialize", &["a.rb:14", "a.rb:15", "a.rb:26"]);
    check(&all, "Plain", &["a.rb:16"]);
    check(&all, "far", &["a.rb:17"]);
    check(&all, "why", &["a.rb:21"]);
    check(&all, "deep", &["a.rb:26"]);
}

#[test]
fn comments_checks_and_other_names_say_what_a_value_is() {
    let code = "\
class Store
  def get; end
  alias fetch get
  def self.main; end
end
class App
  extend Forwardable
  def_delegators :@store, :get
  # @param store [Store] where things are
  # @return [Store]
  def initialize(store)
    @store = store
  end
  def look(any)
    any.get if any.is_a?(Store)
    case any
    when Store then any.fetch
    end
    send(:look, any)
  end
end
App.new(nil).get
Store.main
";
    let all = [("a.rb", code)];
    check(&all, "Store.get", &["a.rb:15", "a.rb:17"]);
    check(&all, "App.get", &["a.rb:22"]);
    check(&all, "look", &["a.rb:19"]);
    check(&all, "main", &["a.rb:23"]);
}

#[test]
fn odd_source_is_read_without_a_fall() {
    let nested = format!("{}1{}", "[".repeat(2000), "]".repeat(2000));
    let circle =
        "class A < B\n  def go = go\nend\nclass B < A\nend\nmodule M\n  include M\nend\nA.new.go\n";
    let all = [
        ("a.rb", "class\n  def (\n end end }"),
        ("b.rb", nested.as_str()),
        ("c.rb", circle),
        ("d.rb", ""),
    ];
    check(&all, "go", &["c.rb:2", "c.rb:9"]);
}
