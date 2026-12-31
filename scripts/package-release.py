#!/usr/bin/env python3
"""Deterministic cross-platform release packager for Codaris.

Packages:
  1. Main CLI + public docs + plugin archive:
       dist/codaris-<platform>.zip (Windows) or .tar.gz (macOS / Linux)
       dist/codaris-<platform>.sha256
       dist/sbom-<platform>.cdx.json
  2. Self-contained Claude Code / Codex plugin archive (bundled native binary):
       dist/codaris-claude-plugin-<platform>.zip (Windows) or .tar.gz (macOS / Linux)
       dist/codaris-claude-plugin-<platform>.sha256

Only public documentation is shipped (internal engineering worklogs and plans
are excluded). Unix archives preserve executable mode 0755 on the binary and
shell scripts even when packaged cross-platform.
"""
from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

DETERMINISTIC_ZIP_TIME = (2026, 1, 1, 0, 0, 0)

REPO = Path(__file__).resolve().parent.parent

PUBLIC_ROOT_FILES = (
    "README.md",
    "CHANGELOG.md",
    "SECURITY.md",
    "LICENSE",
    "Cargo.lock",
)

PUBLIC_DOCS_FILES = (
    "docs/architecture.md",
    "docs/reference.md",
    "docs/EVIDENCE.md",
    "docs/BENCHMARKS.md",
    "docs/install.md",
)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_checksum(archive: Path) -> str:
    digest = sha256_file(archive)
    if archive.name.endswith(".tar.gz"):
        checksum = archive.parent / (archive.name[:-7] + ".sha256")
    else:
        checksum = archive.with_suffix(".sha256")
    checksum.write_text(f"{digest}  {archive.name}\n", encoding="utf-8", newline="\n")
    return digest


def configure_plugin_for_os(plugin_dir: Path, is_windows: bool) -> None:
    """Write OS-native fail-closed MCP launcher configs for bundled plugin archives."""
    if is_windows:
        claude_mcp = {
            "mcpServers": {
                "codaris": {
                    "command": "powershell.exe",
                    "args": [
                        "-NoLogo",
                        "-NoProfile",
                        "-NonInteractive",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-File",
                        "${CLAUDE_PLUGIN_ROOT}/scripts/start-mcp.ps1",
                    ],
                }
            }
        }
        codex_mcp = {
            "mcpServers": {
                "codaris": {
                    "type": "stdio",
                    "command": "${PLUGIN_ROOT}\\bin\\codaris.exe",
                    "args": ["mcp"],
                }
            }
        }
    else:
        claude_mcp = {
            "mcpServers": {
                "codaris": {
                    "command": "/bin/sh",
                    "args": ["${CLAUDE_PLUGIN_ROOT}/scripts/start-mcp.sh"],
                }
            }
        }
        codex_mcp = {
            "mcpServers": {
                "codaris": {
                    "type": "stdio",
                    "command": "${PLUGIN_ROOT}/bin/codaris",
                    "args": ["mcp"],
                }
            }
        }

    (plugin_dir / ".mcp.json").write_text(
        json.dumps(claude_mcp, indent=2) + "\n", encoding="utf-8", newline="\n"
    )
    (plugin_dir / ".mcp.codex.json").write_text(
        json.dumps(codex_mcp, indent=2) + "\n", encoding="utf-8", newline="\n"
    )


def create_archive(source_dir: Path, archive_path: Path, is_windows: bool) -> None:
    root_name = source_dir.name
    if is_windows:
        with zipfile.ZipFile(archive_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for item in sorted(source_dir.rglob("*")):
                if item.is_file():
                    arcname = (Path(root_name) / item.relative_to(source_dir)).as_posix()
                    zi = zipfile.ZipInfo(filename=arcname, date_time=DETERMINISTIC_ZIP_TIME)
                    zi.compress_type = zipfile.ZIP_DEFLATED
                    zi.external_attr = 0o100644 << 16
                    zf.writestr(zi, item.read_bytes())
    else:
        with archive_path.open("wb") as raw_fh:
            with gzip.GzipFile(filename="", mode="wb", fileobj=raw_fh, mtime=0) as gz_fh:
                with tarfile.open(fileobj=gz_fh, mode="w") as tf:
                    for item in sorted(source_dir.rglob("*")):
                        rel = item.relative_to(source_dir)
                        arcname = (Path(root_name) / rel).as_posix()
                        info = tf.gettarinfo(str(item), arcname=arcname)
                        info.mtime = 0
                        info.uid = 0
                        info.gid = 0
                        info.uname = ""
                        info.gname = ""
                        if item.is_file():
                            if item.name == "codaris" or item.suffix == ".sh":
                                info.mode = 0o755
                            else:
                                info.mode = 0o644
                        elif item.is_dir():
                            info.mode = 0o755
                        with item.open("rb") if item.is_file() else open(os.devnull, "rb") as fh:
                            tf.addfile(info, fh if item.is_file() else None)


def verify_archive(
    archive: Path,
    expected_digest: str,
    is_windows: bool,
    expected_binary_rel: str,
    run_binary: bool,
) -> None:
    actual = sha256_file(archive)
    if actual != expected_digest:
        raise RuntimeError(f"Checksum mismatch for {archive.name}: {actual} != {expected_digest}")
    with tempfile.TemporaryDirectory(prefix="codaris-verify-") as check_dir_raw:
        check_dir = Path(check_dir_raw)
        if is_windows:
            with zipfile.ZipFile(archive, "r") as zf:
                zf.extractall(check_dir)
        else:
            with tarfile.open(archive, "r:gz") as tf:
                for member in tf.getmembers():
                    if member.name.endswith("/codaris") or member.name.endswith(".sh"):
                        if (member.mode & 0o111) == 0:
                            raise RuntimeError(f"Missing +x mode on {member.name} in {archive.name}")
                tf.extractall(check_dir)
        extracted_bin = check_dir / expected_binary_rel
        if not extracted_bin.is_file():
            raise RuntimeError(f"Expected binary {expected_binary_rel} missing in {archive.name}")
        if run_binary:
            proc = subprocess.run(
                [str(extracted_bin), "--version"],
                check=True,
                capture_output=True,
                text=True,
            )
            if not proc.stdout.strip().startswith("codaris "):
                raise RuntimeError(f"Unexpected --version output from {archive.name}: {proc.stdout!r}")


def tool_version(cmd: list[str]) -> str:
    try:
        out = subprocess.run(cmd, check=True, capture_output=True, text=True)
        return out.stdout.strip()
    except Exception:
        return "unknown"


def main() -> int:
    parser = argparse.ArgumentParser(description="Package Codaris release archives.")
    parser.add_argument("--platform", required=True, help="e.g. windows-x64, macos-arm64, linux-x64")
    parser.add_argument("--target", required=True, help="Rust target triple, e.g. x86_64-pc-windows-msvc")
    parser.add_argument("--binary", type=Path, required=True, help="Path to built release binary")
    parser.add_argument("--out", type=Path, default=REPO / "dist", help="Output dist directory")
    parser.add_argument("--signed", default="unsigned", help="Code signing status (signed/unsigned)")
    parser.add_argument("--verify", action="store_true", help="Verify checksums, extraction, modes, and native execution")
    parser.add_argument("--no-exec-verify", action="store_true", help="Skip running extracted binary (for cross-compiled targets)")
    args = parser.parse_args()

    binary = args.binary.resolve(strict=True)
    is_windows = args.platform.startswith("windows-")
    bin_name = "codaris.exe" if is_windows else "codaris"
    ext = ".zip" if is_windows else ".tar.gz"

    args.out.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="codaris-pkg-") as tmp_raw:
        tmp = Path(tmp_raw)

        # 1. Main release directory: codaris/
        main_dir = tmp / "codaris"
        main_dir.mkdir()
        shutil.copy2(binary, main_dir / bin_name)
        shutil.copytree(REPO / "plugin", main_dir / "plugin")
        configure_plugin_for_os(main_dir / "plugin", is_windows)

        for rel in PUBLIC_ROOT_FILES:
            shutil.copy2(REPO / rel, main_dir / rel)

        (main_dir / "docs").mkdir()
        for rel in PUBLIC_DOCS_FILES:
            src = REPO / rel
            if src.is_file():
                shutil.copy2(src, main_dir / rel)

        # Generate CycloneDX SBOM for this target.
        sbom_inside = main_dir / "sbom.cdx.json"
        subprocess.run(
            [sys.executable, str(REPO / "validation/harness/sbom.py"), str(sbom_inside), "--target", args.target],
            check=True,
        )
        shutil.copy2(sbom_inside, args.out / f"sbom-{args.platform}.cdx.json")

        commit = os.environ.get("GITHUB_SHA") or tool_version(["git", "-C", str(REPO), "rev-parse", "HEAD"])
        build_info = "\n".join([
            f"platform={args.platform}",
            f"target={args.target}",
            f"git-commit={commit}",
            f"rustc={tool_version(['rustc', '--version'])}",
            f"cargo={tool_version(['cargo', '--version'])}",
            f"code-signing={args.signed}",
        ]) + "\n"
        (main_dir / "BUILD-INFO.txt").write_text(build_info, encoding="utf-8", newline="\n")

        main_archive = args.out / f"codaris-{args.platform}{ext}"
        create_archive(main_dir, main_archive, is_windows)
        main_hash = write_checksum(main_archive)

        # 2. Independently installable Claude Code / Codex plugin bundle: codaris-plugin/
        plugin_dir = tmp / "codaris-plugin"
        shutil.copytree(REPO / "plugin", plugin_dir)
        configure_plugin_for_os(plugin_dir, is_windows)
        (plugin_dir / "bin").mkdir()
        shutil.copy2(binary, plugin_dir / "bin" / bin_name)

        plugin_archive = args.out / f"codaris-claude-plugin-{args.platform}{ext}"
        create_archive(plugin_dir, plugin_archive, is_windows)
        plugin_hash = write_checksum(plugin_archive)

    if args.verify:
        can_exec = not args.no_exec_verify
        verify_archive(main_archive, main_hash, is_windows, f"codaris/{bin_name}", can_exec)
        verify_archive(plugin_archive, plugin_hash, is_windows, f"codaris-plugin/bin/{bin_name}", can_exec)

    print(f"Packaged {main_archive.name}  sha256={main_hash}")
    print(f"Packaged {plugin_archive.name}  sha256={plugin_hash}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
