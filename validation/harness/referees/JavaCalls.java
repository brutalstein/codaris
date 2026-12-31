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
          /** Does a type name one that is not here, because a library is missing? */
          boolean lost(javax.lang.model.type.TypeMirror t, int depth) {
            if (t == null || depth > 6) return t == null;
            return switch (t.getKind()) {
              case ERROR -> true;
              case DECLARED -> ((javax.lang.model.type.DeclaredType) t).getTypeArguments().stream().anyMatch(x -> lost(x, depth + 1));
              case ARRAY -> lost(((javax.lang.model.type.ArrayType) t).getComponentType(), depth + 1);
              case WILDCARD -> {
                var w = (javax.lang.model.type.WildcardType) t;
                yield w.getExtendsBound() != null && lost(w.getExtendsBound(), depth + 1) || w.getSuperBound() != null && lost(w.getSuperBound(), depth + 1);
              }
              default -> false;
            };
          }
          /** javac takes a missing type for one that fits everywhere. With several methods of the name and the number of arguments its choice then says nothing. */
          boolean guessed(Element e, Tree on, List<? extends ExpressionTree> given) {
            if (!(e instanceof ExecutableElement x) || !(x.getEnclosingElement() instanceof TypeElement holder)) return false;
            Set<Element> all = new LinkedHashSet<>(task.getElements().getAllMembers(holder));
            var type = on == null ? null : trees.getTypeMirror(new TreePath(getCurrentPath(), on));
            if (type != null && task.getTypes().asElement(type) instanceof TypeElement t) all.addAll(task.getElements().getAllMembers(t));
            var alike = all.stream().filter(m -> m instanceof ExecutableElement && m.getSimpleName().equals(x.getSimpleName())).map(m -> (ExecutableElement) m)
                .filter(m -> m.getParameters().size() == given.size() || m.isVarArgs() && given.size() >= m.getParameters().size() - 1).toList();
            // Two methods that differ in missing types alone are one to javac, which then forgets the second.
            var written = trees.getTree(holder);
            long there = written == null ? 0 : written.getMembers().stream().filter(m -> m instanceof MethodTree t && t.getName().equals(x.getSimpleName()) && t.getParameters().size() == given.size()).count();
            if (Math.max(alike.size(), there) < 2) return false;
            for (var m : alike) for (var p : m.getParameters()) if (lost(p.asType(), 0)) return true;
            for (var g : given) if (!(g instanceof LambdaExpressionTree) && !(g instanceof MemberReferenceTree) && lost(trees.getTypeMirror(new TreePath(getCurrentPath(), g)), 0)) return true;
            return false;
          }
          void put(Tree node, long nameAt, String name, Element e, boolean guessed) {
            if (nameAt < 0) return;
            boolean bad = e == null || !(e instanceof ExecutableElement) || e.asType().getKind() == javax.lang.model.type.TypeKind.ERROR;
            out.println((first[0] ? "" : ",") + "[" + q(file) + "," + lm.getLineNumber(nameAt) + "," + q(name) + "," + (bad ? "null" : guessed ? "\"?\"" : place(e)) + "," + around() + "]");
            first[0] = false;
          }
          @Override public Void visitMethodInvocation(MethodInvocationTree n, Void v) {
            Tree s = n.getMethodSelect();
            String name = s instanceof MemberSelectTree m ? m.getIdentifier().toString() : s.toString();
            // The name stands at the end of what is selected.
            long end = pos.getEndPosition(u, s);
            long at = end - name.length();
            if (!(name.equals("super") && pos.getEndPosition(u, n) <= pos.getStartPosition(u, n) + 1))
              put(n, at, name, trees.getElement(new TreePath(getCurrentPath(), s)),
                  guessed(trees.getElement(new TreePath(getCurrentPath(), s)), s instanceof MemberSelectTree m ? m.getExpression() : null, n.getArguments()));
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
            put(n, pos.getStartPosition(u, n.getIdentifier()), name, e, guessed(e, null, n.getArguments()));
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
