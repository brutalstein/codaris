"""Validate direct PE imports of the trusted build artifact before packaging.
Adapted from fix/portable-plugin-runtime. The restricted-PATH launch remains
necessary: this check alone cannot prove all transitive dependencies work.
"""
import os
import struct
from pathlib import Path

MSVC_ADVICE = "rebuild with the MSVC toolchain and static CRT"


def imported_dlls(path: Path) -> list[str]:
    data = Path(path).read_bytes()

    def number(fmt, at):
        try:
            return struct.unpack_from(fmt, data, at)[0]
        except struct.error as exc:
            raise ValueError("truncated PE header or import table") from exc

    if data[:2] != b"MZ":
        raise ValueError("not a PE image")
    pe = number("<I", 0x3C)
    if data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("not a PE image")
    sections = number("<H", pe + 6)
    size = number("<H", pe + 20)
    opt = pe + 24
    magic = number("<H", opt)
    if magic not in (0x10B, 0x20B):
        raise ValueError("unsupported PE optional header")
    directory = opt + (112 if magic == 0x20B else 96)
    if directory + 16 > opt + size or opt + size + sections * 40 > len(data):
        raise ValueError("truncated PE optional header or sections")
    if number("<I", directory - 4) < 2:
        return []
    rva = number("<I", directory + 8)
    import_size = number("<I", directory + 12)
    if not rva:
        return []
    table = []
    for index in range(sections):
        at = opt + size + index * 40
        virtual_size, virtual_address, raw_size, raw_pointer = struct.unpack_from("<IIII", data, at + 8)
        table.append((virtual_address, raw_size, raw_pointer))

    def offset(address, length):
        for va, raw_size, raw in table:
            delta = address - va
            if 0 <= delta and delta + length <= raw_size and raw + delta + length <= len(data):
                return raw + delta
        raise ValueError("PE import points outside raw section data")

    names = []
    for step in range(min(import_size // 20, 4096)):
        at = offset(rva + step * 20, 20)
        if not any(data[at:at + 20]):
            return names
        name_rva = number("<I", at + 12)
        name = bytearray()
        for index in range(260):
            char = data[offset(name_rva + index, 1)]
            if not char:
                break
            name.append(char)
        else:
            raise ValueError("unterminated PE import name")
        try:
            dll = name.decode("ascii")
        except UnicodeDecodeError as exc:
            raise ValueError("invalid PE import name") from exc
        if not dll.lower().endswith(".dll") or not all(c.isalnum() or c in "._-" for c in dll):
            raise ValueError("invalid PE import name")
        names.append(dll)
    raise ValueError("unterminated or oversized PE import table")


def require_system_only(path: Path) -> None:
    system32 = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32"
    missing = [name for name in imported_dlls(path)
               if not name.lower().startswith(("api-ms-win-", "ext-ms-win-"))
               and not (system32 / name).is_file()]
    if missing:
        raise ValueError(f"{path.name} imports {', '.join(missing)}, missing from System32: {MSVC_ADVICE}")
