"""语音口令：SRT 拼文本、录音 argv、假 ASR 转写、CLI --voice-file。"""
from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from ffmpeg_client.runner import FFMPEG  # noqa: E402
from ffmpeg_client.voice import (  # noqa: E402
    record_argv_for,
    resolve_asr_bin,
    srt_to_prompt,
    transcribe_wav_to_prompt,
    wav_is_too_short,
)
from ffmpeg_client.asr_provider import LocalAsrConfig  # noqa: E402


def write_wav(path: Path, data_bytes: int) -> None:
    buf = bytearray(44 + data_bytes)
    buf[0:4] = b"RIFF"
    buf[4:8] = (36 + data_bytes).to_bytes(4, "little")
    buf[8:12] = b"WAVE"
    buf[12:16] = b"fmt "
    buf[16:20] = (16).to_bytes(4, "little")
    buf[20:22] = (1).to_bytes(2, "little")
    buf[22:24] = (1).to_bytes(2, "little")
    buf[24:28] = (16000).to_bytes(4, "little")
    buf[28:32] = (32000).to_bytes(4, "little")
    buf[32:34] = (2).to_bytes(2, "little")
    buf[34:36] = (16).to_bytes(2, "little")
    buf[36:40] = b"data"
    buf[40:44] = data_bytes.to_bytes(4, "little")
    path.write_bytes(buf)


def write_fake_asr(directory: Path, spoken: str) -> Path:
    py = directory / "fake_asr.py"
    srt = f"1\n00:00:00,000 --> 00:00:02,000\n{spoken}\n"
    py.write_text(
        "import argparse\n"
        "p = argparse.ArgumentParser()\n"
        "p.add_argument('--input')\n"
        "p.add_argument('--output')\n"
        "p.add_argument('--model')\n"
        "p.add_argument('--language')\n"
        "a = p.parse_args()\n"
        "print('The device supports: noisy-asr-log')\n"
        "print(" + repr(spoken) + ")\n"
        f"open(a.output, 'w', encoding='utf-8').write({srt!r})\n",
        encoding="utf-8",
    )
    if os.name == "nt":
        cmd = directory / "fake_asr.cmd"
        cmd.write_text(f'@echo off\r\n"{sys.executable}" "{py}" %*\r\n', encoding="utf-8")
        return cmd
    sh = directory / "fake_asr.sh"
    sh.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{py}" "$@"\n', encoding="utf-8")
    sh.chmod(sh.stat().st_mode | stat.S_IEXEC)
    return sh


class TestVoice(unittest.TestCase):
    def test_srt_to_prompt_joins_cues(self):
        one = "1\n00:00:00,000 --> 00:00:02,000\n画面旋转 90 度\n"
        self.assertEqual(srt_to_prompt(one), "画面旋转 90 度")
        two = (
            "1\n00:00:00,000 --> 00:00:01,000\n画面旋转 90 度\n\n"
            "2\n00:00:01,000 --> 00:00:02,000\n裁剪前 10 秒\n"
        )
        self.assertEqual(srt_to_prompt(two), "画面旋转 90 度 裁剪前 10 秒")

    def test_srt_to_prompt_rejects_empty_speech(self):
        with self.assertRaises(ValueError) as ctx:
            srt_to_prompt("1\n00:00:00,000 --> 00:00:01,000\n\n")
        self.assertIn("空", str(ctx.exception))

    def test_record_argv_macos_linux_windows(self):
        dst = "cmd.wav"
        mac = record_argv_for("macos", dst, None)
        self.assertEqual(mac[0], FFMPEG)
        self.assertEqual(
            mac[1:],
            ["-hide_banner", "-y", "-f", "avfoundation", "-i", ":0",
             "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "cmd.wav"],
        )
        linux = record_argv_for("linux", dst, None)
        self.assertEqual(
            linux[1:],
            ["-hide_banner", "-y", "-f", "pulse", "-i", "default",
             "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "cmd.wav"],
        )
        win = record_argv_for("windows", dst, None)
        self.assertEqual(
            win[1:],
            ["-hide_banner", "-y", "-f", "dshow", "-i", "audio=Microphone",
             "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "cmd.wav"],
        )

    def test_record_argv_device_override(self):
        argv = record_argv_for("macos", "cmd.wav", ":1")
        self.assertEqual(argv[argv.index("-i") + 1], ":1")

    def test_wav_too_short_detects_header_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            empty = Path(tmp) / "empty.wav"
            write_wav(empty, 0)
            self.assertTrue(wav_is_too_short(empty))
            ok = Path(tmp) / "ok.wav"
            write_wav(ok, 3200)
            self.assertFalse(wav_is_too_short(ok))

    def test_resolve_asr_bin_prefers_config_then_default(self):
        self.assertEqual(resolve_asr_bin(""), "funasr-mnn")
        self.assertEqual(resolve_asr_bin("  "), "funasr-mnn")
        self.assertEqual(resolve_asr_bin("/opt/my-asr"), "/opt/my-asr")

    def test_transcribe_wav_with_fake_asr(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            wav = d / "cmd.wav"
            write_wav(wav, 3200)
            cfg = LocalAsrConfig(bin=str(write_fake_asr(d, "画面旋转 90 度")))
            self.assertEqual(transcribe_wav_to_prompt(cfg, wav, d), "画面旋转 90 度")

    def test_transcribe_wav_missing_bin_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            wav = d / "cmd.wav"
            write_wav(wav, 3200)
            cfg = LocalAsrConfig(bin="definitely-missing-asr-bin-xyz")
            with self.assertRaises(RuntimeError) as ctx:
                transcribe_wav_to_prompt(cfg, wav, d)
            msg = str(ctx.exception)
            self.assertTrue("ASR" in msg or "启动" in msg, msg)

    def test_transcribe_wav_empty_result_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            wav = d / "cmd.wav"
            write_wav(wav, 3200)
            cfg = LocalAsrConfig(bin=str(write_fake_asr(d, "")))
            with self.assertRaises(RuntimeError) as ctx:
                transcribe_wav_to_prompt(cfg, wav, d)
            self.assertIn("空", str(ctx.exception))

    def test_cli_voice_file_dry_run_json(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            wav = d / "cmd.wav"
            write_wav(wav, 3200)
            media = d / "in.mp4"
            media.write_bytes(b"")
            fake = write_fake_asr(d, "画面旋转 90 度")
            (d / "config.json").write_text(
                json.dumps({"asr_bin": str(fake)}, ensure_ascii=False),
                encoding="utf-8",
            )
            proc = subprocess.run(
                [sys.executable, "-m", "ffmpeg_client.cli",
                 "--voice-file", str(wav), "--media", str(media),
                 "--workspace", str(d), "--dry-run", "--json"],
                cwd=str(ROOT), capture_output=True, text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            self.assertNotIn("noisy-asr-log", proc.stdout)
            data = json.loads(proc.stdout)
            self.assertEqual(data["voice_text"], "画面旋转 90 度")
            self.assertTrue(data["ok"])
            self.assertIn("transpose", data.get("command") or proc.stdout)

    def test_cli_voice_and_text_are_exclusive(self):
        proc = subprocess.run(
            [sys.executable, "-m", "ffmpeg_client.cli",
             "画面旋转 90 度", "--voice-file", "x.wav"],
            cwd=str(ROOT), capture_output=True, text=True,
        )
        self.assertNotEqual(proc.returncode, 0)

    def test_cli_voice_requires_interactive_stdin(self):
        with tempfile.TemporaryDirectory() as tmp:
            proc = subprocess.run(
                [sys.executable, "-m", "ffmpeg_client.cli",
                 "--voice", "--workspace", tmp, "--dry-run"],
                cwd=str(ROOT), capture_output=True, text=True,
                stdin=subprocess.DEVNULL,
            )
            self.assertNotEqual(proc.returncode, 0)
            err = proc.stdout + proc.stderr
            self.assertTrue("voice-file" in err or "交互" in err, err)


if __name__ == "__main__":
    unittest.main()
