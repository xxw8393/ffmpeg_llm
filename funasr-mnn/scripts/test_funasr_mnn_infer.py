#!/usr/bin/env python3
"""CLI regression: 16kHz wav -> SRT via the local funasr-mnn binary."""
from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("FUNASR_MNN_BIN") or ROOT / "build" / "funasr-mnn")
MODEL_DIR = ROOT / "models"
WAV = ROOT / "testdata" / "cmd.wav"


class FunasrMnnInferTests(unittest.TestCase):
    def test_cmd_wav_transcribes_rotate_command(self):
        self.assertTrue(BIN.is_file(), f"missing binary: {BIN}")
        self.assertTrue((MODEL_DIR / "model.mnn").is_file(), "missing models/model.mnn")
        self.assertTrue(WAV.is_file(), f"missing fixture: {WAV}")
        with tempfile.TemporaryDirectory() as tmp:
            srt = Path(tmp) / "out.srt"
            proc = subprocess.run(
                [str(BIN), "--input", str(WAV), "--output", str(srt), "--model", str(MODEL_DIR)],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertTrue(srt.is_file(), "ASR did not write SRT")
            text = srt.read_text(encoding="utf-8")
            self.assertIn("-->", text)
            self.assertIn("画面旋转", text)


if __name__ == "__main__":
    unittest.main()
