"""Portable deterministic fixtures for the Windows import preflight."""
import os
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from pe_imports import imported_dlls, require_system_only


def pe_fixture(name, plus=True):
    data = bytearray(1024)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 0x80)
    data[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<H", data, 0x86, 1)
    opt, size = 0x98, 240 if plus else 224
    struct.pack_into("<H", data, 0x94, size)
    struct.pack_into("<H", data, opt, 0x20B if plus else 0x10B)
    directory = opt + (112 if plus else 96)
    struct.pack_into("<I", data, directory - 4, 16)
    struct.pack_into("<II", data, directory + 8, 0x1000, 40)
    struct.pack_into("<IIII", data, opt + size + 8, 512, 0x1000, 512, 512)
    struct.pack_into("<I", data, 512 + 12, 0x1050)
    raw = name.encode("ascii") + b"\0"
    data[0x250:0x250 + len(raw)] = raw
    return data


class PeImportTests(unittest.TestCase):
    def test_pe32_and_pe32_plus(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "test.exe"
            for plus in (False, True):
                path.write_bytes(pe_fixture("kernel32.dll", plus))
                self.assertEqual(imported_dlls(path), ["kernel32.dll"])

    def test_missing_and_present_direct_dll(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            system = root / "System32"
            system.mkdir()
            path = root / "test.exe"
            path.write_bytes(pe_fixture("libunwind.dll"))
            with patch.dict(os.environ, {"SystemRoot": temp}):
                with self.assertRaisesRegex(ValueError, "libunwind.dll"):
                    require_system_only(path)
                (system / "libunwind.dll").touch()
                require_system_only(path)
                path.write_bytes(pe_fixture("api-ms-win-core-test.dll"))
                require_system_only(path)

    def test_malformed_and_path_imports_rejected(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "test.exe"
            for data in (b"MZ", pe_fixture("../evil.dll"), pe_fixture("bad.dll")[:520]):
                path.write_bytes(data)
                with self.assertRaises(ValueError):
                    imported_dlls(path)


if __name__ == "__main__":
    unittest.main()
