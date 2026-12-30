#!/usr/bin/env python3
"""Regression: MNN's `_tools*.so` must be patched even though its name has no 'mnn'."""
from __future__ import annotations

import struct
import tempfile
import unittest
from pathlib import Path

from clear_mnn_execstack import clear_execstack, needs_execstack, targets_in


def write_elf64_with_execstack(path: Path) -> None:
    """Minimal ELF64 LE with one PT_GNU_STACK header requesting execute (RWE)."""
    e_phoff = 64
    e_phentsize = 56
    header = bytearray(64)
    header[0:4] = b"\x7fELF"
    header[4] = 2  # ELFCLASS64
    header[5] = 1  # ELFDATA2LSB
    header[6] = 1
    struct.pack_into("<Q", header, 32, e_phoff)
    struct.pack_into("<H", header, 54, e_phentsize)
    struct.pack_into("<H", header, 56, 1)
    ph = bytearray(56)
    struct.pack_into("<I", ph, 0, 0x6474E551)  # PT_GNU_STACK
    struct.pack_into("<I", ph, 4, 7)  # PF_R | PF_W | PF_X
    path.write_bytes(header + ph)


class ClearMnnExecstackTests(unittest.TestCase):
    def test_tools_so_is_selected_without_mnn_in_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            tools = root / "_tools.cpython-311-x86_64-linux-gnu.so"
            other = root / "lib unrelated.so"
            write_elf64_with_execstack(tools)
            write_elf64_with_execstack(other)
            names = {p.name for p in targets_in(root)}
            self.assertIn("_tools.cpython-311-x86_64-linux-gnu.so", names)
            self.assertNotIn("lib unrelated.so", names)

    def test_clears_execstack_on_tools_so(self):
        with tempfile.TemporaryDirectory() as tmp:
            so = Path(tmp) / "_tools.cpython-311-x86_64-linux-gnu.so"
            write_elf64_with_execstack(so)
            self.assertTrue(needs_execstack(so))
            changed = clear_execstack(so)
            self.assertTrue(changed)
            self.assertFalse(needs_execstack(so))
            flags = struct.unpack_from("<I", so.read_bytes(), 64 + 4)[0]
            self.assertEqual(flags, 6)  # PF_R | PF_W


if __name__ == "__main__":
    unittest.main()
