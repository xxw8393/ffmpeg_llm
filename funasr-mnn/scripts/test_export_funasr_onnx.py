#!/usr/bin/env python3
"""Export must not download FunASR weights unless --allow-download is set."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from export_funasr_onnx import local_weight_file, resolve_export_model


class ExportLocalWeightsTests(unittest.TestCase):
    def test_local_dir_uses_model_pt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            weight = root / "model.pt"
            weight.write_bytes(b"weights")
            found = local_weight_file(str(root), cache_roots=[])
            self.assertEqual(found, weight)
            self.assertEqual(found.stat().st_size, 7)

    def test_hub_id_without_cache_is_missing(self):
        found = local_weight_file(
            "iic/speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch",
            cache_roots=[Path("/tmp/funasr-mnn-missing-cache")],
        )
        self.assertIsNone(found)

    def test_hub_id_reads_modelscope_cache_model_pt(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = Path(tmp)
            model_dir = cache / "iic" / "speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch"
            model_dir.mkdir(parents=True)
            weight = model_dir / "model.pt"
            weight.write_bytes(b"cached-weights")
            found = local_weight_file(
                "iic/speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch",
                cache_roots=[cache],
            )
            self.assertEqual(found, weight)
            self.assertEqual(found.stat().st_size, 14)

    def test_resolve_refuses_download_by_default(self):
        with self.assertRaises(FileNotFoundError) as ctx:
            resolve_export_model(
                "iic/speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch",
                allow_download=False,
                cache_roots=[Path("/tmp/funasr-mnn-missing-cache")],
            )
        self.assertIn("model.pt", str(ctx.exception))

    def test_hub_id_reads_modelscope_snapshot_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = Path(tmp)
            snap = (
                cache
                / "iic--speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch"
                / "snapshots"
                / "master"
            )
            snap.mkdir(parents=True)
            weight = snap / "model.pt"
            weight.write_bytes(b"snapshot-weights")
            found = local_weight_file(
                "iic/speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch",
                cache_roots=[cache],
            )
            self.assertEqual(found, weight)
            self.assertEqual(found.stat().st_size, 16)

    def test_resolve_allows_hub_id_when_download_enabled(self):
        resolved = resolve_export_model(
            "iic/SenseVoiceSmall",
            allow_download=True,
            cache_roots=[Path("/tmp/funasr-mnn-missing-cache")],
        )
        self.assertEqual(resolved, "iic/SenseVoiceSmall")


if __name__ == "__main__":
    unittest.main()
