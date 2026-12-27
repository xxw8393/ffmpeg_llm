"""零依赖高级剪辑工作流：
1. 一键社媒适配导出预设（抖音 / 小红书 / B站 / YouTube）
2. 画面 + 音频联合去片头/片尾边界计算
3. 自动生成 FFmetadata 章节文件
4. 口播废话/重复句区间解析（配合本地模型与 SRT）
5. FFmpeg 报错自愈重试提示/计划解析
"""
from __future__ import annotations

import json
import re
import urllib.request
from typing import Any

from .schema import Output, Plan, Segment

# 一键社媒适配导出预设
SOCIAL_PRESETS: dict[str, dict[str, Any]] = {
    "douyin": {
        "width": 1080, "height": 1920, "fps": 30,
        "resize_mode": "blur", "blur_background": True,
        "loudnorm": -16.0, "crf": 23, "format": "mp4",
    },
    "xiaohongshu": {
        "width": 1080, "height": 1440, "fps": 30,
        "resize_mode": "blur", "blur_background": True,
        "loudnorm": -16.0, "crf": 22, "format": "mp4",
    },
    "bilibili": {
        "width": 1920, "height": 1080, "fps": 30,
        "resize_mode": "fit", "blur_background": False,
        "loudnorm": -16.0, "crf": 20, "format": "mp4",
    },
    "youtube": {
        "width": 1920, "height": 1080, "fps": 30,
        "resize_mode": "fit", "blur_background": False,
        "loudnorm": -14.0, "crf": 20, "format": "mp4",
    },
}


def apply_social_preset(plan: Plan, platform: str) -> Plan:
    """将社媒平台预设应用到 Plan 的主输出（不破坏已有路径/字幕）。"""
    key = platform.strip().lower()
    preset = SOCIAL_PRESETS.get(key)
    if not preset:
        raise ValueError(f"不支持的社媒预设：{platform}（可选：{', '.join(SOCIAL_PRESETS)}）")
    out: Output = plan.output
    out.width = preset["width"]
    out.height = preset["height"]
    out.fps = preset["fps"]
    out.resize_mode = preset["resize_mode"]
    out.blur_background = preset["blur_background"]
    out.loudnorm = preset["loudnorm"]
    out.crf = preset["crf"]
    out.format = preset["format"]
    return plan


def compute_trim_bounds(duration: float,
                        black_intervals: list[tuple[float, float]] | None = None,
                        silence_intervals: list[tuple[float, float]] | None = None,
                        edge_tol: float = 0.25) -> tuple[float, float]:
    """根据黑屏与静音区间计算建议裁剪的 (start, end) 边界。"""
    start = 0.0
    end = max(0.0, float(duration))
    for intervals in (black_intervals or [], silence_intervals or []):
        for s, e in intervals:
            if s <= edge_tol and e > start and e < end:
                start = max(start, e)
            if e >= end - edge_tol and s < end and s > start:
                end = min(end, s)
    if end <= start:
        return (0.0, max(0.0, float(duration)))
    return (round(start, 3), round(end, 3))


def build_ffmetadata_chapters(chapters: list[tuple[float, float, str]],
                              title: str = "") -> str:
    """生成 FFmpeg `;FFMETADATA1` 章节文件内容，单位毫秒。"""
    lines = [";FFMETADATA1"]
    if title:
        lines.append(f"title={title}")
    for start_s, end_s, ch_title in chapters:
        s_ms = max(0, int(round(start_s * 1000)))
        e_ms = max(s_ms + 1, int(round(end_s * 1000)))
        lines.extend([
            "",
            "[CHAPTER]",
            "TIMEBASE=1/1000",
            f"START={s_ms}",
            f"END={e_ms}",
            f"title={ch_title}",
        ])
    return "\n".join(lines) + "\n"


def parse_keep_segments_json(raw: str, source_index: int = 0) -> list[Segment]:
    """解析本地模型返回的保留片段 JSON，生成 FFmpeg Plan 的 segments。"""
    cleaned = re.sub(r"^```(?:json)?\s*|\s*```$", "", raw.strip(), flags=re.I)
    data = json.loads(cleaned)
    items = data.get("segments", []) if isinstance(data, dict) else (data if isinstance(data, list) else [])
    segs: list[Segment] = []
    for it in items:
        if not isinstance(it, dict):
            continue
        start = float(it.get("start", 0.0))
        if "duration" in it and it["duration"] is not None:
            dur = float(it["duration"])
        elif "end" in it and it["end"] is not None:
            dur = max(0.0, float(it["end"]) - start)
        else:
            dur = None
        if dur is not None and dur <= 0:
            continue
        segs.append(Segment(source=source_index, start=max(0.0, start), duration=dur))
    return segs


def heal_plan_with_llm(plan: Plan, stderr_tail: str, base_url: str, model: str,
                       api_key: str = "", timeout: int = 120) -> Plan:
    """FFmpeg 执行失败时，把原 Plan + stderr_tail 喂回本地模型尝试自愈修复。"""
    url = base_url.rstrip("/") + "/chat/completions"
    system = (
        "你是 FFmpeg Plan 修复器。根据失败日志修复输入的 JSON Plan（例如像素格式、偶数宽高、"
        "滤镜顺序、不支持的编码参数）。只返回修复后的完整 JSON Plan 对象，不要输出解释。"
    )
    user = (
        f"原 Plan：\n{json.dumps(plan.to_dict(), ensure_ascii=False)}\n\n"
        f"FFmpeg 错误日志尾部：\n{stderr_tail}"
    )
    payload = {
        "model": model,
        "temperature": 0.1,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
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
    raw = str(data["choices"][0]["message"]["content"]).strip()
    cleaned = re.sub(r"^```(?:json)?\s*|\s*```$", "", raw, flags=re.I)
    return Plan.from_dict(json.loads(cleaned))


def compute_keep_segments_with_margin(
    duration: float,
    silence_intervals: list[tuple[float, float]],
    margin: float = 0.1,
    min_segment: float = 0.5,
) -> list[tuple[float, float]]:
    """借鉴 auto-editor：将静音区间转为带前后缓冲的保留片段，并合并过短碎片段。"""
    total = max(0.0, float(duration))
    if total == 0.0:
        return []
    sil = []
    for s, e in silence_intervals:
        ns = max(0.0, s + margin)
        ne = min(total, e - margin)
        if ne > ns:
            sil.append((ns, ne))
    sil.sort()

    keeps: list[tuple[float, float]] = []
    cur = 0.0
    for s, e in sil:
        if s > cur:
            keeps.append((cur, s))
        cur = max(cur, e)
    if cur < total:
        keeps.append((cur, total))

    merged: list[tuple[float, float]] = []
    for s, e in keeps:
        if e - s < min_segment:
            if merged:
                merged[-1] = (merged[-1][0], round(e, 3))
        else:
            merged.append((round(s, 3), round(e, 3)))
    return merged


def render_output_template(template: str, vars_map: dict[str, str]) -> str:
    """借鉴 yt-dlp：渲染输出文件名模板，例如 '{stem}_{preset}_{height}p.{ext}'。"""
    out = template
    for k, v in vars_map.items():
        out = out.replace("{" + k + "}", str(v))
    return out


def render_pipeline_template(pipeline_json: str, vars_map: dict[str, str]) -> str:
    """借鉴 Editly / Remotion：替换 JSON Pipeline 中的 {{var}} 模板变量。"""
    out = pipeline_json
    for k, v in vars_map.items():
        out = out.replace("{{" + k + "}}", str(v))
    return out


def _secs_to_tc(secs: float, fps: int = 30) -> str:
    f = max(1, int(fps))
    total_frames = int(round(max(0.0, secs) * f))
    frames = total_frames % f
    total_s = total_frames // f
    s = total_s % 60
    m = (total_s // 60) % 60
    h = total_s // 3600
    return f"{h:02d}:{m:02d}:{s:02d}:{frames:02d}"


def export_edl(segments: list[tuple[float, float]], title: str = "ffmpeg_client", fps: int = 30) -> str:
    """导出标准 CMX 3600 EDL 时间线，可直接导入 DaVinci Resolve / Premiere Pro 微调。"""
    lines = [
        f"TITLE: {title or 'ffmpeg_client'}",
        "FCM: NON-DROP FRAME",
        "",
    ]
    rec_cur = 0.0
    for i, (s, e) in enumerate(segments, 1):
        dur = max(0.0, e - s)
        rec_end = rec_cur + dur
        lines.append(
            f"{i:03d}  AX       V     C        "
            f"{_secs_to_tc(s, fps)} {_secs_to_tc(e, fps)} "
            f"{_secs_to_tc(rec_cur, fps)} {_secs_to_tc(rec_end, fps)}"
        )
        rec_cur = rec_end
    return "\n".join(lines) + "\n"

