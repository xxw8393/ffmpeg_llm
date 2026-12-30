"""本机剪辑会话服务：静态页 + JSON API + 媒体预览。"""
from __future__ import annotations

import argparse
import json
import mimetypes
import os
import subprocess
import sys
import tempfile
import threading
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any
from urllib.parse import unquote, urlparse

from .runner import extract_speech_audio
from .session import Session
from .voice import asr_config_from_workspace, normalize_voice_prompt, transcribe_wav_raw

UI_DIR = Path(__file__).resolve().parent / "session_ui"


def _json_bytes(payload: Any) -> bytes:
    return json.dumps(payload, ensure_ascii=False).encode("utf-8")


def _reveal(path: Path) -> None:
    if sys.platform == "darwin":
        subprocess.run(["open", "-R", str(path)], check=False)
    elif sys.platform.startswith("win"):
        subprocess.run(["explorer", "/select,", str(path)], check=False)
    else:
        subprocess.run(["xdg-open", str(path.parent)], check=False)


class SessionHandler(BaseHTTPRequestHandler):
    session: Session

    def log_message(self, fmt: str, *args: Any) -> None:
        sys.stderr.write("%s - %s\n" % (self.address_string(), fmt % args))

    def _send(self, code: int, body: bytes, content_type: str) -> None:
        self.send_response(code)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def _send_json(self, payload: Any, code: int = 200) -> None:
        self._send(code, _json_bytes(payload), "application/json; charset=utf-8")

    def _read_json(self) -> dict[str, Any]:
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b"{}"
        if not raw:
            return {}
        data = json.loads(raw.decode("utf-8"))
        if not isinstance(data, dict):
            raise ValueError("请求体必须是 JSON 对象")
        return data

    def _safe_media(self, name: str) -> Path:
        target = (self.session.workspace / Path(name).name).resolve()
        if target.parent != self.session.workspace:
            raise ValueError("路径越界")
        return target

    def do_GET(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        if parsed.path in ("/", "/index.html"):
            html = (UI_DIR / "index.html").read_bytes()
            self._send(200, html, "text/html; charset=utf-8")
            return
        if parsed.path == "/api/session":
            self._send_json(self.session.snapshot())
            return
        if parsed.path.startswith("/media/"):
            name = unquote(parsed.path[len("/media/"):])
            try:
                target = self._safe_media(name)
            except ValueError as e:
                self._send_json({"ok": False, "error": str(e)}, 400)
                return
            if not target.is_file():
                self._send_json({"ok": False, "error": "文件不存在"}, 404)
                return
            data = target.read_bytes()
            ctype = mimetypes.guess_type(target.name)[0] or "application/octet-stream"
            self._send(200, data, ctype)
            return
        self._send_json({"ok": False, "error": "not found"}, 404)

    def do_POST(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        try:
            if parsed.path == "/api/media":
                self._handle_media()
                return
            if parsed.path == "/api/say":
                body = self._read_json()
                turn = self.session.say(str(body.get("text") or ""), body.get("voice_raw"))
                self._send_json(turn)
                return
            if parsed.path == "/api/undo":
                self._send_json(self.session.undo())
                return
            if parsed.path == "/api/head":
                body = self._read_json()
                self._send_json(self.session.set_head(str(body.get("name") or "")))
                return
            if parsed.path == "/api/reveal":
                body = self._read_json()
                target = self._safe_media(str(body.get("name") or ""))
                if not target.exists():
                    raise FileNotFoundError(target.name)
                _reveal(target)
                self._send_json({"ok": True, "path": str(target)})
                return
            if parsed.path == "/api/voice":
                self._handle_voice()
                return
        except Exception as e:
            self._send_json({"ok": False, "status": "error", "error": str(e)}, 400)
            return
        self._send_json({"ok": False, "error": "not found"}, 404)

    def _handle_media(self) -> None:
        ctype = self.headers.get("Content-Type") or ""
        if ctype.startswith("application/json"):
            body = self._read_json()
            info = self.session.add_original(str(body.get("path") or ""))
            self._send_json(info)
            return
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length)
        name = Path(self.headers.get("X-Filename") or "upload.bin").name
        dest = self.session.workspace / name
        dest.write_bytes(raw)
        self._send_json(self.session.add_original(dest))

    def _handle_voice(self) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length)
        suffix = Path(self.headers.get("X-Filename") or "voice.webm").suffix or ".webm"
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / f"voice{suffix}"
            src.write_bytes(raw)
            wav = Path(tmp) / "voice.wav"
            extracted = extract_speech_audio(src, wav, sample_rate=16000, channels=1, enhance=False)
            asr_wav = wav if extracted.ok else src
            cfg = asr_config_from_workspace(self.session.workspace)
            raw_text = transcribe_wav_raw(cfg, asr_wav, tmp)
            text = normalize_voice_prompt(raw_text)
            turn = self.session.say(text, voice_raw=raw_text)
            self._send_json(turn)


def make_server(workspace: str | Path, host: str = "127.0.0.1", port: int = 8765) -> ThreadingHTTPServer:
    session = Session(workspace)

    class Handler(SessionHandler):
        pass

    Handler.session = session
    return ThreadingHTTPServer((host, port), Handler)


def _launch_desktop(url: str) -> None:
    host = Path(__file__).resolve().parent / "desktop_host.swift"
    binary = Path(__file__).resolve().parent / "desktop_host"
    if sys.platform == "darwin" and host.is_file():
        need_build = (not binary.is_file()) or binary.stat().st_mtime < host.stat().st_mtime
        if need_build:
            subprocess.run(
                ["swiftc", "-O", "-o", str(binary), str(host),
                 "-framework", "Cocoa", "-framework", "WebKit"],
                check=True,
            )
        subprocess.Popen([str(binary), url], start_new_session=True)
        print("已打开桌面窗口", flush=True)
        return
    if sys.platform == "win32":
        edge_candidates = [
            Path(os.environ.get("PROGRAMFILES(X86)", r"C:\Program Files (x86)"))
            / "Microsoft" / "Edge" / "Application" / "msedge.exe",
            Path(os.environ.get("PROGRAMFILES", r"C:\Program Files"))
            / "Microsoft" / "Edge" / "Application" / "msedge.exe",
        ]
        for edge in edge_candidates:
            if edge.is_file():
                subprocess.Popen([str(edge), f"--app={url}"])
                print("已打开桌面窗口", flush=True)
                return
    webbrowser.open(url)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="打开指令式剪辑会话窗口")
    ap.add_argument("--workspace", default="./workspace")
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--desktop", action="store_true", help="打开独立桌面窗口")
    ap.add_argument("--no-open", action="store_true")
    args = ap.parse_args(argv)
    from .config import apply_packaged_runtime
    apply_packaged_runtime(args.workspace)
    server = make_server(args.workspace, args.host, args.port)
    url = f"http://{args.host}:{args.port}/"
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    print(f"会话窗口：{url}", flush=True)
    if not args.no_open:
        if args.desktop:
            _launch_desktop(url)
        else:
            webbrowser.open(url)
    try:
        thread.join()
    except KeyboardInterrupt:
        server.shutdown()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
