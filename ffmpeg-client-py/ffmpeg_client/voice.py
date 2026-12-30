"""单次语音口令：录音 / 读 wav → 本地 ASR → 文本，再交给现有 chat()。"""
from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

from .asr_provider import LocalAsrConfig
from .config import UserConfig
from .runner import FFMPEG, extract_speech_audio
from .subtitle import parse_srt

MIN_WAV_BYTES = 44 + 1600  # 头 + 约 50ms 的 16kHz/16bit 单声道


def resolve_asr_bin(configured: str) -> str:
    trimmed = (configured or "").strip()
    return trimmed or "funasr-mnn"


def asr_config_from_workspace(workspace: str | Path) -> LocalAsrConfig:
    cfg = UserConfig.load(workspace)
    return LocalAsrConfig(
        bin=resolve_asr_bin(cfg.asr_bin),
        model_dir=(cfg.asr_model_dir or "").strip(),
        language=(cfg.asr_language or "auto").strip() or "auto",
        enhance_audio=False,
    )


def srt_to_prompt(srt: str) -> str:
    parts = []
    for cue in parse_srt(srt):
        text = cue.text.replace("\n", " ").strip()
        if text:
            parts.append(text)
    if not parts:
        raise ValueError("语音识别结果为空，未执行。")
    return " ".join(parts)


def wav_is_too_short(path: str | Path) -> bool:
    p = Path(path)
    try:
        return p.stat().st_size < MIN_WAV_BYTES
    except OSError:
        return True


def record_argv_for(os_name: str, dst: str | Path, device: str | None = None) -> list[str]:
    defaults = {
        "macos": ("avfoundation", ":0"),
        "linux": ("pulse", "default"),
        "windows": ("dshow", "audio=Microphone"),
    }
    if os_name not in defaults:
        raise ValueError(f"不支持的录音平台：{os_name}")
    fmt, default_dev = defaults[os_name]
    chosen = (device or "").strip() or default_dev
    return [
        FFMPEG, "-hide_banner", "-y", "-f", fmt, "-i", chosen,
        "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", str(dst),
    ]


def _current_os() -> str:
    if sys.platform == "darwin":
        return "macos"
    if sys.platform.startswith("win"):
        return "windows"
    return "linux"


def record_until_enter(dst: str | Path) -> Path:
    if not sys.stdin.isatty():
        raise RuntimeError("当前不是交互终端，无法录音。请改用 --voice-file <wav>。")
    dst_p = Path(dst)
    dst_p.parent.mkdir(parents=True, exist_ok=True)
    device = os.environ.get("FFMPEG_AUDIO_DEVICE")
    argv = record_argv_for(_current_os(), dst_p, device)
    proc = subprocess.Popen(
        argv, shell=False, stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        text=True,
    )
    print("正在录音，按回车结束…", file=sys.stderr)
    try:
        sys.stdin.readline()
    except Exception as e:
        proc.kill()
        raise RuntimeError(f"读取回车失败：{e}") from e
    try:
        if proc.stdin:
            proc.stdin.write("q\n")
            proc.stdin.flush()
    except OSError:
        pass
    _stdout, stderr = proc.communicate(timeout=30)
    if not dst_p.is_file() or wav_is_too_short(dst_p):
        tail = (stderr or "")[-400:]
        raise RuntimeError(
            "录音失败或音频过短。请检查麦克风权限，或设置 FFMPEG_AUDIO_DEVICE。\n" + tail
        )
    return dst_p


def transcribe_wav_to_prompt(cfg: LocalAsrConfig, wav: str | Path, work_dir: str | Path) -> str:
    wav_p = Path(wav)
    if not wav_p.is_file():
        raise RuntimeError(f"找不到语音文件：{wav_p}")
    if wav_is_too_short(wav_p):
        raise RuntimeError("语音文件过短或为空，未执行。")
    work = Path(work_dir)
    work.mkdir(parents=True, exist_ok=True)
    speech = work / "voice.speech.wav"
    srt = work / "voice.srt"
    ext = extract_speech_audio(wav_p, speech, sample_rate=16000, channels=1,
                               enhance=cfg.enhance_audio)
    asr_wav = speech if ext.ok else wav_p
    try:
        cfg.transcribe_wav(asr_wav, srt)
    except FileNotFoundError as e:
        raise RuntimeError(f"启动本地 ASR（{cfg.bin}）失败：{e}") from e
    except RuntimeError:
        raise
    except Exception as e:
        raise RuntimeError(f"启动本地 ASR（{cfg.bin}）失败：{e}") from e
    try:
        return srt_to_prompt(srt.read_text(encoding="utf-8"))
    except ValueError as e:
        raise RuntimeError(str(e)) from e


def capture_voice_prompt(workspace: str | Path, voice_file: str | None = None) -> str:
    ws = Path(workspace)
    ws.mkdir(parents=True, exist_ok=True)
    voice_dir = ws / "_voice"
    voice_dir.mkdir(parents=True, exist_ok=True)
    wav = Path(voice_file) if voice_file else record_until_enter(voice_dir / "cmd.wav")
    cfg = asr_config_from_workspace(ws)
    try:
        text = transcribe_wav_to_prompt(cfg, wav, voice_dir)
    except ValueError as e:
        raise RuntimeError(str(e)) from e
    print(f"识别结果：{text}", file=sys.stderr)
    return text
