import com.sun.source.tree.*;
import com.sun.source.util.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.stream.*;
import javax.lang.model.element.*;
import javax.tools.*;

/** Every call of a Java project as javac itself resolves it. args: project root, output, extra class path */
public class JavaOracle {
  static Path root;
  static String rel(CompilationUnitTree u) { return root.relativize(Path.of(u.getSourceFile().toUri())).toString(); }
  static String q(String s) { return "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"") + "\""; }

  public static void main(String[] a) throws Exception {
    root = Path.of(a[0]).toRealPath();
    List<Path> files;
    try (var s = Files.walk(root)) {
      files = s.filter(p -> p.toString().endsWith(".java") && !p.toString().contains("/.git/")
          && !p.getFileName().toString().equals("module-info.java") && !p.getFileName().toString().equals("package-info.java"))
          .sorted().collect(Collectors.toList());
    }
    // One declaration of a class per compilation: later copies (tests of other modules, templates) are left out.
    Set<String> seen = new HashSet<>();
    List<Path> once = new ArrayList<>();
    for (Path f : files) {
      String text = Files.readString(f, StandardCharsets.ISO_8859_1);
      var m = java.util.regex.Pattern.compile("(?m)^\\s*package\\s+([\\w.]+)").matcher(text);
      String name = (m.find() ? m.group(1) : "") + "." + f.getFileName();
      if (seen.add(name)) once.add(f);
    }
    JavaCompiler c = ToolProvider.getSystemJavaCompiler();
    int[] errors = {0};
    DiagnosticListener<JavaFileObject> quiet = d -> { if (d.getKind() == Diagnostic.Kind.ERROR) errors[0]++; };
    var fm = c.getStandardFileManager(quiet, null, StandardCharsets.UTF_8);
    List<String> opts = new ArrayList<>(List.of("-proc:none", "-Xmaxerrs", "1000000", "-nowarn", "-XDshould-stop.ifError=FLOW", "-XDshould-stop.at=FLOW"));
    if (a.length > 2) { opts.add("-classpath"); opts.add(a[2]); }
    JavacTask task = (JavacTask) c.getTask(new PrintWriter(Writer.nullWriter()), fm, quiet, opts, null, fm.getJavaFileObjectsFromPaths(once));
    List<CompilationUnitTree> units = new ArrayList<>();
    for (var u : task.parse()) units.add(u);
    try { task.analyze(); } catch (Throwable t) { System.err.println("analyze: " + t); }
    Trees trees = Trees.instance(task);
    var pos = trees.getSourcePositions();
    try (PrintWriter out = new PrintWriter(a[1], StandardCharsets.UTF_8)) {
      out.println("{\"files\":" + once.stream().map(f -> q(root.relativize(f).toString())).collect(Collectors.joining(",", "[", "]")) + ",\"errors\":" + errors[0] + ",\"sites\":[");
      boolean[] first = {true};
      for (var u : units) {
        String file = rel(u);
        LineMap lm = u.getLineMap();
        new TreePathScanner<Void, Void>() {
          String place(Element e) {
            if (e == null) return "null";
            TreePath p = trees.getPath(e);
            if (p == null && e.getKind() == ElementKind.CONSTRUCTOR) p = trees.getPath(e.getEnclosingElement());
            if (p == null) return "\"library\"";
            var unit = p.getCompilationUnit();
            Tree t = p.getLeaf();
            long at = pos.getStartPosition(unit, t);
            // Of an implicit constructor: the class.
            boolean implicit = t instanceof MethodTree mt && mt.getName().contentEquals("<init>")
                && pos.getEndPosition(unit, t) <= at + 1;
            if (implicit || t instanceof MethodTree && at < 0) {
              TreePath q = trees.getPath(e.getEnclosingElement());
              if (q != null) { unit = q.getCompilationUnit(); t = q.getLeaf(); at = pos.getStartPosition(unit, t); }
            }
            return "[" + q(rel(unit)) + "," + unit.getLineMap().getLineNumber(Math.max(at, 0)) + "," + q(e.getSimpleName().contentEquals("<init>") ? e.getEnclosingElement().getSimpleName().toString() : e.getSimpleName().toString()) + "]";
          }
          String around() {
            for (TreePath p = getCurrentPath().getParentPath(); p != null; p = p.getParentPath()) {
              if (p.getLeaf() instanceof MethodTree m) {
                if (pos.getEndPosition(u, m) > pos.getStartPosition(u, m)) return "[" + q(file) + "," + lm.getLineNumber(pos.getStartPosition(u, m)) + "]";
              }
              if (p.getLeaf() instanceof ClassTree k) return "[" + q(file) + "," + lm.getLineNumber(pos.getStartPosition(u, k)) + "]";
            }
            return "null";
          }
          void put(Tree node, long nameAt, String name, Element e) {
            if (nameAt < 0) return;
            boolean bad = e == null || !(e instanceof ExecutableElement) || e.asType().getKind() == javax.lang.model.type.TypeKind.ERROR;
            out.println((first[0] ? "" : ",") + "[" + q(file) + "," + lm.getLineNumber(nameAt) + "," + q(name) + "," + (bad ? "null" : place(e)) + "," + around() + "]");
            first[0] = false;
          }
          @Override public Void visitMethodInvocation(MethodInvocationTree n, Void v) {
            Tree s = n.getMethodSelect();
            String name = s instanceof MemberSelectTree m ? m.getIdentifier().toString() : s.toString();
            // The name stands at the end of what is selected.
            long end = pos.getEndPosition(u, s);
            long at = end - name.length();
            if (!(name.equals("super") && pos.getEndPosition(u, n) <= pos.getStartPosition(u, n) + 1))
              put(n, at, name, trees.getElement(new TreePath(getCurrentPath(), s)));
            return super.visitMethodInvocation(n, v);
          }
          @Override public Void visitNewClass(NewClassTree n, Void v) {
            Element e = trees.getElement(getCurrentPath());
            // An anonymous class calls the constructor of what it extends.
            if (n.getClassBody() != null && e != null) {
              var type = trees.getTypeMirror(new TreePath(getCurrentPath(), n.getIdentifier()));
              Element parent = type == null ? null : task.getTypes().asElement(type);
              if (parent != null && parent.getKind().isInterface()) return super.visitNewClass(n, v);
              e = null;
              if (parent != null) for (Element m : parent.getEnclosedElements()) {
                if (m instanceof ExecutableElement x && m.getKind() == ElementKind.CONSTRUCTOR && x.getParameters().size() == n.getArguments().size()) {
                  if (e != null) { e = null; break; }
                  e = m;
                }
              }
            }
            String name = n.getIdentifier().toString().replaceAll("<.*", "").replaceAll(".*\\.", "").replaceAll("@\\S+ ", "");
            put(n, pos.getStartPosition(u, n.getIdentifier()), name, e);
            return super.visitNewClass(n, v);
          }
        }.scan(u, null);
        out.flush();
      }
      out.println("]}");
    }
    System.err.println(once.size() + " files, " + errors[0] + " errors");
  }
}
