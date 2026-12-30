<?php
namespace Oracle;
use PhpParser\Node; use PhpParser\Node\Expr; use PHPStan\Analyser\Scope; use PHPStan\Rules\Rule; use PHPStan\Reflection\ReflectionProvider;
/** Writes down which function every call reaches, as PHPStan resolves it. */
final class Calls implements Rule {
    public function __construct(private ReflectionProvider $all) {}
    public function getNodeType(): string { return Expr\CallLike::class; }
    private function place(object $native): array|string {
        $file = $native->getFileName(); $line = $native->getStartLine();
        return $file && $line ? [$file, $line] : 'library';
    }
    private function method(object $method, string $name): array|string {
        $class = $method->getDeclaringClass();
        try { $native = $class->getNativeReflection(); return $native->hasMethod($name) ? $this->place($native->getMethod($name)) : 'magic'; }
        catch (\Throwable $e) { return 'unknown'; }
    }
    private function many(\PHPStan\Type\Type $type, string $name, Scope $scope): array {
        $to = [];
        foreach ($type->getObjectClassReflections() as $class) {
            if (!$class->hasMethod($name)) { $to[] = $class->getFileName() ? 'unknown' : 'library'; continue; }
            $to[] = $this->method($class->getMethod($name, $scope), $name);
        }
        return $to;
    }
    public function processNode(Node $node, Scope $scope): array {
        $to = []; $name = null; $at = $node;
        try {
            if ($node instanceof Expr\MethodCall || $node instanceof Expr\NullsafeMethodCall) {
                if (!$node->name instanceof Node\Identifier) return [];
                $name = $node->name->toString(); $at = $node->name; $to = $this->many($scope->getType($node->var), $name, $scope);
            } elseif ($node instanceof Expr\StaticCall) {
                if (!$node->name instanceof Node\Identifier) return [];
                $name = $node->name->toString(); $at = $node->name;
                if ($node->class instanceof Node\Name) {
                    $class = $scope->resolveName($node->class);
                    if ($this->all->hasClass($class)) { $r = $this->all->getClass($class); $to = [$r->hasMethod($name) ? $this->method($r->getMethod($name, $scope), $name) : 'unknown']; }
                } else $to = $this->many($scope->getType($node->class)->getObjectTypeOrClassStringObjectType(), $name, $scope);
            } elseif ($node instanceof Expr\FuncCall) {
                if (!$node->name instanceof Node\Name) return [];
                $name = $node->name->getLast(); $at = $node->name;
                if ($this->all->hasFunction($node->name, $scope)) { $f = $this->all->getFunction($node->name, $scope); $to = [$f->isBuiltin() || !$f->getFileName() ? 'library' : $this->place(new \ReflectionFunction($f->getName()))]; }
            } elseif ($node instanceof Expr\New_) {
                if (!$node->class instanceof Node\Name) return [];
                $name = $node->class->getLast(); $at = $node->class; $class = $scope->resolveName($node->class);
                if ($this->all->hasClass($class)) {
                    $r = $this->all->getClass($class); $native = $r->getNativeReflection();
                    $to = [$r->hasConstructor() ? $this->method($r->getConstructor(), '__construct') : $this->place($native)];
                }
            } else return [];
        } catch (\Throwable $e) {
            if ($node instanceof Expr\FuncCall) { $f = $this->all->getFunction($node->name, $scope); $to = [[$f->getFileName(), 0, $f->getName()]]; } else $to = ['unknown'];
        }
        $trait = $scope->isInTrait() ? $scope->getTraitReflection()->getFileName() : $scope->getFile();
        $from = $scope->getFunctionName();
        file_put_contents(getenv('ORACLE_OUT'), json_encode([$trait, $at->getStartLine(), $name, $to, $from]) . "\n", FILE_APPEND | LOCK_EX);
        return [];
    }
}
