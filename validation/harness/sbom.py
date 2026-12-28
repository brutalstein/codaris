"""CycloneDX 1.5 SBOM for the `codaris` binary, from `cargo metadata`
and Cargo.lock checksums. Only crates reachable from the `codaris` package on
the requested Rust target triple (normal + build dependencies) are listed.
Usage: sbom.py <output.cdx.json> [--target <triple>]
"""
from __future__ import annotations

import argparse
import datetime
import json
import subprocess
import tomllib
import uuid
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]


def host_target() -> str:
    out = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    for line in out.splitlines():
        if line.startswith("host: "):
            return line.split(": ", 1)[1].strip()
    return "x86_64-pc-windows-msvc"


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate CycloneDX 1.5 SBOM for Codaris.")
    parser.add_argument("output", type=Path)
    parser.add_argument("--target", default=None, help="Rust target triple (defaults to rustc host)")
    args = parser.parse_args()

    target = args.target or host_target()
    out = args.output
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        cwd=REPO, capture_output=True, text=True, check=True).stdout)
    lock = tomllib.loads((REPO / "Cargo.lock").read_text(encoding="utf-8"))
    checksums = {(p["name"], p["version"]): p.get("checksum") for p in lock["package"]}
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = next(p["id"] for p in meta["packages"] if p["name"] == "codaris" and p["source"] is None)
    seen, stack = set(), [root]
    while stack:  # dev-dependencies are not shipped
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] in (None, "build") for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    ref = lambda p: f"pkg:cargo/{p['name']}@{p['version']}"  # noqa: E731
    components = []
    for pid in sorted(seen - {root}, key=lambda i: (packages[i]["name"], packages[i]["version"])):
        p = packages[pid]
        item = {"type": "library", "bom-ref": ref(p), "name": p["name"], "version": p["version"], "purl": ref(p)}
        if p.get("license"):
            item["licenses"] = [{"expression": p["license"]}]
        if p["source"] is None:
            item["description"] = "workspace crate"
        elif checksums.get((p["name"], p["version"])):
            item["hashes"] = [{"alg": "SHA-256", "content": checksums[(p["name"], p["version"])]}]
        components.append(item)
    app = packages[root]
    bom = {
        "bomFormat": "CycloneDX", "specVersion": "1.5", "serialNumber": f"urn:uuid:{uuid.uuid4()}", "version": 1,
        "metadata": {"timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
                     "tools": {"components": [{"type": "application", "name": "codaris validation/harness/sbom.py"}]},
                     "component": {"type": "application", "bom-ref": ref(app), "name": "codaris", "version": app["version"],
                                   "purl": ref(app), "licenses": [{"expression": app["license"]}] if app.get("license") else []},
                     "properties": [{"name": "cargo:target", "value": target}]},
        "components": components,
        "dependencies": [{"ref": ref(packages[i]),
                          "dependsOn": sorted({ref(packages[d["pkg"]]) for d in nodes[i]["deps"] if d["pkg"] in seen})}
                         for i in sorted(seen, key=lambda i: packages[i]["name"])],
    }
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(bom, indent=2) + "\n", encoding="utf-8", newline="\n")
    unlicensed = [c["name"] for c in components if "licenses" not in c]
    print(f"[{target}] {len(components)} components; without license metadata: {unlicensed or 'none'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
