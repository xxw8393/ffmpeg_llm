"""单次语音口令：录音 / 读 wav → 本地 ASR → 文本，再交给现有 chat()。"""
from __future__ import annotations

import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from .asr_provider import LocalAsrConfig
from .config import UserConfig, resolve_workspace_path
from .llm import parse_cn_or_ascii_int
from .runner import extract_speech_audio, ffmpeg_bin
from .subtitle import parse_srt

MIN_WAV_BYTES = 44 + 1600  # 头 + 约 50ms 的 16kHz/16bit 单声道


def resolve_asr_bin(configured: str) -> str:
    trimmed = (configured or "").strip()
    return trimmed or "funasr-mnn"


def asr_config_from_workspace(workspace: str | Path) -> LocalAsrConfig:
    cfg = UserConfig.load(workspace)
    asr_bin = resolve_asr_bin(cfg.asr_bin)
    if asr_bin != "funasr-mnn":
        asr_bin = resolve_workspace_path(workspace, asr_bin) or asr_bin
    elif (Path(workspace).resolve().parent / "bin" / ("funasr-mnn.exe" if os.name == "nt" else "funasr-mnn")).is_file():
        asr_bin = str(Path(workspace).resolve().parent / "bin" / ("funasr-mnn.exe" if os.name == "nt" else "funasr-mnn"))
    model_dir = resolve_workspace_path(workspace, (cfg.asr_model_dir or "").strip(), expect_dir=True)
    return LocalAsrConfig(
        bin=asr_bin,
        model_dir=model_dir,
        language=(cfg.asr_language or "auto").strip() or "auto",
        enhance_audio=False,
    )


_CN_NUM = "零〇一二两三四五六七八九十百千"
_ALWAYS_FIXES = (
    ("七二零皮", "720p"),
    ("一零八零皮", "1080p"),
    ("拉夫斯", "LUFS"),
    ("归一话", "归一化"),
    ("旋装", "旋转"),
    ("选转", "旋转"),
    ("玄转", "旋转"),
    ("渲转", "旋转"),
    ("专正", "转正"),
    ("翻装", "翻转"),
    ("镜象", "镜像"),
    ("税印", "水印"),
    ("水应", "水印"),
    ("自幕", "字幕"),
    ("字木", "字幕"),
    ("淡除", "淡出"),
    ("裁减", "裁剪"),
)
_CONTEXT_FIXES = (
    ("到放", "倒放"),
    ("道放", "倒放"),
    ("倒方", "倒放"),
    ("到带", "倒带"),
    ("淡音", "淡入"),
    ("但入", "淡入"),
    ("但出", "淡出"),
    ("想度", "响度"),
    ("快近", "快进"),
    ("满放", "慢放"),
    ("倍素", "倍速"),
)
_COMMAND_CONTEXT = (
    "画面", "视频", "音频", "字幕", "水印", "旋转", "裁剪", "倒放",
    "淡入", "淡出", "响度", "这个", "这段", "把", "影片", "片子",
)


def _replace_pairs(text: str, pairs: tuple[tuple[str, str], ...]) -> str:
    for src, dst in sorted(pairs, key=lambda item: len(item[0]), reverse=True):
        text = text.replace(src, dst)
    return text


def _rewrite_cn_numbers(text: str) -> str:
    def pct(match: re.Match[str]) -> str:
        value = parse_cn_or_ascii_int(match.group(1))
        return f"{value}%" if value is not None else match.group(0)

    def unit(match: re.Match[str]) -> str:
        value = parse_cn_or_ascii_int(match.group(1))
        return f"{value}{match.group(2)}" if value is not None else match.group(0)

    text = re.sub(rf"百分之([{_CN_NUM}]+)", pct, text)
    return re.sub(rf"([{_CN_NUM}]+)(度|秒|倍|%|％)", unit, text)


def normalize_voice_prompt(text: str) -> str:
    """把识别文本里的项目口令近音和数字收成规划器能解析的写法。"""
    corrected = (text or "").strip()
    if not corrected:
        return corrected
    corrected = _replace_pairs(corrected, _ALWAYS_FIXES)
    if any(marker in corrected for marker in _COMMAND_CONTEXT):
        corrected = _replace_pairs(corrected, _CONTEXT_FIXES)
    return _rewrite_cn_numbers(corrected)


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
    if os_name == "windows" and not chosen.startswith(("audio=", "video=")):
        chosen = "audio=" + chosen
    elif os_name == "macos" and ":" not in chosen:
        chosen = ":" + chosen
    return [
        ffmpeg_bin(), "-hide_banner", "-y", "-f", fmt, "-i", chosen,
        "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", str(dst),
    ]


def _current_os() -> str:
    if sys.platform == "darwin":
        return "macos"
    if sys.platform.startswith("win"):
        return "windows"
    return "linux"


def configured_audio_device(workspace: str | Path) -> str:
    """环境变量 FFMPEG_AUDIO_DEVICE 优先于 config.json 的 audio_device。"""
    env = (os.environ.get("FFMPEG_AUDIO_DEVICE") or "").strip()
    return env or str(UserConfig.load(workspace).audio_device or "").strip()


def parse_dshow_audio_devices(listing: str) -> list[str]:
    """从 `ffmpeg -list_devices true -f dshow -i dummy` 的输出里取录音设备，纯音频设备在前。"""
    audio: list[str] = []
    mixed: list[str] = []
    legacy_audio = False
    for raw in listing.splitlines():
        line = raw.strip()
        if line.startswith("["):
            line = line.partition("]")[2].strip()
        if line.startswith("DirectShow video devices"):
            legacy_audio = False
        elif line.startswith("DirectShow audio devices"):
            legacy_audio = True
        if not line.startswith('"'):
            continue
        end = line.rfind('"')
        if end <= 1:
            continue
        name, rest = line[1:end], line[end + 1:].strip()
        if rest.startswith("(") and rest.endswith(")"):
            kinds = [k.strip() for k in rest[1:-1].split(",")]
            if kinds == ["audio"]:
                audio.append(name)
            elif "audio" in kinds:
                mixed.append(name)
        elif not rest and legacy_audio:
            audio.append(name)
    return audio + mixed


def _list_dshow_devices() -> str:
    try:
        proc = subprocess.run(
            [ffmpeg_bin(), "-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            timeout=15,
        )
    except (OSError, subprocess.TimeoutExpired):
        return ""
    return proc.stderr.decode("utf-8", errors="replace")


def select_audio_device(os_name: str, configured: str, list_devices=_list_dshow_devices) -> str:
    """已配置则直接用；Windows 未配置时自动选第一个麦克风。"""
    configured = (configured or "").strip()
    if configured or os_name != "windows":
        return configured
    devices = parse_dshow_audio_devices(list_devices())
    if not devices:
        raise RuntimeError(
            "没有找到可用的麦克风。请检查麦克风是否已连接、Windows 隐私设置是否允许访问麦克风，"
            "或在 config.json 的 audio_device 里填写设备名。"
        )
    return devices[0]


def record_with_argv(argv: list[str], dst: str | Path, wait) -> Path:
    """启动录音进程，wait() 返回后停止，并确认拿到的是本次录音。"""
    dst_p = Path(dst)
    # 清掉上一次录音，避免本次失败时把旧口令再执行一遍。
    try:
        dst_p.unlink(missing_ok=True)
    except OSError as e:
        raise RuntimeError(f"无法清理上一次录音：{e}") from e
    with tempfile.TemporaryFile() as log:
        try:
            proc = subprocess.Popen(
                argv, shell=False, stdin=subprocess.PIPE,
                stdout=subprocess.DEVNULL, stderr=log,
            )
        except OSError as e:
            raise RuntimeError(f"启动录音失败：{e}") from e
        try:
            wait()
        except Exception as e:
            proc.kill()
            proc.wait()
            raise RuntimeError(f"读取回车失败：{e}") from e
        try:
            proc.communicate(input=b"q\n", timeout=30)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise RuntimeError("等待录音结束超时。") from None
        log.seek(0)
        stderr = log.read().decode("utf-8", errors="replace")
    if not dst_p.is_file() or wav_is_too_short(dst_p):
        raise RuntimeError(
            "录音失败或音频过短。请检查麦克风权限，或在 config.json 的 audio_device"
            "（也可用环境变量 FFMPEG_AUDIO_DEVICE）里指定麦克风。\n" + stderr[-400:]
        )
    return dst_p


def record_until_enter(dst: str | Path, device: str | None = None) -> Path:
    if not sys.stdin.isatty():
        raise RuntimeError("当前不是交互终端，无法录音。请改用 --voice-file <wav>。")
    dst_p = Path(dst)
    dst_p.parent.mkdir(parents=True, exist_ok=True)
    if device is None:
        device = os.environ.get("FFMPEG_AUDIO_DEVICE") or ""
    os_name = _current_os()
    chosen = select_audio_device(os_name, device)
    argv = record_argv_for(os_name, dst_p, chosen)

    def wait():
        shown = f"（麦克风：{chosen}）" if chosen else ""
        print(f"正在录音{shown}，按回车结束…", file=sys.stderr)
        sys.stdin.readline()

    return record_with_argv(argv, dst_p, wait)


def transcribe_wav_raw(cfg: LocalAsrConfig, wav: str | Path, work_dir: str | Path) -> str:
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


def transcribe_wav_to_prompt(cfg: LocalAsrConfig, wav: str | Path, work_dir: str | Path) -> str:
    return normalize_voice_prompt(transcribe_wav_raw(cfg, wav, work_dir))


def capture_voice_prompt(workspace: str | Path, voice_file: str | None = None) -> str:
    ws = Path(workspace)
    ws.mkdir(parents=True, exist_ok=True)
    voice_dir = ws / "_voice"
    voice_dir.mkdir(parents=True, exist_ok=True)
    wav = Path(voice_file) if voice_file else record_until_enter(
        voice_dir / "cmd.wav", configured_audio_device(ws))
    cfg = asr_config_from_workspace(ws)
    try:
        raw = transcribe_wav_raw(cfg, wav, voice_dir)
    except ValueError as e:
        raise RuntimeError(str(e)) from e
    text = normalize_voice_prompt(raw)
    print(f"识别结果：{raw}", file=sys.stderr)
    if text != raw:
        print(f"纠错后：{text}", file=sys.stderr)
    return text
