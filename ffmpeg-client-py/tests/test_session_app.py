"""会话本机服务：登记素材、发指令、读会话快照。"""
from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.request
from unittest import mock
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from ffmpeg_client.llm import RulePlanner  # noqa: E402
from ffmpeg_client.session_app import make_server  # noqa: E402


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


def post_json(url: str, payload: dict) -> dict:
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


class SessionAppTests(unittest.TestCase):
    def test_http_add_say_and_snapshot(self):
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            clip = ws / "in.mp4"
            make_clip(clip)
            with mock.patch("ffmpeg_client.session.planner_for_session", return_value=RulePlanner()):
                server = make_server(ws, host="127.0.0.1", port=0)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                base = f"http://127.0.0.1:{server.server_address[1]}"
                added = post_json(base + "/api/media", {"path": str(clip)})
                self.assertTrue(added["ok"], added)
                said = post_json(base + "/api/say", {"text": "画面旋转 90 度"})
                self.assertTrue(said["ok"], said)
                with urllib.request.urlopen(base + "/api/session", timeout=10) as resp:
                    snap = json.loads(resp.read().decode("utf-8"))
                self.assertEqual(snap["head"], said["output"])
                self.assertTrue((ws / said["output"]).is_file())
                with urllib.request.urlopen(base + "/", timeout=10) as resp:
                    html = resp.read().decode("utf-8")
                self.assertIn("指令", html)
            finally:
                server.shutdown()
                server.server_close()


if __name__ == "__main__":
    unittest.main()
