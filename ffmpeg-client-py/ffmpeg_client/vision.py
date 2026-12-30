"""零依赖多模态本地模型辅助模块（直接复用 OpenAI-compatible 图片输入）。

使用纯标准库 base64 + urllib.request + FFmpeg 抽帧，支持：
1. 自动定位水印 / 敏感区域 -> list[BlurRegion]
2. 智能封面选帧 + 自动配标题
3. 成片视觉自检（字幕压脸 / 黑边 / 旋转 / 曝光）
4. 画面风格分析 -> 推荐 eq 预设与字幕样式
"""
from __future__ import annotations

import base64
import json
import os
import re
import subprocess
import tempfile
import urllib.request
from pathlib import Path
from typing import Any

from .runner import ffmpeg_bin, probe
from .schema import BlurRegion


def encode_image_data_url(path: str | Path) -> str:
    """将本地图片编码为 OpenAI-compatible data URL。"""
    p = Path(path)
    ext = p.suffix.lower().lstrip(".")
    mime = "image/jpeg" if ext in ("jpg", "jpeg") else f"image/{ext or 'png'}"
    b64 = base64.b64encode(p.read_bytes()).decode("ascii")
    return f"data:{mime};base64,{b64}"


def extract_frames(video_path: str | Path, timestamps: list[float],
                   out_dir: str | Path) -> list[Path]:
    """按指定时间点使用 FFmpeg 抽取 JPEG 帧。"""
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    frames: list[Path] = []
    for i, ts in enumerate(timestamps):
        dst = out / f"frame_{i:02d}.jpg"
        argv = [ffmpeg_bin(), "-hide_banner", "-loglevel", "error", "-y",
                "-ss", f"{ts:.3f}", "-i", str(video_path),
                "-frames:v", "1", "-q:v", "3", str(dst)]
        try:
            r = subprocess.run(argv, shell=False, capture_output=True, text=True, timeout=30)
            if r.returncode == 0 and dst.is_file():
                frames.append(dst)
        except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
            break
    return frames


def _chat_vision(base_url: str, model: str, system: str, text: str,
                 image_paths: list[Path], api_key: str = "", timeout: int = 120) -> str:
    url = base_url.rstrip("/") + "/chat/completions"
    content: list[dict[str, Any]] = [{"type": "text", "text": text}]
    for img in image_paths:
        content.append({
            "type": "image_url",
            "image_url": {"url": encode_image_data_url(img)},
        })
    payload = {
        "model": model,
        "temperature": 0.1,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": content},
        ],
    }
    headers = {"Content-Type": "application/json"}
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    req = urllib.request.Request(
        url,
        data=json.dumps(payload, ensure_ascii=False).encode("utf-8"),
        headers=headers,
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    return str(data["choices"][0]["message"]["content"]).strip()


def _extract_json(raw: str) -> Any:
    cleaned = re.sub(r"^```(?:json)?\s*|\s*```$", "", raw.strip(), flags=re.I)
    return json.loads(cleaned)


def parse_blur_regions_json(raw: str, width: int, height: int,
                            default_mode: str = "boxblur") -> list[BlurRegion]:
    """解析模型返回的区域 JSON（支持 0~1 归一化坐标或像素坐标）。"""
    data = _extract_json(raw)
    items = data.get("regions", []) if isinstance(data, dict) else (data if isinstance(data, list) else [])
    out: list[BlurRegion] = []
    for it in items:
        if not isinstance(it, dict):
            continue
        x = float(it.get("x", 0))
        y = float(it.get("y", 0))
        w = float(it.get("w", 0))
        h = float(it.get("h", 0))
        if 0 <= x <= 1 and 0 <= y <= 1 and 0 < w <= 1 and 0 < h <= 1:
            x, w = x * width, w * width
            y, h = y * height, h * height
        ix, iy, iw, ih = max(0, int(round(x))), max(0, int(round(y))), max(1, int(round(w))), max(1, int(round(h)))
        mode = str(it.get("mode", default_mode))
        if mode not in ("boxblur", "delogo"):
            mode = default_mode
        out.append(BlurRegion(x=ix, y=iy, w=iw, h=ih, mode=mode))
    return out


def parse_cover_selection_json(raw: str, timestamps: list[float]) -> dict[str, Any]:
    data = _extract_json(raw)
    idx = int(data.get("index", 0)) if isinstance(data, dict) else 0
    if not (0 <= idx < len(timestamps)):
        idx = 0
    return {
        "index": idx,
        "timestamp": timestamps[idx] if timestamps else 0.0,
        "title": str(data.get("title", "")) if isinstance(data, dict) else "",
        "reason": str(data.get("reason", "")) if isinstance(data, dict) else "",
    }


def parse_visual_inspection_json(raw: str) -> dict[str, Any]:
    data = _extract_json(raw)
    if not isinstance(data, dict):
        return {"ok": False, "issues": ["模型未返回有效 JSON"], "suggestions": []}
    return {
        "ok": bool(data.get("ok", True)),
        "issues": [str(x) for x in (data.get("issues") or [])],
        "suggestions": [str(x) for x in (data.get("suggestions") or [])],
    }


def parse_scene_style_json(raw: str) -> dict[str, Any]:
    data = _extract_json(raw)
    if not isinstance(data, dict):
        return {"scene": "unknown", "eq_preset": "none", "subtitle_position": "bottom-left", "fontsize": 32}
    return {
        "scene": str(data.get("scene", "unknown")),
        "eq_preset": str(data.get("eq_preset", "none")),
        "subtitle_position": str(data.get("subtitle_position", "bottom-left")),
        "fontsize": int(data.get("fontsize", 32)),
        "notes": str(data.get("notes", "")),
    }


def detect_blur_regions(video_path: str | Path, base_url: str, model: str,
                        prompt: str = "找出画面中的水印、台标或敏感信息区域",
                        mode: str = "boxblur", api_key: str = "") -> list[BlurRegion]:
    info = probe(video_path)
    w, h = info.width or 1920, info.height or 1080
    ts = [max(0.0, (info.duration or 2.0) * 0.5)]
    with tempfile.TemporaryDirectory() as tmp:
        frames = extract_frames(video_path, ts, tmp)
        if not frames:
            return []
        system = (
            "你是视频隐私脱敏定位器。只返回 JSON："
            '{"regions": [{"x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1, "mode": "boxblur"}]}'
            "（x,y,w,h 为 0~1 归一化坐标，mode 为 boxblur 或 delogo）。"
        )
        raw = _chat_vision(base_url, model, system, prompt, frames, api_key=api_key)
        return parse_blur_regions_json(raw, w, h, default_mode=mode)


def select_cover_frame(video_path: str | Path, base_url: str, model: str,
                       count: int = 5, api_key: str = "") -> dict[str, Any]:
    info = probe(video_path)
    dur = info.duration or 10.0
    count = max(1, min(12, count))
    timestamps = [round(dur * (i + 1) / (count + 1), 2) for i in range(count)]
    with tempfile.TemporaryDirectory() as tmp:
        frames = extract_frames(video_path, timestamps, tmp)
        if not frames:
            return {"index": 0, "timestamp": 0.0, "title": "", "reason": "抽帧失败"}
        system = (
            "你是视频封面策划。从给出的候选帧里挑最清晰、构图最好的一帧，并拟一个简短标题。"
            '只返回 JSON：{"index": 0, "title": "标题", "reason": "理由"}。'
        )
        raw = _chat_vision(base_url, model, system, f"共 {len(frames)} 帧，索引从 0 开始。", frames, api_key=api_key)
        return parse_cover_selection_json(raw, timestamps[:len(frames)])


def inspect_output_visual(video_path: str | Path, base_url: str, model: str,
                          api_key: str = "") -> dict[str, Any]:
    info = probe(video_path)
    dur = info.duration or 6.0
    timestamps = [round(dur * r, 2) for r in (0.2, 0.5, 0.8)]
    with tempfile.TemporaryDirectory() as tmp:
        frames = extract_frames(video_path, timestamps, tmp)
        if not frames:
            return {"ok": False, "issues": ["抽帧失败"], "suggestions": []}
        system = (
            "你是视频成片质检员。检查字幕是否压脸/出界、是否有异常黑边、旋转方向是否正确、曝光是否异常。"
            '只返回 JSON：{"ok": true, "issues": [], "suggestions": []}。'
        )
        raw = _chat_vision(base_url, model, system, "请检查这几帧成片质量。", frames, api_key=api_key)
        return parse_visual_inspection_json(raw)


def analyze_scene_style(video_path: str | Path, base_url: str, model: str,
                        api_key: str = "") -> dict[str, Any]:
    info = probe(video_path)
    dur = info.duration or 6.0
    timestamps = [round(dur * r, 2) for r in (0.25, 0.75)]
    with tempfile.TemporaryDirectory() as tmp:
        frames = extract_frames(video_path, timestamps, tmp)
        if not frames:
            return {"scene": "unknown", "eq_preset": "none", "subtitle_position": "bottom-left", "fontsize": 32}
        system = (
            "你是视频视觉风格分析师。根据画面判断场景并推荐调色与字幕参数。"
            '只返回 JSON：{"scene": "indoor/outdoor/night/slides", '
            '"eq_preset": "bright/vivid/cinematic/soft/none", '
            '"subtitle_position": "bottom-left/center/top-left", "fontsize": 32, "notes": ""}。'
        )
        raw = _chat_vision(base_url, model, system, "请分析画面风格并给出推荐参数。", frames, api_key=api_key)
        return parse_scene_style_json(raw)


def parse_language_hint_json(raw: str, min_confidence: float = 0.7) -> dict[str, Any]:
    """解析模型返回的语种判定 JSON；置信度不足或 unknown 时回退为 auto。"""
    data = _extract_json(raw)
    if not isinstance(data, dict):
        return {"language": "auto", "confidence": 0.0, "source": "fallback"}
    lang = str(data.get("language", "unknown")).strip().lower()
    conf = float(data.get("confidence", 0.0))
    if lang in ("", "unknown", "none") or conf < min_confidence:
        return {"language": "auto", "raw_language": lang, "confidence": conf, "source": "fallback"}
    return {"language": lang, "confidence": conf, "source": "vision"}


def detect_video_language(video_path: str | Path, base_url: str, model: str,
                          min_confidence: float = 0.7, api_key: str = "") -> dict[str, Any]:
    """抽封面/关键帧让本地多模态模型预判主语言，供 ASR 选择语种（低置信度回退 auto）。"""
    info = probe(video_path)
    dur = info.duration or 10.0
    timestamps = [round(dur * r, 2) for r in (0.1, 0.5)]
    with tempfile.TemporaryDirectory() as tmp:
        frames = extract_frames(video_path, timestamps, tmp)
        if not frames:
            return {"language": "auto", "confidence": 0.0, "source": "fallback"}
        system = (
            "你是视频主语言识别器。根据封面/关键帧中的标题、字幕或文字判断视频主语言。"
            '只返回 JSON：{"language": "zh|en|ja|ko|unknown", "confidence": 0.0}。'
        )
        raw = _chat_vision(base_url, model, system, "请判断视频主语言。", frames, api_key=api_key)
        return parse_language_hint_json(raw, min_confidence=min_confidence)

