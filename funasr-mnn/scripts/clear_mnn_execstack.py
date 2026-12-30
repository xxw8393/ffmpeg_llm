#!/usr/bin/env python3
"""Clear PT_GNU_STACK PF_X on MNN pip wheels so glibc 2.41+ can dlopen them.

MNN's Linux wheels ship `_tools*.so` next to site-packages, not under a name
containing "mnn". glibc 2.41+ refuses to load those objects until the
executable-stack bit is cleared.
"""
from __future__ import annotations

import argparse
import site
import struct
import sys
from pathlib import Path

PT_GNU_STACK = 0x6474E551
PF_X = 1


def _read_gnu_stack_flags(data: bytes) -> int | None:
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        return None
    e_phoff = struct.unpack_from("<Q", data, 32)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 54)
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        if off + 8 > len(data):
            return None
        p_type, p_flags = struct.unpack_from("<II", data, off)
        if p_type == PT_GNU_STACK:
            return p_flags
    return None


def needs_execstack(path: Path) -> bool:
    flags = _read_gnu_stack_flags(path.read_bytes())
    return flags is not None and bool(flags & PF_X)


def clear_execstack(path: Path) -> bool:
    data = bytearray(path.read_bytes())
    if len(data) < 64 or data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        return False
    e_phoff = struct.unpack_from("<Q", data, 32)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 54)
    changed = False
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        if off + 8 > len(data):
            break
        p_type, p_flags = struct.unpack_from("<II", data, off)
        if p_type == PT_GNU_STACK and (p_flags & PF_X):
            struct.pack_into("<I", data, off + 4, p_flags & ~PF_X)
            changed = True
    if changed:
        path.write_bytes(data)
    return changed


def _is_mnn_related(path: Path, root: Path) -> bool:
    name = path.name.lower()
    if name.startswith("_tools") and ".so" in name:
        return True
    if "mnn" in name:
        return True
    try:
        rel = path.relative_to(root)
    except ValueError:
        return False
    return bool(rel.parts) and rel.parts[0] == "MNN"


def targets_in(root: Path) -> list[Path]:
    if not root.is_dir():
        return []
    found: list[Path] = []
    for p in root.rglob("*.so*"):
        if p.is_file() and _is_mnn_related(p, root):
            found.append(p)
    return sorted(found)


def site_roots() -> list[Path]:
    roots: list[Path] = []
    for item in site.getsitepackages() + [site.getusersitepackages()]:
        if item:
            roots.append(Path(item))
    return roots


def clear_installed_mnn(roots: list[Path] | None = None) -> list[Path]:
    patched: list[Path] = []
    for root in roots or site_roots():
        for so in targets_in(root):
            if clear_execstack(so):
                patched.append(so)
                print(f"Cleared PT_GNU_STACK PF_X: {so}")
    return patched


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Clear executable-stack flags on MNN shared libraries")
    ap.add_argument("--root", action="append", default=[], help="site-packages directory; repeatable")
    args = ap.parse_args(argv)
    roots = [Path(r) for r in args.root] if args.root else None
    patched = clear_installed_mnn(roots)
    if not patched:
        print("No MNN shared libraries needed execstack clearing.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
