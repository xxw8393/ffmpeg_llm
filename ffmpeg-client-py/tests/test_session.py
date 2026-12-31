"""剪辑会话：连续指令、失败不挪 head、撤销、修复作用在上一产物。"""
from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from ffmpeg_client.llm import RulePlanner  # noqa: E402
from ffmpeg_client.session import Session  # noqa: E402


def make_clip(path: Path) -> None:
    subprocess.run(
        [
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "testsrc=s=160x120:r=10:d=1",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
            "-c:v", "libx264", "-preset", "ultrafast", "-crf", "35",
            "-c:a", "aac", "-shortest", str(path),
        ],
        check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )


class SessionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.ws = Path(self.tmp.name)
        self.src = self.ws / "in.mp4"
        make_clip(self.src)
        # 固定离线规则规划，避免 Windows 默认连本机 Ollama。
        self.session = Session(self.ws, planner=RulePlanner())

    def tearDown(self):
        self.tmp.cleanup()

    def test_add_original_sets_head(self):
        info = self.session.add_original(self.src)
        snap = self.session.snapshot()
        self.assertEqual(snap["originals"], ["in.mp4"])
        self.assertEqual(snap["head"], "in.mp4")
        self.assertTrue(info["ok"])

    def test_two_rotate_turns_keep_original_and_advance_head(self):
        self.session.add_original(self.src)
        first = self.session.say("画面旋转 90 度")
        self.assertTrue(first["ok"], first)
        self.assertEqual(first["status"], "ok")
        self.assertNotEqual(first["output"], "in.mp4")
        self.assertTrue((self.ws / first["output"]).is_file())
        self.assertTrue((self.ws / "in.mp4").is_file())
        self.assertFalse((self.ws / "out.mp4").exists())
        self.assertEqual(self.session.snapshot()["head"], first["output"])

        second = self.session.say("画面旋转 90 度")
        self.assertTrue(second["ok"], second)
        self.assertNotEqual(second["output"], first["output"])
        self.assertEqual(second["input"], first["output"])
        self.assertTrue((self.ws / "in.mp4").is_file())
        self.assertTrue((self.ws / first["output"]).is_file())
        self.assertEqual(self.session.snapshot()["head"], second["output"])
        self.assertEqual(len(self.session.snapshot()["turns"]), 2)

    def test_unrecognized_keeps_head(self):
        self.session.add_original(self.src)
        before = self.session.snapshot()["head"]
        result = self.session.say("今天天气怎么样")
        self.assertFalse(result["ok"])
        self.assertEqual(result["status"], "unrecognized")
        self.assertEqual(self.session.snapshot()["head"], before)
        self.assertEqual(len(self.session.snapshot()["turns"]), 1)

    def test_undo_restores_previous_head(self):
        self.session.add_original(self.src)
        first = self.session.say("画面旋转 90 度")
        self.assertTrue(first["ok"], first)
        undone = self.session.undo()
        self.assertEqual(undone["head"], "in.mp4")
        self.assertEqual(self.session.snapshot()["head"], "in.mp4")
        self.assertTrue((self.ws / first["output"]).is_file())

    def test_repair_phrase_acts_on_previous_output(self):
        self.session.add_original(self.src)
        first = self.session.say("画面旋转 90 度")
        self.assertTrue(first["ok"], first)
        repair = self.session.say("再旋转 90 度")
        self.assertTrue(repair["ok"], repair)
        self.assertEqual(repair["kind"], "repair")
        self.assertEqual(repair["input"], first["output"])
        self.assertTrue((self.ws / "in.mp4").is_file())


if __name__ == "__main__":
    unittest.main()
