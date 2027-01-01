"""The comparison of call graphs (referees/rivals.py, and referees/rescore.py beside it) on small projects whose answers are known by hand."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent / "referees"
sys.path.insert(0, str(HERE))
PARSERS = all(importlib.util.find_spec(m) for m in ("tree_sitter", "tree_sitter_java", "tree_sitter_typescript", "tree_sitter_cpp", "tree_sitter_c_sharp"))

JAVA = """class A {
  void run(int a) { one(); }
  void run(String s) {
    run(1); lib();
  }
  void one() {}
  A() {}
  A make() { return new A(); }
  void other() { unknown(); Runnable r = this::one; }
}
"""
CALLS = [["A.java", 2, "one", ["A.java", 6, "one"]], ["A.java", 4, "run", ["A.java", 2, "run"]], ["A.java", 4, "lib", "library"],
         ["A.java", 8, "A", ["A.java", 7, "A"]], ["A.java", 9, "unknown", None]]


def edge(caller, target, file="A.java", to="A.java"):
    return [file, *caller, to, *target]


RUN_INT, RUN_TEXT, ONE, NEW, MAKE, OTHER, CLASS = (2, 2, "run"), (3, 5, "run"), (6, 6, "one"), (7, 7, "A"), (8, 8, "make"), (9, 9, "other"), (1, 10, "A")
RIGHT = [edge(RUN_INT, ONE), edge(RUN_TEXT, RUN_INT), edge(MAKE, NEW)]


@unittest.skipUnless(PARSERS, "needs the tree-sitter packages of PyPI")
class CallScoringTests(unittest.TestCase):
    def score(self, files, referee, **tools):
        import rivals
        with tempfile.TemporaryDirectory(prefix="codaris-calls-") as folder:
            root = Path(folder)
            for name, text in files.items():
                (root / "project").mkdir(exist_ok=True)
                (root / "project" / name).write_text(text)
            (root / "out").mkdir()
            for tool, edges in tools.items():
                (root / "out" / f"{tool}.json").write_text(json.dumps({"s": 0, "edges": edges}))
            truth = root / "truth.json"
            truth.write_text(json.dumps({"files": sorted(files), **referee}))
            said = io.StringIO()
            with contextlib.redirect_stdout(said):
                rivals.score(root / "project", truth, root / "out")
            again = None
            if shutil.which("ctags"):
                import rescore
                again = rescore.main(root / "project", truth, root / "out")
            return json.loads(said.getvalue()), again

    def java(self, *more, without=()):
        said, again = self.score({"A.java": JAVA}, {"sites": CALLS}, tool=[e for e in RIGHT if e not in without] + list(more))
        if again:
            for what in ("precision", "recall"):
                self.assertAlmostEqual(said["tool"][what], again["tool"][what], delta=0.1, msg=what)
        return said["tool"]

    def test_all_right(self):
        said = self.java()
        self.assertEqual((said["edges"], said["found"], said["precision"], said["recall"]), (3, 3, 100, 100))

    def test_an_overload_of_the_right_one_is_wrong_and_told_apart(self):
        said = self.java(edge(RUN_TEXT, RUN_TEXT))
        self.assertEqual((said["precision"], said["lenient_precision"], said["recall"], said["overload"]), (75, 100, 100, 1))

    def test_only_the_wrong_overload_finds_nothing(self):
        said = self.java(edge(RUN_TEXT, RUN_TEXT), without=RIGHT[1:2])
        self.assertEqual((said["precision"], said["recall"]), (66.67, 66.67))

    def test_the_class_stands_for_its_constructor(self):
        said = self.java(edge(MAKE, CLASS), without=RIGHT[2:])
        self.assertEqual((said["precision"], said["recall"]), (100, 100))

    def test_what_nothing_there_names_is_wrong(self):
        said = self.java(edge(RUN_INT, MAKE))
        self.assertEqual((said["precision"], said["nothing there names it"]), (75, 1))

    def test_what_cannot_be_judged_is_left_out_and_counted(self):
        said = self.java(edge(OTHER, ONE), edge(CLASS, ONE), edge((0, 0, "__module__"), ONE), edge(RUN_INT, (0, 0, "")))
        self.assertEqual((said["precision"], said["named, not called"], said["caller is no function"], said["target is no function"]), (100, 1, 2, 1))

    def test_a_tool_cannot_widen_its_caller(self):
        import rivals  # `rescore.py` takes the tool's word for the span, so only this one is asked
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "A.java").write_text(JAVA)
            project = rivals.Project(Path(folder))
            self.assertEqual(project.get(project.definition("A.java", 2, 10, "run"))[:3], (2, 2, 2))

    def test_a_missing_edge_lowers_recall_only(self):
        said = self.java(without=RIGHT[:1])
        self.assertEqual((said["precision"], said["recall"]), (100, 66.67))

    def test_a_librarys_function_taken_for_the_projects_is_wrong(self):
        files = {"A.java": JAVA, "B.java": "class B {\n  void lib() {}\n}\n"}
        said, _ = self.score(files, {"sites": CALLS}, tool=RIGHT + [edge(RUN_TEXT, (2, 2, "lib"), to="B.java")])
        self.assertEqual((said["tool"]["precision"], said["tool"]["wrong"]), (75, 1))

    def test_signatures_of_one_typescript_function_are_one(self):
        text = "export function f(a: string): void;\nexport function f(a: number): void;\nexport function f(a: any): void {}\nfunction g() { f(1); }\n"
        said, _ = self.score({"a.ts": text}, {"sites": [["a.ts", 4, "f", ["a.ts", 2]]]}, tool=[edge((4, 4, "g"), (3, 3, "f"), "a.ts", "a.ts")])
        self.assertEqual((said["tool"]["precision"], said["tool"]["recall"]), (100, 100))

    def test_calls_outside_named_functions_are_not_asked_for(self):
        text = "function f() {}\nf();\ntest('x', () => { f(); });\nfunction g() { [1].map(() => f()); }\n"
        said, _ = self.score({"a.ts": text}, {"sites": [["a.ts", n, "f", ["a.ts", 1]] for n in (2, 3, 4)]}, tool=[edge((4, 4, "g"), (1, 1, "f"), "a.ts", "a.ts")])
        self.assertEqual((said["tool"]["edges"], said["tool"]["recall"]), (1, 100))

    def test_what_the_compiler_calls_by_itself_is_not_asked_for(self):
        text = "struct S { S(int) {} };\nvoid take(S s) {}\nvoid go() { take(1); }\n"
        sites = [["a.cpp", 3, "take", [["a.cpp", 2, "take"]], ["a.cpp", 3]], ["a.cpp", 3, "S", [["a.cpp", 1, "S"]], ["a.cpp", 3]]]
        said, _ = self.score({"a.cpp": text}, {"units": 1, "defs": [["a.cpp", 3, 3, "go"]], "sites": sites},
                             tool=[edge((3, 3, "go"), (2, 2, "take"), "a.cpp", "a.cpp"), edge((3, 3, "go"), (1, 1, "S"), "a.cpp", "a.cpp")])
        self.assertEqual((said["tool"]["edges"], said["tool"]["precision"], said["tool"]["recall"], said["tool"]["not written as a call"]), (1, 100, 100, 1))

    def test_an_accessor_goes_by_the_name_of_its_property(self):
        text = "class A {\n  int one;\n  static void Keep(int a) {}\n  public int One {\n    get { return one; }\n    set { Keep(value); }\n  }\n}\n"
        said, _ = self.score({"A.cs": text}, {"sites": [["A.cs", 6, "Keep", ["A.cs", 3, "Keep"]]]}, tool=[edge((4, 7, "One"), (3, 3, "Keep"), "A.cs", "A.cs")])
        self.assertEqual((said["tool"]["precision"], said["tool"]["recall"]), (100, 100))


if __name__ == "__main__":
    unittest.main()
