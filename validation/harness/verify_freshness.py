"""Portable end-to-end filesystem freshness regression suite for Codaris.

Verifies that a Codaris binary detects same-size edits with restored mtimes
older than the 2-second racy guard, rapid edits, atomic replacement, delete+recreate,
renames, Git branch switching, manifest/trace updates, and interrupted-index recovery.

When `--vulnerable-binary` (e.g. clean v0.4.0) is provided on Windows, also proves
that the original vulnerable fast path FAILS the restored-timestamp regression while
the candidate PASSES it.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from common import isolated_env


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def run_cmd(
    exe: Path,
    cwd: Path,
    env: dict[str, str],
    *args: str,
    timeout: int = 120,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(exe), *args],
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def parse_metrics(stderr: str) -> dict[str, int] | None:
    for line in stderr.splitlines():
        if line.startswith("CODARIS_SYNC_METRICS:"):
            return json.loads(line.split(":", 1)[1])
    return None


def restored_mtime_probe(exe: Path) -> dict[str, object]:
    """Run the restored-mtime fast-path probe against one binary and return structured evidence."""
    with tempfile.TemporaryDirectory(prefix="codaris-fresh-probe-") as td:
        root = Path(td) / "project"
        state = Path(td) / "state"
        (root / "src").mkdir(parents=True)
        src = root / "src" / "lib.rs"
        src.write_text("pub fn alpha_one() {}\n", encoding="utf-8")
        old_ns = int((time.time() - 120) * 1_000_000_000)
        os.utime(src, ns=(old_ns, old_ns))

        env = isolated_env(state)
        env["CODARIS_SYNC_METRICS"] = "1"
        init = run_cmd(exe, root, env, "index")
        if init.returncode != 0:
            return {"passed": False, "error": f"initial index failed: {init.stderr[-300:]}"}

        # Wait >3s so both mtime and kernel ctime/ChangeTime predate the 2-second racy guard.
        time.sleep(3.1)
        warm = run_cmd(exe, root, env, "index")
        warm_metrics = parse_metrics(warm.stderr)

        before = src.stat()
        src.write_text("pub fn alpha_two() {}\n", encoding="utf-8")
        os.utime(src, ns=(before.st_atime_ns, before.st_mtime_ns))
        after = src.stat()
        assert after.st_size == before.st_size
        assert after.st_mtime_ns == before.st_mtime_ns

        resync = run_cmd(exe, root, env, "index")
        resync_metrics = parse_metrics(resync.stderr)
        find_new = run_cmd(exe, root, env, "search", "alpha_two")
        find_old = run_cmd(exe, root, env, "search", "alpha_one")

        detected = "Indexed 1 changed" in resync.stdout
        found_new = "src/lib.rs:1" in find_new.stdout and "alpha_two" in find_new.stdout
        old_absent = "alpha_one" not in find_old.stdout or "0 hits;" in find_old.stdout
        return {
            "passed": bool(detected and found_new and old_absent),
            "detected_change": detected,
            "found_new": found_new,
            "old_absent": old_absent,
            "warm_stdout": warm.stdout.strip(),
            "warm_metrics": warm_metrics,
            "resync_stdout": resync.stdout.strip(),
            "resync_metrics": resync_metrics,
        }


def run_suite(exe: Path) -> list[dict[str, object]]:
    checks: list[dict[str, object]] = []

    # 1. Same-size edit with restored mtime past 2-second guard.
    probe = restored_mtime_probe(exe)
    warm_metrics = probe.get("warm_metrics")
    fast_path_used = isinstance(warm_metrics, dict) and warm_metrics.get("files_read") == 0
    checks.append({
        "name": "restored_mtime_same_size_after_guard",
        "passed": bool(probe["passed"]),
        "fast_path_zero_reads_confirmed": fast_path_used,
        "detail": probe,
    })

    # 2. Rapid edits, atomic replace, delete+recreate, file & dir renames.
    with tempfile.TemporaryDirectory(prefix="codaris-fresh-ops-") as td:
        root = Path(td) / "project"
        state = Path(td) / "state"
        (root / "src" / "sub").mkdir(parents=True)
        env = isolated_env(state)
        env["CODARIS_SYNC_METRICS"] = "1"
        f_rapid = root / "src" / "rapid.rs"
        f_atom = root / "src" / "atom.rs"
        f_recr = root / "src" / "recr.rs"
        f_ren = root / "src" / "sub" / "moved.rs"
        f_rapid.write_text("pub fn rapid_00() {}\n", encoding="utf-8")
        f_atom.write_text("pub fn atom_000() {}\n", encoding="utf-8")
        f_recr.write_text("pub fn recr_000() {}\n", encoding="utf-8")
        f_ren.write_text("pub fn moved_00() {}\n", encoding="utf-8")
        old_ns = int((time.time() - 120) * 1_000_000_000)
        for p in (f_rapid, f_atom, f_recr, f_ren):
            os.utime(p, ns=(old_ns, old_ns))
        assert run_cmd(exe, root, env, "index").returncode == 0
        time.sleep(3.1)
        warm = run_cmd(exe, root, env, "index")
        assert warm.returncode == 0

        # 2a. Rapid edits within one interval
        rapid_ok = True
        st = f_rapid.stat()
        for i in range(1, 6):
            f_rapid.write_text(f"pub fn rapid_0{i}() {{}}\n", encoding="utf-8")
            os.utime(f_rapid, ns=(st.st_atime_ns, st.st_mtime_ns))
            r = run_cmd(exe, root, env, "search", f"rapid_0{i}")
            if f"rapid_0{i}" not in r.stdout or "1 hits;" not in r.stdout:
                rapid_ok = False
        checks.append({"name": "rapid_same_interval_edits", "passed": rapid_ok})

        # 2b. Atomic replace with identical size & mtime
        st = f_atom.stat()
        tmp = root / "src" / "atom.tmp"
        tmp.write_text("pub fn atom_999() {}\n", encoding="utf-8")
        os.utime(tmp, ns=(st.st_atime_ns, st.st_mtime_ns))
        os.replace(tmp, f_atom)
        r_atom = run_cmd(exe, root, env, "search", "atom_999")
        r_atom_old = run_cmd(exe, root, env, "search", "atom_000")
        checks.append({
            "name": "atomic_replace_identical_size_and_mtime",
            "passed": ("atom_999" in r_atom.stdout and "0 hits;" in r_atom_old.stdout),
        })

        # 2c. Delete and recreate with identical size & mtime
        st = f_recr.stat()
        f_recr.unlink()
        f_recr.write_text("pub fn recr_999() {}\n", encoding="utf-8")
        os.utime(f_recr, ns=(st.st_atime_ns, st.st_mtime_ns))
        r_recr = run_cmd(exe, root, env, "search", "recr_999")
        r_recr_old = run_cmd(exe, root, env, "search", "recr_000")
        checks.append({
            "name": "delete_and_recreate_identical_size_and_mtime",
            "passed": ("recr_999" in r_recr.stdout and "0 hits;" in r_recr_old.stdout),
        })

        # 2d. Directory and file rename
        (root / "src" / "sub").rename(root / "src" / "sub2")
        (root / "src" / "sub2" / "moved.rs").rename(root / "src" / "sub2" / "moved2.rs")
        r_ren = run_cmd(exe, root, env, "search", "moved_00")
        checks.append({
            "name": "file_and_directory_renames",
            "passed": ("src/sub2/moved2.rs:1" in r_ren.stdout and "src/sub/moved.rs" not in r_ren.stdout),
        })

    # 3. Git branch switching with restored mtime
    with tempfile.TemporaryDirectory(prefix="codaris-fresh-git-") as td:
        root = Path(td) / "repo"
        state = Path(td) / "state"
        root.mkdir()
        env = isolated_env(state)
        git_env = {
            **os.environ,
            "GIT_AUTHOR_NAME": "Codaris Test",
            "GIT_AUTHOR_EMAIL": "test@example.invalid",
            "GIT_COMMITTER_NAME": "Codaris Test",
            "GIT_COMMITTER_EMAIL": "test@example.invalid",
        }
        subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, env=git_env, check=True)
        (root / "lib.rs").write_text("pub fn branch_one() {}\n", encoding="utf-8")
        subprocess.run(["git", "add", "."], cwd=root, env=git_env, check=True)
        subprocess.run(["git", "commit", "-q", "-m", "main"], cwd=root, env=git_env, check=True)
        subprocess.run(["git", "checkout", "-q", "-b", "feat"], cwd=root, env=git_env, check=True)
        (root / "lib.rs").write_text("pub fn branch_two() {}\n", encoding="utf-8")
        subprocess.run(["git", "add", "."], cwd=root, env=git_env, check=True)
        subprocess.run(["git", "commit", "-q", "-m", "feat"], cwd=root, env=git_env, check=True)
        subprocess.run(["git", "checkout", "-q", "main"], cwd=root, env=git_env, check=True)
        old_ns = int((time.time() - 120) * 1_000_000_000)
        os.utime(root / "lib.rs", ns=(old_ns, old_ns))
        assert run_cmd(exe, root, env, "index").returncode == 0
        time.sleep(3.1)
        assert run_cmd(exe, root, env, "index").returncode == 0
        subprocess.run(["git", "checkout", "-q", "feat"], cwd=root, env=git_env, check=True)
        os.utime(root / "lib.rs", ns=(old_ns, old_ns))
        r_feat = run_cmd(exe, root, env, "search", "branch_two")
        r_main = run_cmd(exe, root, env, "search", "branch_one")
        checks.append({
            "name": "git_branch_switching",
            "passed": ("branch_two" in r_feat.stdout and "0 hits;" in r_main.stdout),
        })

    # 4. Manifest & trace freshness
    with tempfile.TemporaryDirectory(prefix="codaris-fresh-manifest-") as td:
        root = Path(td) / "tsproj"
        state = Path(td) / "state"
        (root / "src").mkdir(parents=True)
        env = isolated_env(state)
        cfg = root / "tsconfig.json"
        cfg.write_text('{"compilerOptions":{"baseUrl":".","paths":{"@m/*":["src/a.ts"]}}}', encoding="utf-8")
        (root / "src" / "a.ts").write_text("export function fnX(): number { return 1; }\n", encoding="utf-8")
        (root / "src" / "b.ts").write_text("export function fnX(): number { return 2; }\n", encoding="utf-8")
        (root / "src" / "u.ts").write_text('import { fnX } from "@m/k";\nexport function run(): number { return fnX(); }\n', encoding="utf-8")
        old_ns = int((time.time() - 120) * 1_000_000_000)
        for p in (cfg, root / "src" / "a.ts", root / "src" / "b.ts", root / "src" / "u.ts"):
            os.utime(p, ns=(old_ns, old_ns))
        assert run_cmd(exe, root, env, "index").returncode == 0
        time.sleep(3.1)
        assert run_cmd(exe, root, env, "index").returncode == 0
        st = cfg.stat()
        cfg.write_text('{"compilerOptions":{"baseUrl":".","paths":{"@m/*":["src/b.ts"]}}}', encoding="utf-8")
        os.utime(cfg, ns=(st.st_atime_ns, st.st_mtime_ns))
        imp = run_cmd(exe, root, env, "impact", "src/b.ts")
        checks.append({
            "name": "manifest_edit_updates_semantic_impact",
            "passed": (imp.returncode == 0 and "src/u.ts" in imp.stdout),
        })

    # 5. Interrupted indexing recovery
    with tempfile.TemporaryDirectory(prefix="codaris-fresh-kill-") as td:
        root = Path(td) / "big"
        state = Path(td) / "state"
        root.mkdir()
        env = isolated_env(state)
        for i in range(2500):
            sub = root / f"pkg_{i % 25:02d}"
            sub.mkdir(exist_ok=True)
            (sub / f"f_{i:04d}.rs").write_text(f"pub fn kill_marker_{i:04d}() -> usize {{ {i} }}\n", encoding="utf-8")
        proc = subprocess.Popen(
            [str(exe), "index"], cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        )
        time.sleep(0.15)
        was_running = proc.poll() is None
        proc.kill()
        proc.wait(timeout=30)
        recover = run_cmd(exe, root, env, "index")
        health = run_cmd(exe, root, env, "index-check")
        found = run_cmd(exe, root, env, "search", "kill_marker_2499")
        checks.append({
            "name": "interrupted_index_recovery",
            "passed": (
                recover.returncode == 0
                and health.returncode == 0
                and "2500 files, 2500 documents" in health.stdout
                and "kill_marker_2499" in found.stdout
            ),
            "killed_mid_run": was_running,
        })

    return checks


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="Candidate codaris binary")
    parser.add_argument(
        "--vulnerable-binary",
        type=Path,
        default=None,
        help="Optional v0.4.0 binary to confirm the original fast path fails the restored-mtime probe",
    )
    parser.add_argument("--out", type=Path, default=None, help="Optional JSON report path")
    args = parser.parse_args()

    exe = args.binary.resolve(strict=True)
    checks = run_suite(exe)
    report: dict[str, object] = {
        "suite": "codaris-freshness-regression-v1",
        "platform": platform.platform(),
        "os": os.name,
        "binary": str(exe),
        "binary_sha256": sha256_file(exe),
        "checks": checks,
    }
    all_ok = all(c["passed"] for c in checks)

    if args.vulnerable_binary is not None:
        vuln = args.vulnerable_binary.resolve(strict=True)
        vuln_probe = restored_mtime_probe(vuln)
        vuln_failed_as_expected = not bool(vuln_probe["passed"])
        report["vulnerable_binary"] = {
            "path": str(vuln),
            "sha256": sha256_file(vuln),
            "restored_mtime_probe": vuln_probe,
            "failed_as_expected": vuln_failed_as_expected,
        }
        if os.name == "nt":
            all_ok = all_ok and vuln_failed_as_expected

    report["status"] = "PASS" if all_ok else "FAIL"
    text = json.dumps(report, indent=2) + "\n"
    if args.out is not None:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text, encoding="utf-8")
    print(text)
    return 0 if all_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
