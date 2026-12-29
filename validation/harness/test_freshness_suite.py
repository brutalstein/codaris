"""Unit tests for the portable freshness regression validator (offline, zero model spawns)."""
from __future__ import annotations

import os
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify_freshness as vf


class FreshnessHarnessUnitTests(unittest.TestCase):
    def test_parse_metrics_extracts_json_payload(self) -> None:
        stderr = (
            "codaris: note\n"
            'CODARIS_SYNC_METRICS:{"bytes_hashed":0,"examined":10,"files_read":0,"indexed":0,"removed":0,"skipped":0,"unchanged":10}\n'
        )
        parsed = vf.parse_metrics(stderr)
        self.assertIsNotNone(parsed)
        assert parsed is not None
        self.assertEqual(parsed["files_read"], 0)
        self.assertEqual(parsed["bytes_hashed"], 0)
        self.assertEqual(parsed["unchanged"], 10)

    def test_parse_metrics_returns_none_when_absent(self) -> None:
        self.assertIsNone(vf.parse_metrics("no metrics here\n"))

    def test_binary_passes_restored_mtime_probe_when_present(self) -> None:
        root = Path(__file__).resolve().parents[2]
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", str(root / "target")))
        name = "codaris.exe" if os.name == "nt" else "codaris"
        override = os.environ.get("CODARIS_BINARY")
        exe = Path(override) if override else target_dir / "release" / name
        if not exe.is_file():
            self.skipTest(f"release binary not built yet: {exe}")
        res = vf.restored_mtime_probe(exe)
        self.assertTrue(res["passed"], res)


if __name__ == "__main__":
    unittest.main()
