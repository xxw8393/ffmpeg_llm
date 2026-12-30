"""Ollama / 本机 OpenAI-compatible 规划器：无 openai SDK 时走标准库 HTTP。"""
from __future__ import annotations

import json
import os
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from ffmpeg_client.llm import OpenAIPlanner  # noqa: E402
from ffmpeg_client.session import planner_for_session  # noqa: E402


PLAN = {
    "sources": [{"path": "in.mp4"}],
    "output": {"path": "out.mp4", "rotate": 90},
    "recognized": ["rotate"],
}


class _Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        return

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length).decode("utf-8"))
        self.server.seen.append(body)  # type: ignore[attr-defined]
        payload = {
            "choices": [{
                "message": {
                    "tool_calls": [{
                        "function": {"arguments": json.dumps(PLAN, ensure_ascii=False)}
                    }]
                }
            }]
        }
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


class OllamaPlannerTests(unittest.TestCase):
    def setUp(self):
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.server.seen = []
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}/v1"

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()

    def test_urllib_planner_reads_tool_call_without_openai_sdk(self):
        planner = OpenAIPlanner.local(self.base, "qwen2.5:7b")
        with patch.dict(sys.modules, {"openai": None}):
            plan = planner.plan("画面旋转 90 度", [{"path": "in.mp4"}])
        self.assertEqual(plan.output.rotate, 90)
        self.assertEqual(self.server.seen[0]["model"], "qwen2.5:7b")
        self.assertTrue(self.server.seen[0]["tools"])

    def test_windows_session_defaults_to_ollama(self):
        env = {k: v for k, v in os.environ.items()
               if k not in {"FFMPEG_LLM_BASE_URL", "FFMPEG_LLM_MODEL", "FFMPEG_LLM_API_KEY",
                            "OPENAI_BASE_URL", "OPENAI_MODEL", "OPENAI_API_KEY"}}
        with patch.dict(os.environ, env, clear=True), patch("sys.platform", "win32"):
            planner = planner_for_session(Path("/tmp/ffmpeg-ollama-ws"))
        self.assertIsInstance(planner, OpenAIPlanner)
        self.assertEqual(planner.base_url, "http://127.0.0.1:11434/v1")
        self.assertEqual(planner.model, "qwen2.5:7b")


if __name__ == "__main__":
    unittest.main()
