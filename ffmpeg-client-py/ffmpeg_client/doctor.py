"""一键环境体检（借鉴 yt-dlp）：与 Rust 版 doctor.rs 对等。"""
from __future__ import annotations

import json
import shutil
import subprocess

from .runner import ffmpeg_bin, ffprobe_bin

KEY_ENCODERS = ("libx264", "libx265", "libvpx-vp9", "libopus", "libmp3lame")
KEY_FILTERS = (
    "subtitles", "drawtext", "afftdn", "arnndn", "delogo", "loudnorm", "palettegen", "boxblur",
)


def _first_line(cmd: str, args: list[str]) -> str | None:
    try:
        r = subprocess.run([cmd, *args], shell=False, capture_output=True, text=True, timeout=10)
        if r.returncode != 0:
            return None
        lines = r.stdout.splitlines()
        return lines[0].strip() if lines else None
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
        return None


def _check_list(bin_name: str, flag: str, names: tuple[str, ...]) -> dict[str, bool]:
    try:
        r = subprocess.run([bin_name, "-hide_banner", flag], shell=False, capture_output=True, text=True, timeout=15)
        text = r.stdout if r.returncode == 0 else ""
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
        text = ""
    found_tokens = set()
    for line in text.splitlines():
        parts = line.split()
        if len(parts) >= 2:
            found_tokens.add(parts[1])
    return {name: (name in found_tokens) for name in names}


def doctor_report() -> dict:
    ff = ffmpeg_bin()
    fp = ffprobe_bin()
    ff_ver = _first_line(ff, ["-version"])
    fp_ver = _first_line(fp, ["-version"])
    encs = _check_list(ff, "-encoders", KEY_ENCODERS) if ff_ver else {k: False for k in KEY_ENCODERS}
    flts = _check_list(ff, "-filters", KEY_FILTERS) if ff_ver else {k: False for k in KEY_FILTERS}
    has_funasr = shutil.which("funasr-mnn") is not None
    return {
        "ffmpeg": ff_ver,
        "ffprobe": fp_ver,
        "encoders": encs,
        "filters": flts,
        "funasr_mnn": has_funasr,
        "ok": bool(ff_ver and fp_ver),
    }


def run_doctor(as_json: bool = False) -> int:
    rep = doctor_report()
    if as_json:
        print(json.dumps(rep, ensure_ascii=False, indent=2))
        return 0 if rep["ok"] else 1
    print("ffmpeg-client 环境体检：")
    print(f"  ffmpeg:      {rep['ffmpeg'] or '❌ 未找到（请安装完整版 FFmpeg 或设置 FFMPEG_BIN）'}")
    print(f"  ffprobe:     {rep['ffprobe'] or '❌ 未找到（请安装完整版 FFmpeg 或设置 FFPROBE_BIN）'}")
    print(f"  funasr-mnn:  {'✅ 可用' if rep['funasr_mnn'] else '⚠ 未在 PATH 中找到（可选，本地 ASR 用）'}")
    miss_enc = [k for k, v in rep["encoders"].items() if not v]
    miss_flt = [k for k, v in rep["filters"].items() if not v]
    print(f"  关键编码器:  {'✅ 全部就绪' if not miss_enc else '⚠ 缺失：' + ', '.join(miss_enc)}")
    print(f"  关键滤镜:    {'✅ 全部就绪' if not miss_flt else '⚠ 缺失：' + ', '.join(miss_flt)}")
    return 0 if rep["ok"] else 1
