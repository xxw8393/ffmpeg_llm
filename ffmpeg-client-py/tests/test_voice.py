"""语音口令：SRT 拼文本、录音 argv、假 ASR 转写、CLI --voice-file。"""
from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from ffmpeg_client.config import UserConfig, apply_packaged_runtime  # noqa: E402
from ffmpeg_client.runner import ffmpeg_bin  # noqa: E402
from ffmpeg_client.voice import (  # noqa: E402
    asr_config_from_workspace,
    configured_audio_device,
    parse_dshow_audio_devices,
    record_with_argv,
    select_audio_device,
    normalize_voice_prompt,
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
        "import sys; sys.stdout.buffer.write(" + repr(spoken) + ".encode('utf-8'))\n"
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

    def test_normalize_fixes_rotate_homophone_and_cn_degrees(self):
        self.assertEqual(normalize_voice_prompt("画面旋装九十度"), "画面旋转90度")
        self.assertEqual(normalize_voice_prompt("画面选转 90 度"), "画面旋转 90 度")

    def test_normalize_rewrites_cn_numbers_before_command_units(self):
        self.assertEqual(normalize_voice_prompt("裁剪前十秒"), "裁剪前10秒")
        self.assertEqual(normalize_voice_prompt("快进三倍"), "快进3倍")
        self.assertEqual(normalize_voice_prompt("透明度百分之五十"), "透明度50%")

    def test_normalize_fixes_reverse_only_in_command_context(self):
        self.assertEqual(normalize_voice_prompt("到放这个视频"), "倒放这个视频")
        self.assertEqual(normalize_voice_prompt("今天到放假"), "今天到放假")

    def test_normalize_leaves_unrelated_speech_alone(self):
        self.assertEqual(normalize_voice_prompt("今天天气怎么样"), "今天天气怎么样")
        self.assertEqual(normalize_voice_prompt("画面旋转 90 度"), "画面旋转 90 度")

    def test_transcribe_applies_command_correction(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            wav = d / "cmd.wav"
            write_wav(wav, 3200)
            cfg = LocalAsrConfig(bin=str(write_fake_asr(d, "画面旋装九十度")))
            self.assertEqual(transcribe_wav_to_prompt(cfg, wav, d), "画面旋转90度")

    def test_cli_voice_file_corrects_misheard_rotate(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            wav = d / "cmd.wav"
            write_wav(wav, 3200)
            media = d / "in.mp4"
            media.write_bytes(b"")
            fake = write_fake_asr(d, "画面旋装九十度")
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
            data = json.loads(proc.stdout)
            self.assertEqual(data["voice_text"], "画面旋转90度")
            self.assertTrue(data["ok"])
            self.assertIn("transpose", data.get("command") or proc.stdout)
            self.assertIn("画面旋装九十度", proc.stderr)
            self.assertIn("画面旋转90度", proc.stderr)

    def test_srt_to_prompt_rejects_empty_speech(self):
        with self.assertRaises(ValueError) as ctx:
            srt_to_prompt("1\n00:00:00,000 --> 00:00:01,000\n\n")
        self.assertIn("空", str(ctx.exception))

    def test_record_argv_macos_linux_windows(self):
        dst = "cmd.wav"
        mac = record_argv_for("macos", dst, None)
        self.assertEqual(mac[0], ffmpeg_bin())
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

    def test_audio_device_env_overrides_config(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg = UserConfig.load(tmp)
            cfg.apply_patch({"audio_device": "USB Mic"})
            cfg.save(tmp)
            with mock.patch.dict(os.environ, {"FFMPEG_AUDIO_DEVICE": ""}):
                self.assertEqual(configured_audio_device(tmp), "USB Mic")
            with mock.patch.dict(os.environ, {"FFMPEG_AUDIO_DEVICE": "Other Mic"}):
                self.assertEqual(configured_audio_device(tmp), "Other Mic")

    def test_config_with_bom_is_readable(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "config.json").write_text('{"audio_device":"1"}', encoding="utf-8-sig")
            self.assertEqual(UserConfig.load(tmp).audio_device, "1")

    def test_record_argv_fills_device_prefix(self):
        def dev(os_name, device):
            argv = record_argv_for(os_name, "cmd.wav", device)
            return argv[argv.index("-i") + 1]
        self.assertEqual(dev("windows", "麦克风 (Realtek Audio)"), "audio=麦克风 (Realtek Audio)")
        self.assertEqual(dev("windows", "audio=USB Mic"), "audio=USB Mic")
        self.assertEqual(dev("macos", "1"), ":1")
        self.assertEqual(dev("linux", "alsa_input.usb"), "alsa_input.usb")

    def test_parse_dshow_audio_devices(self):
        modern = (
            '[in#0 @ 000001] "Integrated Camera" (video)\n'
            '[in#0 @ 000001]   Alternative name "@device_pnp_cam"\n'
            '[in#0 @ 000001] "Capture Card" (video, audio)\n'
            '[in#0 @ 000001] "麦克风阵列 (Realtek(R) Audio)" (audio)\n'
            '[in#0 @ 000001]   Alternative name "@device_cm_mic"\n'
            '[in#0 @ 000001] "USB Mic" (audio)\r\n'
        )
        self.assertEqual(parse_dshow_audio_devices(modern),
                         ["麦克风阵列 (Realtek(R) Audio)", "USB Mic", "Capture Card"])
        legacy = (
            '[dshow @ 01] DirectShow video devices (some may be both video and audio devices)\n'
            '[dshow @ 01]  "Integrated Camera"\n'
            '[dshow @ 01]     Alternative name "@device_pnp_cam"\n'
            '[dshow @ 01] DirectShow audio devices\n'
            '[dshow @ 01]  "Old Mic"\n'
            '[dshow @ 01]     Alternative name "@device_cm_mic"\n'
        )
        self.assertEqual(parse_dshow_audio_devices(legacy), ["Old Mic"])

    def test_select_audio_device(self):
        listing = '[in#0 @ 01] "USB Mic" (audio)\n'
        self.assertEqual(select_audio_device("windows", "", lambda: listing), "USB Mic")
        self.assertEqual(select_audio_device("windows", "Mine", lambda: listing), "Mine")
        self.assertEqual(select_audio_device("macos", "", lambda: listing), "")
        with self.assertRaises(RuntimeError) as ctx:
            select_audio_device("windows", "", lambda: "")
        self.assertIn("麦克风", str(ctx.exception))

    def test_failed_recording_does_not_reuse_previous_wav(self):
        with tempfile.TemporaryDirectory() as tmp:
            wav = Path(tmp) / "cmd.wav"
            write_wav(wav, 3200)
            argv = [sys.executable, "-c", "import sys; sys.stderr.write('no device'); sys.exit(1)"]
            with self.assertRaises(RuntimeError) as ctx:
                record_with_argv(argv, wav, lambda: None)
            self.assertIn("no device", str(ctx.exception))
            self.assertFalse(wav.exists())

    def test_successful_recording_returns_new_wav(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "src.wav"
            write_wav(src, 3200)
            wav = Path(tmp) / "cmd.wav"
            code = ("import shutil, sys; sys.stderr.write('x' * 300000); "
                    "sys.stdin.readline(); shutil.copy(sys.argv[1], sys.argv[2])")
            argv = [sys.executable, "-c", code, str(src), str(wav)]
            self.assertEqual(record_with_argv(argv, wav, lambda: None), wav)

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

    def test_packaged_runtime_resolves_relative_asr_and_ffmpeg(self):
        with tempfile.TemporaryDirectory() as tmp:
            pkg = Path(tmp)
            ws = pkg / "workspace"
            bindir = pkg / "bin"
            models = pkg / "asr" / "models"
            ws.mkdir()
            bindir.mkdir()
            models.mkdir(parents=True)
            fake_ff = bindir / ("ffmpeg.exe" if os.name == "nt" else "ffmpeg")
            fake_fp = bindir / ("ffprobe.exe" if os.name == "nt" else "ffprobe")
            fake_asr = bindir / ("funasr-mnn.exe" if os.name == "nt" else "funasr-mnn")
            for p in (fake_ff, fake_fp, fake_asr):
                p.write_text("#!/bin/sh\n", encoding="utf-8")
                p.chmod(p.stat().st_mode | stat.S_IEXEC)
            (models / "model.mnn").write_bytes(b"mnn")
            (ws / "config.json").write_text(
                json.dumps({
                    "asr_bin": "bin/funasr-mnn" if os.name != "nt" else "bin/funasr-mnn.exe",
                    "asr_model_dir": "asr/models",
                    "ffmpeg_bin": "bin/ffmpeg" if os.name != "nt" else "bin/ffmpeg.exe",
                    "ffprobe_bin": "bin/ffprobe" if os.name != "nt" else "bin/ffprobe.exe",
                }),
                encoding="utf-8",
            )
            old_ff = os.environ.get("FFMPEG_BIN")
            old_fp = os.environ.get("FFPROBE_BIN")
            try:
                apply_packaged_runtime(ws)
                cfg = asr_config_from_workspace(ws)
                self.assertEqual(Path(cfg.bin).resolve(), fake_asr.resolve())
                self.assertEqual(Path(cfg.model_dir).resolve(), models.resolve())
                self.assertEqual(Path(ffmpeg_bin()).resolve(), fake_ff.resolve())
            finally:
                if old_ff is None:
                    os.environ.pop("FFMPEG_BIN", None)
                else:
                    os.environ["FFMPEG_BIN"] = old_ff
                if old_fp is None:
                    os.environ.pop("FFPROBE_BIN", None)
                else:
                    os.environ["FFPROBE_BIN"] = old_fp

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
