"""Deterministic end-to-end smoke benchmark. No paid models, no network.
Build the binary from the exact clean checkout before running this script.
This is a regression suite, not a representative competitor benchmark.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import statistics
import subprocess
import tempfile
from pathlib import Path

from common import REPO, isolated_env
from mcp_client import McpProcess


def git(*args):
    return subprocess.check_output(["git", *args], cwd=REPO, text=True).strip()


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--binary", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--reps", type=int, default=15)
    args = ap.parse_args()
    if args.reps < 5:
        ap.error("at least five repetitions")
    exe = args.binary.resolve(strict=True)
    sha = git("rev-parse", "HEAD")
    dirty = bool(git("status", "--porcelain", "--untracked-files=no"))
    version = subprocess.check_output([str(exe), "--version"], text=True).strip()
    results = {
        "suite": "system-calls-regression-v1",
        "source_commit": sha,
        "tracked_checkout_dirty": dirty,
        "binary_version": version,
        "binary_sha256": hashlib.sha256(exe.read_bytes()).hexdigest(),
        "harness_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "platform": platform.platform(),
        "python": platform.python_version(),
        "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
        "ci_run_id": os.environ.get("GITHUB_RUN_ID"),
        "repetitions": args.reps,
        "cases": [],
        "limitations": ["authored fixtures, not independent corpus", "latency descriptive only", "no agent/model calls"],
    }
    if dirty:
        raise SystemExit("tracked source checkout is dirty")
    with tempfile.TemporaryDirectory(prefix="codaris-evidence-") as tmp:
        base = Path(tmp)
        for lang, manifest, source, body, owner, good, bad, start, target in [
            ("rust", "Cargo.toml", "src/lib.rs",
             "struct A;\nstruct B;\nimpl A { fn flush(&self) {} }\nimpl B { fn flush(&self) {} }\nfn yes(a: A) { a.flush(); }\nfn no(b: B) { b.flush(); }\n",
             "A::flush", 5, 6, 5, 3),
            ("go", "go.mod", "main.go",
             "package fixture\n\ntype A struct{}\ntype B struct{}\nfunc (a A) Flush() {}\nfunc (b B) Flush() {}\nfunc yes(a A) { a.Flush() }\nfunc no(b B) { b.Flush() }\n",
             "A.Flush", 7, 8, 7, 5),
        ]:
            project = base / lang
            project.mkdir()
            (project / source).parent.mkdir(parents=True, exist_ok=True)
            (project / manifest).write_text(
                '[package]\nname = "fixture"\nversion = "0.1.0"\n' if lang == "rust" else "module example.org/fixture\n\ngo 1.22\n",
                encoding="utf-8")
            (project / source).write_text(body, encoding="utf-8")
            env = isolated_env(base / (lang + "-state"))
            subprocess.run([str(exe), "index"], cwd=project, env=env, check=True, capture_output=True)
            mcp = McpProcess(exe, project, env)
            try:
                queries = [
                    ("trace", "codaris_trace", {"relationship": "callers", "symbol": f"{source}:{target}", "format": "json"}),
                    ("context", "codaris_context", {"task": f"who calls `{owner}`?", "budget_tokens": 8000, "format": "json"}),
                    ("investigate", "codaris_investigate", {"from": f"{source}:{start}", "to": f"{source}:{target}", "follow": ["call"], "format": "json", "budget_tokens": 8000}),
                    ("reverse_missing", "codaris_investigate", {"from": f"{source}:{target}", "to": f"{source}:{start}", "format": "json", "budget_tokens": 8000}),
                ]
                for case, tool, query in queries:
                    row = {"language": lang, "case": case, "samples_ms": [], "errors": [], "passed": 0}
                    results["cases"].append(row)
                    for _ in range(args.reps):
                        try:
                            payload, raw, elapsed, error = mcp.call_tool(tool, query, timeout=30)
                            row["samples_ms"].append(elapsed * 1000)
                            if error or not isinstance(payload, dict):
                                raise ValueError("MCP error or invalid JSON: " + raw[:200])
                            if case in ("trace", "context"):
                                entries = payload["rows" if case == "trace" else "evidence"]
                                actual = {(e["path"], e["line"]) for e in entries if e.get("tier") == "inferred" and e.get("kind") == "call"}
                                ok = (source, good) in actual and (source, bad) not in actual
                            elif case == "investigate":
                                paths = payload.get("paths", [])
                                ok = any(len(p["hops"]) == 1 and p["hops"][0]["from"]["line"] == start
                                         and p["hops"][0]["to"]["line"] == target
                                         and p["hops"][0]["tier"] == "inferred" for p in paths)
                            else:
                                ok = not payload.get("paths") and payload.get("searched_every_known_step") is False
                            if ok:
                                row["passed"] += 1
                            else:
                                row["errors"].append("semantic assertion failed")
                        except Exception as exc:
                            row["errors"].append(str(exc)[:300])
                            break
                    row["p50_ms"] = statistics.median(row["samples_ms"]) if row["samples_ms"] else None
            finally:
                mcp.close()
    results["passed"] = all(c["passed"] == args.reps and not c["errors"] for c in results["cases"])
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(results, indent=2))
    return 0 if results["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
