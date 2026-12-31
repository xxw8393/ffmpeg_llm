#!/usr/bin/env python3
"""Export must not download FunASR weights unless --allow-download is set."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from export_funasr_onnx import download_model_dir, local_weight_file, resolve_export_model


class DownloadModelDirTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = Path(self.tmp.name)
        self.calls = 0

    def complete(self):
        (self.dir / "model.pt").write_bytes(b"weights")
        (self.dir / "config.yaml").write_text("model: Paraformer\n")
        return str(self.dir)

    def test_retries_after_connection_error(self):
        def fetch(model):
            self.calls += 1
            if self.calls < 3:
                raise ConnectionError("reset")
            return self.complete()

        got = download_model_dir("iic/x", fetch=fetch, attempts=3, delay=0)
        self.assertEqual(Path(got), self.dir.resolve())
        self.assertEqual(self.calls, 3)

    def test_incomplete_snapshot_is_retried(self):
        def fetch(model):
            self.calls += 1
            return str(self.dir) if self.calls == 1 else self.complete()

        download_model_dir("iic/x", fetch=fetch, attempts=2, delay=0)
        self.assertEqual(self.calls, 2)

    def test_gives_up_with_the_download_error(self):
        def fetch(model):
            raise ConnectionError("connection reset by peer")

        with self.assertRaises(RuntimeError) as ctx:
            download_model_dir("iic/x", fetch=fetch, attempts=2, delay=0)
        self.assertIn("connection reset by peer", str(ctx.exception))
        self.assertIn("iic/x", str(ctx.exception))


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
            "iic/speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1",
            cache_roots=[Path("/tmp/funasr-mnn-missing-cache")],
        )
        self.assertIsNone(found)

    def test_hub_id_reads_modelscope_cache_model_pt(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = Path(tmp)
            model_dir = cache / "iic" / "speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1"
            model_dir.mkdir(parents=True)
            weight = model_dir / "model.pt"
            weight.write_bytes(b"cached-weights")
            found = local_weight_file(
                "iic/speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1",
                cache_roots=[cache],
            )
            self.assertEqual(found, weight)
            self.assertEqual(found.stat().st_size, 14)

    def test_resolve_refuses_download_by_default(self):
        with self.assertRaises(FileNotFoundError) as ctx:
            resolve_export_model(
                "iic/speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1",
                allow_download=False,
                cache_roots=[Path("/tmp/funasr-mnn-missing-cache")],
            )
        self.assertIn("model.pt", str(ctx.exception))

    def test_hub_id_reads_modelscope_snapshot_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = Path(tmp)
            snap = (
                cache
                / "iic--speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1"
                / "snapshots"
                / "master"
            )
            snap.mkdir(parents=True)
            weight = snap / "model.pt"
            weight.write_bytes(b"snapshot-weights")
            found = local_weight_file(
                "iic/speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1",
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
