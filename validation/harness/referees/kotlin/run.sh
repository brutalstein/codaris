#!/bin/bash
# usage: GRADLE_LIB=/opt/gradle/lib run.sh <repo dir> <out.json>: the calls of a Kotlin project as the Kotlin compiler
# resolves them. The compiler is the one that Gradle brings along (kotlin-compiler-embeddable 2.0.21).
set -e
D=$(dirname "$(readlink -f "$0")"); T=$(mktemp -d); CP=$(echo "$GRADLE_LIB"/{kotlin-*,kotlinx-coroutines-core*,annotations-*,trove4j-*}.jar | tr ' ' ':')
java -cp "$CP" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -no-stdlib -no-reflect -cp "$CP" -d "$T" "$D/src/Oracle.kt"
java -Xmx5g -Xss64m -cp "$T:$CP" OracleKt "$1" "$2"
