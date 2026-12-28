#!/usr/bin/env python3
"""Deterministic cross-platform release packager for Findex.

Packages:
  1. Main CLI + public docs + plugin archive:
       dist/findex-<platform>.zip (Windows) or .tar.gz (macOS / Linux)
       dist/findex-<platform>.sha256
       dist/sbom-<platform>.cdx.json
  2. Self-contained Claude Code / Codex plugin archive (bundled native binary):
       dist/findex-claude-plugin-<platform>.zip (Windows) or .tar.gz (macOS / Linux)
       dist/findex-claude-plugin-<platform>.sha256

Only public documentation is shipped (internal engineering worklogs and plans
are excluded). Unix archives preserve executable mode 0755 on the binary and
shell scripts even when packaged cross-platform.
"""
from __future__ import annotations

import argparse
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
)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def write_checksum(archive: Path) -> str:
    digest = sha256_file(archive)
    checksum = archive.with_suffix("") if archive.name.endswith(".tar.gz") else archive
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
                "findex": {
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
                "findex": {
                    "type": "stdio",
                    "command": "${PLUGIN_ROOT}\\bin\\findex.exe",
                    "args": ["mcp"],
                }
            }
        }
    else:
        claude_mcp = {
            "mcpServers": {
                "findex": {
                    "command": "/bin/sh",
                    "args": ["${CLAUDE_PLUGIN_ROOT}/scripts/start-mcp.sh"],
                }
            }
        }
        codex_mcp = {
            "mcpServers": {
                "findex": {
                    "type": "stdio",
                    "command": "${PLUGIN_ROOT}/bin/findex",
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
                    arcname = Path(root_name) / item.relative_to(source_dir)
                    zf.write(item, arcname.as_posix())
    else:
        with tarfile.open(archive_path, "w:gz") as tf:
            for item in sorted(source_dir.rglob("*")):
                rel = item.relative_to(source_dir)
                arcname = (Path(root_name) / rel).as_posix()
                info = tf.gettarinfo(str(item), arcname=arcname)
                if item.is_file():
                    if item.name == "findex" or item.suffix == ".sh":
                        info.mode = 0o755
                    else:
                        info.mode = 0o644
                elif item.is_dir():
                    info.mode = 0o755
                with item.open("rb") if item.is_file() else open(os.devnull, "rb") as fh:
                    tf.addfile(info, fh if item.is_file() else None)


def tool_version(cmd: list[str]) -> str:
    try:
        out = subprocess.run(cmd, check=True, capture_output=True, text=True)
        return out.stdout.strip()
    except Exception:
        return "unknown"


def main() -> int:
    parser = argparse.ArgumentParser(description="Package Findex release archives.")
    parser.add_argument("--platform", required=True, help="e.g. windows-x64, macos-arm64, linux-x64")
    parser.add_argument("--target", required=True, help="Rust target triple, e.g. x86_64-pc-windows-msvc")
    parser.add_argument("--binary", type=Path, required=True, help="Path to built release binary")
    parser.add_argument("--out", type=Path, default=REPO / "dist", help="Output dist directory")
    parser.add_argument("--signed", default="unsigned", help="Code signing status (signed/unsigned)")
    args = parser.parse_args()

    binary = args.binary.resolve(strict=True)
    is_windows = args.platform.startswith("windows-")
    bin_name = "findex.exe" if is_windows else "findex"
    ext = ".zip" if is_windows else ".tar.gz"

    args.out.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="findex-pkg-") as tmp_raw:
        tmp = Path(tmp_raw)

        # 1. Main release directory: findex/
        main_dir = tmp / "findex"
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

        main_archive = args.out / f"findex-{args.platform}{ext}"
        create_archive(main_dir, main_archive, is_windows)
        main_hash = write_checksum(main_archive)

        # 2. Independently installable Claude Code / Codex plugin bundle: findex-plugin/
        plugin_dir = tmp / "findex-plugin"
        shutil.copytree(REPO / "plugin", plugin_dir)
        configure_plugin_for_os(plugin_dir, is_windows)
        (plugin_dir / "bin").mkdir()
        shutil.copy2(binary, plugin_dir / "bin" / bin_name)

        plugin_archive = args.out / f"findex-claude-plugin-{args.platform}{ext}"
        create_archive(plugin_dir, plugin_archive, is_windows)
        plugin_hash = write_checksum(plugin_archive)

    print(f"Packaged {main_archive.name}  sha256={main_hash}")
    print(f"Packaged {plugin_archive.name}  sha256={plugin_hash}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
