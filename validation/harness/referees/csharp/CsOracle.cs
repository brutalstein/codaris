// Every call of a C# project as Roslyn resolves it. usage: CsOracle <root> <out.json> [define,define]
using System.Text.Json; using Microsoft.CodeAnalysis; using Microsoft.CodeAnalysis.CSharp; using Microsoft.CodeAnalysis.CSharp.Syntax;
var root = Path.GetFullPath(args[0]).TrimEnd('/') + "/";
var defines = args.Length > 2 ? args[2].Split(',') : new[] { "NET8_0", "NET8_0_OR_GREATER", "NET6_0_OR_GREATER", "NETCOREAPP", "NETSTANDARD2_0_OR_GREATER" };
var opt = new CSharpParseOptions(LanguageVersion.Latest, preprocessorSymbols: defines);
var skip = new[] { "/obj/", "/bin/", "/.git/" };
var trees = Directory.EnumerateFiles(root, "*.cs", SearchOption.AllDirectories).Where(f => !skip.Any(f.Contains)).OrderBy(f => f, StringComparer.Ordinal)
    .Select(f => CSharpSyntaxTree.ParseText(File.ReadAllText(f), opt, f)).ToList();
var implicits = CSharpSyntaxTree.ParseText("global using System; global using System.IO; global using System.Linq; global using System.Collections.Generic; global using System.Threading; global using System.Threading.Tasks; global using System.Net.Http;", opt, "/implicit.cs");
var refs = ((string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!).Split(':').Where(p => !p.Contains("CodeAnalysis")).Select(p => (MetadataReference)MetadataReference.CreateFromFile(p)).ToList();
var c = CSharpCompilation.Create("all", trees.Append(implicits), refs, new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary, allowUnsafe: true));
string Rel(string p) => p.StartsWith(root) ? p[root.Length..] : p;
var sites = new List<object?[]>(); var errors = 0;
Parallel.ForEach(trees, t => {
    var m = c.GetSemanticModel(t); var rows = new List<object?[]>(); var file = Rel(t.FilePath);
    // A type of a library that is not here fits nothing, or everything. With several methods of the name and the number of arguments the choice then says nothing.
    bool Lost(ITypeSymbol? t, int depth = 0) => t != null && depth < 6 && (t.TypeKind == TypeKind.Error || t is INamedTypeSymbol n && n.TypeArguments.Any(x => Lost(x, depth + 1)) || t is IArrayTypeSymbol a && Lost(a.ElementType, depth + 1));
    bool Guessed(IMethodSymbol s, SyntaxNode node) {
        var given = node switch { InvocationExpressionSyntax i => i.ArgumentList, BaseObjectCreationExpressionSyntax o => o.ArgumentList, ConstructorInitializerSyntax o => o.ArgumentList, _ => null };
        if (given == null) return false; var count = given.Arguments.Count;
        var group = new List<IMethodSymbol>();
        if (node is InvocationExpressionSyntax call) group.AddRange(m.GetMemberGroup(call.Expression).OfType<IMethodSymbol>()); else group.AddRange(s.ContainingType.InstanceConstructors);
        bool Room(IMethodSymbol x) => x.Parameters.Count(p => !p.IsOptional && !p.IsParams) <= count && (x.Parameters.Length >= count || x.Parameters.Any(p => p.IsParams));
        var alike = group.Where(Room).ToList(); if (alike.Count < 2) return false;
        return alike.Any(x => x.Parameters.Any(p => Lost(p.Type))) || given.Arguments.Any(x => Lost(m.GetTypeInfo(x.Expression).Type));
    }
    void Add(SyntaxToken name, SyntaxNode node, SymbolInfo info) {
        var s = info.Symbol as IMethodSymbol; object? to = null;
        if (s != null) {
            if (s.MethodKind is MethodKind.DelegateInvoke) to = "library";
            else if (Guessed(s, node)) to = "?";
            else {
                s = (s.ReducedFrom ?? s).OriginalDefinition; s = s.PartialImplementationPart ?? s;
                var d = s.DeclaringSyntaxReferences.FirstOrDefault()?.GetSyntax() ?? (s.MethodKind == MethodKind.Constructor ? s.ContainingType.DeclaringSyntaxReferences.FirstOrDefault()?.GetSyntax() : null);
                if (d == null) to = "library";
                else { var id = d switch { MethodDeclarationSyntax x => x.Identifier, ConstructorDeclarationSyntax x => x.Identifier, BaseTypeDeclarationSyntax x => x.Identifier, LocalFunctionStatementSyntax x => x.Identifier, DelegateDeclarationSyntax x => x.Identifier, _ => d.GetFirstToken() };
                    to = new object[] { Rel(d.SyntaxTree.FilePath), id.GetLocation().GetLineSpan().StartLinePosition.Line + 1, id.Text }; }
            }
        }
        var f = node.Ancestors().FirstOrDefault(a => a is BaseMethodDeclarationSyntax or LocalFunctionStatementSyntax or PropertyDeclarationSyntax or TypeDeclarationSyntax);
        rows.Add(new object?[] { file, name.GetLocation().GetLineSpan().StartLinePosition.Line + 1, name.Text, to, new object[] { file, f == null ? 0 : f.GetLocation().GetLineSpan().StartLinePosition.Line + 1 } });
    }
    SyntaxToken? Last(SyntaxNode? n) => n switch { SimpleNameSyntax s => s.Identifier, MemberAccessExpressionSyntax a => a.Name.Identifier, MemberBindingExpressionSyntax b => b.Name.Identifier, QualifiedNameSyntax q => q.Right.Identifier, AliasQualifiedNameSyntax q => q.Name.Identifier, _ => null };
    foreach (var n in t.GetRoot().DescendantNodes()) switch (n) {
        case InvocationExpressionSyntax i when Last(i.Expression) is { } name && !(name.Text == "nameof" && m.GetSymbolInfo(i).Symbol == null): Add(name, i, m.GetSymbolInfo(i)); break;
        case ObjectCreationExpressionSyntax o when Last(o.Type) is { } name: Add(name, o, m.GetSymbolInfo(o)); break;
        case ConstructorInitializerSyntax o: Add(o.ThisOrBaseKeyword, o, m.GetSymbolInfo(o)); break;
    }
    lock (sites) sites.AddRange(rows);
});
errors = c.GetDiagnostics().Count(d => d.Severity == DiagnosticSeverity.Error);
File.WriteAllText(args[1], JsonSerializer.Serialize(new { files = trees.Select(t => Rel(t.FilePath)), errors, sites }));
Console.WriteLine($"{trees.Count} files, {errors} errors, {sites.Count} sites, {sites.Count(s => s[3] is object[])} own, {sites.Count(s => s[3] is string)} library");
