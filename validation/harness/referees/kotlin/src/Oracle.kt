// What the Kotlin compiler binds every call of a project to. usage: Oracle <repo> <out.json>
import org.jetbrains.kotlin.com.intellij.openapi.util.Disposer
import org.jetbrains.kotlin.com.intellij.psi.*
import org.jetbrains.kotlin.cli.common.*
import org.jetbrains.kotlin.cli.common.config.*
import org.jetbrains.kotlin.cli.common.messages.*
import org.jetbrains.kotlin.cli.jvm.compiler.*
import org.jetbrains.kotlin.cli.jvm.config.*
import org.jetbrains.kotlin.config.*
import org.jetbrains.kotlin.descriptors.*
import org.jetbrains.kotlin.psi.*
import org.jetbrains.kotlin.psi.psiUtil.*
import org.jetbrains.kotlin.resolve.*
import org.jetbrains.kotlin.resolve.calls.util.*
import org.jetbrains.kotlin.resolve.calls.model.*
import org.jetbrains.kotlin.synthetic.*
import java.io.File

fun q(s: String) = "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"") + "\""

fun main(args: Array<String>) {
    val root = File(args[0]).canonicalFile
    val skip = setOf(".git", "build", ".gradle", "node_modules")
    val all = root.walkTopDown().onEnter { it.name !in skip }.filter { it.isFile }.toList()
    val kt = all.filter { it.extension == "kt" }
    val javaRoots = all.filter { it.extension == "java" }
    val c = CompilerConfiguration()
    c.put(CommonConfigurationKeys.MODULE_NAME, "m")
    c.put(CLIConfigurationKeys.MESSAGE_COLLECTOR_KEY, MessageCollector.NONE)
    c.put(CommonConfigurationKeys.LANGUAGE_VERSION_SETTINGS, LanguageVersionSettingsImpl(LanguageVersion.KOTLIN_1_9, ApiVersion.KOTLIN_1_9,
        mapOf(AnalysisFlags.skipPrereleaseCheck to true),
        mapOf(LanguageFeature.ContextReceivers to LanguageFeature.State.ENABLED, LanguageFeature.MultiPlatformProjects to LanguageFeature.State.ENABLED)))
    c.addKotlinSourceRoots(kt.map { it.path })
    // A Java root is the folder its package starts in.
    val roots = HashSet<String>()
    for (f in javaRoots) {
        val pkg = f.useLines { l -> l.map { it.trim() }.firstOrNull { it.startsWith("package ") } }?.removePrefix("package ")?.substringBefore(";")?.trim() ?: ""
        var dir: File? = f.parentFile
        for (p in pkg.split(".").filter { it.isNotEmpty() }.reversed()) dir = if (dir?.name == p) dir.parentFile else null
        if (dir != null) roots.add(dir.path)
    }
    c.addJavaSourceRoots(roots.map { File(it) })
    c.addJvmClasspathRoots(System.getProperty("java.class.path").split(":").map { File(it) }.filter { it.name.startsWith("kotlin-stdlib") || it.name.startsWith("kotlinx-coroutines") || it.name.startsWith("kotlin-reflect") })
    c.put(JVMConfigurationKeys.JDK_HOME, File(System.getProperty("java.home")))
    c.configureJdkClasspathRoots()
    val d = Disposer.newDisposable()
    val env = KotlinCoreEnvironment.createForProduction(d, c, EnvironmentConfigFiles.JVM_CONFIG_FILES)
    val files = env.getSourceFiles()
    System.err.println("files ${files.size} java roots ${roots.size}")
    val trace = CliBindingTrace(env.project)
    TopDownAnalyzerFacadeForJVM.analyzeFilesWithJavaIntegration(env.project, files, trace, c, { scope -> env.createPackagePartProvider(scope) })
    val b = trace.bindingContext
    val lines = HashMap<PsiFile, IntArray>()
    fun line(e: PsiElement): Int { val f = e.containingFile; val starts = lines.getOrPut(f) { val t = f.text; IntArray(1) { 0 } + t.indices.filter { t[it] == '\n' }.map { it + 1 } }
        val i = starts.binarySearch(e.textOffset); return if (i >= 0) i + 1 else -i - 1 }
    fun path(f: PsiFile): String? = f.virtualFile?.path?.let { File(it).canonicalFile }?.let { if (it.startsWith(root)) it.relativeTo(root).path else null }
    val out = StringBuilder("{\"files\":[" + files.mapNotNull { path(it) }.joinToString(",") { q(it) } + "],\"sites\":[")
    // Where a type of a missing library is among the parameters, the compiler cannot choose among several of one name.
    val names = HashMap<String, Int>(); for (f in files) f.accept(object : KtTreeVisitorVoid() { override fun visitNamedFunction(e: KtNamedFunction) { super.visitNamedFunction(e); names.merge(e.name ?: "", 1, Int::plus) } })
    fun vague(t: DeclarationDescriptor) = t is FunctionDescriptor && t !is ConstructorDescriptor && (names[t.name.asString()] ?: 0) > 1 && t.valueParameters.any { org.jetbrains.kotlin.types.error.ErrorUtils.containsErrorType(it.type) }
    var n = 0; var open = 0; var bad = 0
    fun from(e: PsiElement): String { val f = e.getParentOfType<KtDeclarationWithBody>(true); return if (f == null) "null" else "[" + q(path(f.containingFile) ?: "") + "," + line(f) + "]" }
    fun put(at: PsiElement, name: String, call: ResolvedCall<*>?) {
        if (call == null) { open++; return }
        // `Shelf(3)` of an object with an `invoke` of its own; of a function in a variable nobody wrote one.
        if (call is VariableAsFunctionResolvedCall) return put(at, name, call.functionCall)
        var t: DeclarationDescriptor = call.resultingDescriptor
        if (t is org.jetbrains.kotlin.types.error.ErrorFunctionDescriptor || org.jetbrains.kotlin.types.error.ErrorUtils.isError(t)) { open++; return }
        if (t is CallableMemberDescriptor) { t = DescriptorUtils.unwrapFakeOverride(t as CallableMemberDescriptor); if ((t as CallableMemberDescriptor).kind == CallableMemberDescriptor.Kind.SYNTHESIZED && t !is ConstructorDescriptor) { return } }
        if (vague(t)) { open++; return }
        if (t.name.asString() == "invoke" && (t.containingDeclaration as? ClassDescriptor)?.let { org.jetbrains.kotlin.builtins.functions.FunctionClassDescriptor::class.java.isInstance(it) } == true) return
        var s = try { DescriptorToSourceUtils.getSourceFromDescriptor(t.original) } catch (e: Throwable) { null }
        if (s == null && t is ConstructorDescriptor) s = DescriptorToSourceUtils.getSourceFromDescriptor(t.containingDeclaration)
        if (s is KtPrimaryConstructor) s = s.getContainingClassOrObject()
        if (s is KtParameter) return
        val p = s?.containingFile?.let { path(it) }
        if (n++ > 0) out.append(",\n")
        out.append("[" + q(path(at.containingFile) ?: "") + "," + line(at) + "," + q(name) + "," + (if (p == null) "\"library\"" else "[" + q(p) + "," + line(s!!) + "," + q(t.name.asString()) + "]") + "," + from(at) + "]")
    }
    for (f in files) f.accept(object : KtTreeVisitorVoid() {
        fun ann(e: PsiElement) = e.getParentOfType<KtAnnotationEntry>(false) != null
        override fun visitCallExpression(e: KtCallExpression) { super.visitCallExpression(e)
            val callee = e.calleeExpression as? KtSimpleNameExpression ?: return
            if (!ann(e)) try { put(callee, callee.getReferencedName(), e.getResolvedCall(b)) } catch (x: Throwable) { bad++ } }
        override fun visitBinaryExpression(e: KtBinaryExpression) { super.visitBinaryExpression(e)
            if (e.operationReference.getReferencedNameElementType() == org.jetbrains.kotlin.lexer.KtTokens.IDENTIFIER) try { put(e.operationReference, e.operationReference.getReferencedName(), e.getResolvedCall(b)) } catch (x: Throwable) { bad++ } }
        override fun visitSuperTypeCallEntry(e: KtSuperTypeCallEntry) { super.visitSuperTypeCallEntry(e)
            val r = e.typeAsUserType?.referenceExpression ?: return
            try { put(r, r.getReferencedName(), e.getResolvedCall(b)) } catch (x: Throwable) { bad++ } }
    })
    out.append("],\"open\":$open,\"errors\":[]}")
    File(args[1]).writeText(out.toString()); System.err.println("sites $n open $open bad $bad"); System.exit(0)
}
