"""把自然语言变成 Plan 的适配层。

- OpenAIPlanner：接任意 OpenAI-compatible 端点，用 function calling 只输出结构化 JSON。
- RulePlanner：零依赖离线兜底。两个 Planner 共用 CAPABILITIES / UNSUPPORTED_HINTS，
  命中的能力写进 Plan.recognized，明确不支持的写进 Plan.unsupported，
  「一句都没识别到」写进 Plan.warnings —— 绝不假装听懂。
"""
from __future__ import annotations

import json
import os
import re
from typing import Any, Protocol

from .schema import (Plan, Source, Output, Visualize, Overlay, Keyframe, Segment,
                     AudioTrack, TextOverlay, EqSettings, HLSConfig,
                     CAPABILITIES, UNSUPPORTED_HINTS, CLOUD_ROUTED_UNSUPPORTED,
                     detect_intents, detect_unsupported, detect_unsupported_routed,
                     detect_cloud_op, capability_list, cloud_capability_list,
                     capture_cloud_context, merge_cloud_params)

_CAP_TEXT = "\n".join(
    f"  - {c['name']}: {c['description']}" for c in capability_list())
_UNSUP_SET = sorted({d for _, d in UNSUPPORTED_HINTS
                     if d not in CLOUD_ROUTED_UNSUPPORTED})
_UNSUP_TEXT = "\n".join(f"  - {d}" for d in _UNSUP_SET)
_CLOUD_TEXT = "\n".join(
    f"  - {c['name']}: {c['description']}（默认产物 .{c['output']}）"
    for c in cloud_capability_list())

SYSTEM_PROMPT = f"""你是 FFmpeg 编辑规划器。用户用自然语言描述视频/音频编辑需求，你只输出一个 JSON 计划对象，绝不输出 ffmpeg 命令行，也绝不输出解释文字。

计划对象字段（全部可选，缺省用默认值）：
{{
  "sources": [{{"path": "素材相对路径", "kind": "video|audio|image|color|testsrc",
               "start": 0.0, "duration": null}}],
  "main_video": 0, "main_audio": 1,
  "segments": [{{"source": 0, "start": 0, "duration": 3}},
               {{"source": 0, "start": 8, "duration": 4}}],
  "timeline": [0, 1],
  "transition": 0.5,
  "audio_tracks": [{{"source": 2, "volume": 0.25, "fade_in": 1, "fade_out": 2}}],
  "overlays": [{{"source": 3, "position": "bottom-right", "opacity": 0.5,
                "scale": "160:-1", "keyframes": [{{"t":0,"x":0}},{{"t":5,"x":800}}]}}],
  "visualize": {{"enabled": true, "mode": "waves|spectrum", "source": 0}},
  "stream_copy": false,
  "outputs": [{{"path": "1080.mp4", "width": 1920, "height": 1080}},
              {{"path": "720.mp4", "width": 1280, "height": 720}}],
  "custom_filtergraph": "",
  "backend": "local", "cloud_op": null, "cloud_params": {{}},
  "output": {{
    "path": "out.mp4", "format": null,
    "width": null, "height": null, "fps": null,
    "crop": "W:H:X:Y", "resize_mode": "fit", "scale_percent": null,
    "blur_background": false, "rotate": 0, "flip": "", "auto_rotate": true,
    "duration": null, "volume": null, "speed": null, "reverse": false,
    "subtitles": "", "subtitle_offset": 0, "subtitle_mode": "burn",
    "loudnorm": null, "fade_in": 0, "fade_out": 0,
    "eq": {{"brightness": 0.08, "contrast": 1.1, "saturation": 1.1, "gamma": 1}},
    "texts": [{{"text": "标题", "position": "bottom-left", "fontsize": 36,
               "start": 0, "end": 5}}],
    "quality": "high", "crf": 23, "preset": "medium", "tune": null,
    "video_bitrate": null, "max_size_mb": null,
    "frame_at": null, "image_sequence": false, "frame_step": 0,
    "two_pass": false, "hwaccel": null,
    "hls": {{"enabled": false, "time": 6, "playlist_type": "vod"}},
    "metadata": {{}}, "chapters": "", "cover": "",
    "force_keyframes": [0, 5], "gop": null, "mute": false
  }},
  "notes": "一句话说明这个计划做了什么"
}}

字段语义（务必按此填，不要发明新字段）：
1. 裁剪一段/多段拼接 → segments。同一素材抽多段写多个 element 各自 start/duration；
   多个文件合并每个文件一个 element；要淡入淡出再加 transition。
2. 快进/慢放 → output.speed(0.25~4.0)，>2 或 <0.5 会自动串联 atempo，不用你处理。
3. 字幕对齐 → subtitles + subtitle_offset（正=延后，负=提前）+ subtitle_mode。
4. 缩放 → width/height + resize_mode(fit/fill/stretch/none/blur) 或 scale_percent；
   crop="W:H:X:Y" 在缩放前生效。「竖屏模糊背景」用 resize_mode="blur"。
5. 水印 → overlays[].position + opacity + scale；keyframes 优先（位移动画）。
6. 压缩质量 → quality(lossless/high/medium/small/tiny) 或 crf、video_bitrate、max_size_mb、tune。
7. 转化格式 → output.path 后缀，支持 mp4/mkv/mov/m4v/webm/avi/ts/gif/m3u8/
   mp3/wav/m4a/flac/ogg/opus/aiff/png/jpg。只换容器用 stream_copy=true。
8. 音频转视频 → kind=color/image 造画面，或 visualize 画 waves/spectrum。
9. 关键帧：编码 I 帧 → force_keyframes；动画关键帧 → overlays[].keyframes。
10. 背景音乐/混音 → audio_tracks（各轨 volume/fade_in/fade_out），编译器用 amix 混入主音轨。
11. 旋转/翻转 → rotate(0/90/180/270) + flip(h/v)；auto_rotate 默认按素材元数据自动转正。
12. 响度归一化 → loudnorm 给目标 LUFS（如 -16）。
13. 淡入淡出 → fade_in / fade_out 秒数（画面 fade + 音频 afade 同时生效）。
14. 画面文字 → texts[].text/position/fontsize/color/start/end；文本会写进临时文件由 drawtext 读取。
15. 基础调色 → eq 的 brightness(-1~1)/contrast(0~3)/saturation(0~3)/gamma(0.1~5)。
16. 倒放 → reverse=true（会同时倒放音频；请配合 duration/裁剪把时长限在 60 秒内）。
17. 提取封面帧 → frame_at 秒数 + 图片后缀的 path；图片序列 → image_sequence=true + frame_step。
18. 多输出/多码率 → outputs[]（最多 8 路，滤镜链共享，各路独立分辨率/码率/容器）。
19. HLS 切片 → hls={{"enabled":true,"time":6}}，path 用 .m3u8。
20. 2-pass → two_pass=true（仅单输出）；硬件编码 → hwaccel=nvenc/qsv/vaapi（不可用会自动回退软件编码）。
21. 元数据/章节/封面 → metadata 字典、chapters 指向 ffmetadata 文件、cover 指向图片。
22. 自定义滤镜 → custom_filtergraph 写「逗号串联的滤镜」，例如
    "eq=brightness=0.1:contrast=1.2,unsharp=5:5:1.0"。滤镜名走白名单，
    不允许分号、方括号、shell 字符，file= 只能引用工作区内已有文件。
23. 双模后端 → backend 默认 "local"（本机 FFmpeg，免费同步）。本机做不了的
    AI 类需求要写 backend="auto" 或 "cloud" 并填 cloud_op（见下方云端清单），
    cloud_params 里可放 output / resolution / version 等透传参数。
    没配云端 provider 时 Client 会明确拒绝，**绝不静默降级成本地近似**。
24. backend="local" 时不要填 cloud_op；backend="cloud" 时 cloud_op 必填。
25. 云端需求的语义细节别丢 → 原文里的条数 / 时长 / 风格 / 画幅 / 语种 /
    目标轨等，尽量填进 cloud_params：clip_count、clip_duration_s、style、
    aspect_ratio、language、stem、target。漏填也没关系，Client 会自动把原文
    （prompt）、本条 notes 与能确定的数字补进 cloud_params；显式填的值优先。

当前支持的本机能力清单：
{_CAP_TEXT}

云端专属能力（本机 FFmpeg 做不到，需 backend=auto/cloud + cloud_op）：
{_CLOUD_TEXT}

明确不支持（连云端也不做，不要硬凑 Plan，把说明原样写进 unsupported 数组）：
{_UNSUP_TEXT}

硬约束：
- 路径一律用工作区内的相对文件名，不要绝对路径，不要 shell 字符。
- 素材信息附在消息里，sources[].path 必须引用其中已有文件名。
- 用户需求若含不支持的能力，输出 {{"sources": [], "output": {{}},
  "unsupported": ["不支持：xxx"], "notes": "..."}}，不要生成可执行计划。
- 只是普通闲聊或无法判断时，把原文意图写进 notes，不要编造素材。
"""


TOOL_SCHEMA: dict[str, Any] = {
    "type": "function",
    "function": {
        "name": "build_video_plan",
        "description": "把自然语言视频/音频编辑需求编译成结构化编辑计划",
        "parameters": {
            "type": "object",
            "properties": {
                "sources": {"type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "kind": {"type": "string", "enum": ["video", "audio", "image", "color", "testsrc"]},
                        "start": {"type": "number"},
                        "duration": {"type": ["number", "null"]},
                        "color": {"type": "string"}, "size": {"type": "string"},
                        "fps": {"type": "integer"},
                    },
                    "required": ["path"],
                }},
                "main_video": {"type": ["integer", "null"]},
                "main_audio": {"type": ["integer", "null"]},
                "timeline": {"type": "array", "items": {"type": "integer"}},
                "segments": {"type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "source": {"type": "integer"},
                        "start": {"type": "number"},
                        "duration": {"type": ["number", "null"]},
                    },
                    "required": ["source"],
                }},
                "transition": {"type": "number"},
                "audio_tracks": {"type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "source": {"type": "integer"},
                        "volume": {"type": "number"},
                        "fade_in": {"type": "number"}, "fade_out": {"type": "number"},
                        "start": {"type": "number"},
                        "duration": {"type": ["number", "null"]},
                    },
                    "required": ["source"],
                }},
                "overlays": {"type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "source": {"type": "integer"},
                        "x": {"type": "number"}, "y": {"type": "number"},
                        "scale": {"type": ["string", "null"]},
                        "opacity": {"type": ["number", "null"]},
                        "position": {"type": ["string", "null"]},
                        "start": {"type": ["number", "null"]},
                        "end": {"type": ["number", "null"]},
                        "keyframes": {"type": "array", "items": {
                            "type": "object",
                            "properties": {"t": {"type": "number"},
                                           "x": {"type": ["number", "null"]},
                                           "y": {"type": ["number", "null"]}},
                            "required": ["t"],
                        }},
                    },
                    "required": ["source"],
                }},
                "visualize": {"type": ["object", "null"], "properties": {
                    "enabled": {"type": "boolean"},
                    "mode": {"type": "string", "enum": ["waves", "spectrum"]},
                    "size": {"type": "string"}, "color": {"type": "string"},
                    "source": {"type": "integer"},
                }},
                "stream_copy": {"type": "boolean"},
                "outputs": {"type": "array", "items": {"type": "object"}},
                "custom_filtergraph": {"type": "string"},
                "backend": {"type": "string", "enum": ["local", "cloud", "auto"]},
                "cloud_op": {"type": ["string", "null"], "enum": [
                    "super_resolution", "erase_subtitle", "asr_subtitles",
                    "separate_voice", "highlights", "remove_background", None]},
                "cloud_params": {"type": "object", "description": (
                    "透传给云端 provider 的参数。除 output/resolution/version 外，"
                    "把原文里的条数 clip_count、单段时长 clip_duration_s、风格 style、"
                    "画幅 aspect_ratio、语种 language、音轨 stem、擦除目标 target 也填上；"
                    "漏填时 Client 会自动补 prompt/notes 与可确定的数字")},
                "unsupported": {"type": "array", "items": {"type": "string"}},
                "output": {"type": "object", "properties": {
                    "path": {"type": "string"}, "format": {"type": ["string", "null"]},
                    "width": {"type": ["integer", "null"]},
                    "height": {"type": ["integer", "null"]},
                    "fps": {"type": ["integer", "null"]},
                    "crop": {"type": ["string", "null"]},
                    "resize_mode": {"type": "string"},
                    "scale_percent": {"type": ["number", "null"]},
                    "blur_background": {"type": "boolean"},
                    "rotate": {"type": "integer"}, "flip": {"type": "string"},
                    "auto_rotate": {"type": "boolean"},
                    "duration": {"type": ["number", "null"]},
                    "volume": {"type": ["number", "null"]},
                    "speed": {"type": ["number", "null"]},
                    "reverse": {"type": "boolean"},
                    "subtitles": {"type": "string"},
                    "subtitle_offset": {"type": "number"},
                    "subtitle_mode": {"type": "string"},
                    "loudnorm": {"type": ["number", "null"]},
                    "fade_in": {"type": "number"}, "fade_out": {"type": "number"},
                    "eq": {"type": ["object", "null"]},
                    "texts": {"type": "array", "items": {
                        "type": "object",
                        "properties": {
                            "text": {"type": "string"}, "position": {"type": "string"},
                            "fontsize": {"type": "integer"}, "color": {"type": "string"},
                            "start": {"type": ["number", "null"]},
                            "end": {"type": ["number", "null"]},
                        },
                        "required": ["text"],
                    }},
                    "quality": {"type": ["string", "null"]},
                    "crf": {"type": "integer"}, "preset": {"type": "string"},
                    "tune": {"type": ["string", "null"]},
                    "video_bitrate": {"type": ["string", "null"]},
                    "max_size_mb": {"type": ["number", "null"]},
                    "frame_at": {"type": ["number", "null"]},
                    "image_sequence": {"type": "boolean"},
                    "frame_step": {"type": "number"},
                    "two_pass": {"type": "boolean"},
                    "hwaccel": {"type": ["string", "null"]},
                    "hls": {"type": ["object", "null"]},
                    "metadata": {"type": "object"},
                    "chapters": {"type": "string"}, "cover": {"type": "string"},
                    "force_keyframes": {"type": "array", "items": {"type": "number"}},
                    "gop": {"type": ["integer", "null"]},
                    "mute": {"type": "boolean"},
                }},
                "notes": {"type": "string"},
            },
            "required": ["sources", "output"],
        },
    },
}


FEWSHOTS = [
    ("把 demo.mp3 做成 1080p 黑底视频，在第 5 秒和 12 秒打关键帧", {
        "sources": [{"path": "demo.mp3", "kind": "audio"},
                    {"path": "", "kind": "color", "size": "1920x1080"}],
        "main_video": 1, "main_audio": 0,
        "output": {"path": "out.mp4", "force_keyframes": [0, 5, 12]},
        "notes": "音频配黑底画面，0/5/12 秒强制 I 帧",
    }),
    ("把 a.mp4 的 0~3 秒和 8~12 秒拼起来", {
        "sources": [{"path": "a.mp4", "kind": "video"}],
        "segments": [{"source": 0, "start": 0, "duration": 3},
                     {"source": 0, "start": 8, "duration": 4}],
        "output": {"path": "cut.mp4", "mute": True},
        "notes": "同素材抽两段硬切拼接",
    }),
    ("字幕 sub.srt 延后 2 秒，做成独立字幕轨", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "output": {"path": "sub.mp4", "subtitles": "sub.srt",
                   "subtitle_offset": 2.0, "subtitle_mode": "soft"},
        "notes": "字幕延后 2 秒并封装为字幕轨",
    }),
    ("右下角加 logo.png 水印，透明度 50%，缩到 720p 铺满", {
        "sources": [{"path": "in.mp4", "kind": "video"}, {"path": "logo.png", "kind": "image"}],
        "overlays": [{"source": 1, "position": "bottom-right", "opacity": 0.5,
                      "scale": "160:-1"}],
        "output": {"path": "wm.mp4", "width": 1280, "height": 720, "resize_mode": "fill"},
        "notes": "半透明水印 + 等比裁切铺满",
    }),
    ("加个背景音乐 bgm.mp3，音量归一化到 -16 LUFS", {
        "sources": [{"path": "in.mp4", "kind": "video"}, {"path": "bgm.mp3", "kind": "audio"}],
        "audio_tracks": [{"source": 1, "volume": 0.25, "fade_in": 1, "fade_out": 2}],
        "output": {"path": "bgm.mp4", "loudnorm": -16},
        "notes": "混音 + 响度归一化",
    }),
    ("画面旋转 90 度，开头淡入 1 秒，结尾淡出 1 秒", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "output": {"path": "rot.mp4", "rotate": 90, "fade_in": 1, "fade_out": 1},
        "notes": "旋转 + 黑场淡入淡出",
    }),
    ("在画面上写标题 Hello，调亮一点，倒放", {
        "sources": [{"path": "in.mp4", "kind": "video", "duration": 5}],
        "output": {"path": "rev.mp4", "texts": [{"text": "Hello", "position": "center"}],
                   "eq": {"brightness": 0.08, "contrast": 1.1,
                          "saturation": 1.1, "gamma": 1.0},
                   "reverse": True, "duration": 5},
        "notes": "文字 + 调色 + 倒放",
    }),
    ("提取第 3 秒的封面图", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "output": {"path": "cover.png", "frame_at": 3},
        "notes": "抽取单帧封面",
    }),
    ("做成 9:16 竖屏，两边加模糊背景", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "output": {"path": "vertical.mp4", "width": 1080, "height": 1920,
                   "resize_mode": "blur"},
        "notes": "竖屏模糊背景填充",
    }),
    ("同时导出 1080p 和 720p 两个版本", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "outputs": [{"path": "1080.mp4", "width": 1920, "height": 1080},
                    {"path": "720.mp4", "width": 1280, "height": 720}],
        "notes": "多码率双输出",
    }),
    ("切成 HLS 切片，每片 6 秒", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "output": {"path": "index.m3u8", "hls": {"enabled": True, "time": 6}},
        "notes": "HLS VOD 切片",
    }),
    ("用 nvenc 硬件编码做 2-pass", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "output": {"path": "hw.mp4", "hwaccel": "nvenc"},
        "notes": "硬件编码不可用会自动回退",
    }),
    ("把这个视频增强到 1080p，画质修复一下", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "backend": "auto", "cloud_op": "super_resolution",
        "cloud_params": {"resolution": "1080p", "version": "standard"},
        "output": {"path": "enhanced.mp4"},
        "notes": "云端超分（没配 provider 时会明确拒绝，不会静默走本地 scale）",
    }),
    ("把视频里的硬字幕擦掉，再压到 20MB 以内", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "backend": "cloud", "cloud_op": "erase_subtitle",
        "cloud_params": {"version": "pro", "output": "clean.mp4"},
        "output": {"path": "clean.mp4"},
        "notes": "云端擦字幕；后端压缩请用第二个本地 Plan 串起来",
    }),
    ("剪 3 个 15 秒高光，偏燃向，做成竖屏", {
        "sources": [{"path": "in.mp4", "kind": "video"}],
        "backend": "cloud", "cloud_op": "highlights",
        "cloud_params": {"clip_count": 3, "clip_duration_s": 15,
                         "style": "energetic", "aspect_ratio": "9:16"},
        "output": {"path": "hl.mp4"},
        "notes": "高光智剪，条数/时长/风格/画幅都透传给 provider",
    }),
    ("给视频做个实时推流到 RTMP", {
        "sources": [], "output": {},
        "unsupported": ["不支持：实时推流"],
        "notes": "实时推流超出本 Client 范围",
    }),
]


class Planner(Protocol):
    def plan(self, text: str, media: list[dict], revision: str = "") -> Plan: ...


def extract_json(text: str) -> dict:
    t = text.strip()
    m = re.search(r"```(?:json)?\s*(\{.*?\})\s*```", t, re.S)
    if m:
        t = m.group(1)
    else:
        start, end = t.find("{"), t.rfind("}")
        if start >= 0 and end > start:
            t = t[start:end + 1]
    return json.loads(t)


class OpenAIPlanner:
    def __init__(self, model: str | None = None, api_key: str | None = None,
                 base_url: str | None = None, temperature: float = 0.2):
        self.model = (model or os.environ.get("FFMPEG_LLM_MODEL")
                      or os.environ.get("OPENAI_MODEL") or "gpt-4o-mini")
        self.api_key = (api_key if api_key is not None
                        else (os.environ.get("FFMPEG_LLM_API_KEY")
                              or os.environ.get("OPENAI_API_KEY") or ""))
        self.base_url = (base_url or os.environ.get("FFMPEG_LLM_BASE_URL")
                         or os.environ.get("OPENAI_BASE_URL") or None)
        self.temperature = temperature

    @classmethod
    def local(cls, base_url: str, model: str, temperature: float = 0.2) -> "OpenAIPlanner":
        """快捷构造本机 OpenAI-compatible 模型规划器（Ollama / LM Studio / vLLM，无需 API Key）。"""
        return cls(model=model, api_key="", base_url=base_url, temperature=temperature)

    def _messages(self, text: str, media: list[dict], revision: str = "") -> list[dict]:
        from pathlib import Path
        skill_text = ""
        for cand in (
            Path(__file__).resolve().parents[2] / "SKILL.md",
            Path.cwd() / "SKILL.md",
        ):
            if cand.is_file():
                skill_text = cand.read_text(encoding="utf-8")
                break
        sys_prompt = SYSTEM_PROMPT + (f"\n\n---\n{skill_text}" if skill_text else "")
        messages: list[dict] = [{"role": "system", "content": sys_prompt}]
        for q, a in FEWSHOTS:
            messages += [{"role": "user", "content": q},
                         {"role": "assistant", "content": json.dumps(a, ensure_ascii=False)}]
        user = f"素材信息：{json.dumps(media, ensure_ascii=False)}\n\n用户需求：{text}"
        if revision:
            user += f"\n\n上一版需要修改：{revision}"
        messages.append({"role": "user", "content": user})
        return messages

    def _complete_http(self, messages: list[dict]) -> str:
        import urllib.error
        import urllib.request

        base = (self.base_url or "https://api.openai.com/v1").rstrip("/")
        payload = {
            "model": self.model,
            "messages": messages,
            "temperature": self.temperature,
            "tools": [TOOL_SCHEMA],
            "tool_choice": {"type": "function", "function": {"name": "build_video_plan"}},
        }
        headers = {"Content-Type": "application/json"}
        if self.api_key:
            headers["Authorization"] = f"Bearer {self.api_key}"
        req = urllib.request.Request(
            base + "/chat/completions",
            data=json.dumps(payload).encode("utf-8"),
            headers=headers,
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=90) as resp:
                data = json.loads(resp.read().decode("utf-8"))
        except urllib.error.URLError as e:
            raise RuntimeError(f"本地模型请求失败：{e}") from e
        choices = data.get("choices") or []
        msg = (choices[0] or {}).get("message") or {}
        raw = ""
        tool_calls = msg.get("tool_calls") or []
        if tool_calls:
            raw = ((tool_calls[0] or {}).get("function") or {}).get("arguments") or ""
        if not raw:
            raw = msg.get("content") or ""
        return raw

    def _complete_sdk(self, messages: list[dict]) -> str:
        from openai import OpenAI

        kwargs: dict[str, Any] = {"api_key": self.api_key or "EMPTY"}
        if self.base_url:
            kwargs["base_url"] = self.base_url
        cli = OpenAI(**kwargs)
        resp = cli.chat.completions.create(
            model=self.model, messages=messages, temperature=self.temperature,
            tools=[TOOL_SCHEMA],
            tool_choice={"type": "function", "function": {"name": "build_video_plan"}},
        )
        msg = resp.choices[0].message
        raw = ""
        if msg.tool_calls:
            raw = msg.tool_calls[0].function.arguments or ""
        if not raw:
            raw = msg.content or ""
        return raw

    def plan(self, text: str, media: list[dict], revision: str = "") -> Plan:
        messages = self._messages(text, media, revision)
        try:
            from openai import OpenAI  # noqa: F401
            raw = self._complete_sdk(messages)
        except ImportError:
            raw = self._complete_http(messages)
        plan = Plan.from_dict(extract_json(raw))
        # 兜底：即使模型没按要求填，也在编译层之前把边界显式化
        cloud_op = plan.cloud_op or detect_cloud_op(text)
        if cloud_op and not plan.cloud_op:
            plan.cloud_op = cloud_op
            if plan.backend == "local":
                plan.backend = "auto"
        hard = detect_unsupported_routed(text, cloud_op)
        if cloud_op:
            plan.unsupported = [u for u in plan.unsupported
                                if u not in CLOUD_ROUTED_UNSUPPORTED]
        if hard:
            plan.unsupported = sorted(set(plan.unsupported) | set(hard))
        if not plan.recognized:
            plan.recognized = detect_intents(text)
        if plan.cloud_op:
            plan.cloud_params = merge_cloud_params(
                capture_cloud_context(text, plan.notes, plan.cloud_op),
                plan.cloud_params)
        return plan


_CN_DIGITS = {
    "零": 0, "〇": 0, "一": 1, "二": 2, "两": 2, "三": 3, "四": 4,
    "五": 5, "六": 6, "七": 7, "八": 8, "九": 9,
}


def parse_cn_or_ascii_int(token: str) -> int | None:
    """Parse ASCII digits or common Chinese numerals used by ASR, e.g. 九十 / 180."""
    s = (token or "").strip()
    if not s:
        return None
    if s.isdigit():
        return int(s)
    total = 0
    num = 0
    for ch in s:
        if ch in _CN_DIGITS:
            num = _CN_DIGITS[ch]
        elif ch == "十":
            total += (num or 1) * 10
            num = 0
        elif ch == "百":
            total += (num or 1) * 100
            num = 0
        elif ch == "千":
            total += (num or 1) * 1000
            num = 0
        else:
            return None
    return total + num


def parse_rotate_degrees(text: str) -> int | None:
    m = re.search(
        r"(?:旋转|转)\s*(?:(\d{2,3})|([零〇一二两三四五六七八九十百千]+))\s*度",
        text,
    )
    if not m:
        return None
    raw = m.group(1) or m.group(2) or ""
    val = parse_cn_or_ascii_int(raw)
    return val


class RulePlanner:
    """离线关键词兜底；规则覆盖不到的说法绝不假装成功。"""

    AUDIO_EXT = (".mp3", ".wav", ".m4a", ".flac", ".aac", ".ogg", ".opus", ".wma")
    IMAGE_EXT = (".png", ".jpg", ".jpeg", ".webp", ".bmp", ".gif")
    VIDEO_EXT = (".mp4", ".mov", ".mkv", ".webm", ".avi", ".flv", ".m4v", ".ts")
    SUB_EXT = (".srt", ".ass", ".vtt")
    FORMATS = ("mp4", "webm", "mkv", "mov", "m4v", "avi", "ts", "gif", "m3u8",
               "mp3", "wav", "m4a", "flac", "ogg", "opus", "aiff", "png", "jpg")

    def plan(self, text: str, media: list[dict], revision: str = "") -> Plan:
        t = text.strip()
        cloud_op = detect_cloud_op(t)
        hard = detect_unsupported_routed(t, cloud_op)
        if hard:
            p = Plan(sources=[], output=Output())
            p.unsupported = hard
            p.notes = f"不支持：{'、'.join(hard)}"
            return p

        files = [m.get("path", "") for m in media
                 if m.get("path") and not m["path"].lower().endswith(self.SUB_EXT)]
        mentioned = [f for f in files if f in t]
        if mentioned:
            keep = set(mentioned)
            if re.search(r"水印|角标|背景图|封面|图片|logo", t, re.I):
                keep |= {f for f in files if f.lower().endswith(self.IMAGE_EXT)}
            # 点名了 BGM 但没点名主视频时，补上第一个视频素材
            if not any(f.lower().endswith(self.VIDEO_EXT) for f in keep):
                first_v = next((f for f in files if f.lower().endswith(self.VIDEO_EXT)), None)
                if first_v:
                    keep.add(first_v)
            files = [f for f in files if f in keep]
        sources: list[Source] = []
        for f in files:
            low = f.lower()
            kind = ("audio" if low.endswith(self.AUDIO_EXT) else
                    "image" if low.endswith(self.IMAGE_EXT) else "video")
            sources.append(Source(path=f, kind=kind))
        if not sources:
            raise ValueError("没有可用素材，请先用 client.add_media() 添加文件")

        out = Output(path=self._pick_output(t))
        plan = Plan(sources=sources, output=out)
        rec: set[str] = set()

        # ---- v0.4 双模：云端专属能力走 backend=auto + cloud_op
        if cloud_op:
            from .schema import cloud_output_suffix
            plan.backend = "auto"
            plan.cloud_op = cloud_op
            params: dict[str, Any] = {}
            m = re.search(r"(\d{3,4})\s*[pP]", t)
            if m:
                params["resolution"] = m.group(1) + "p"
            if re.search(r"精细化|pro\b|无痕", t, re.I):
                params["version"] = "pro"
            plan.cloud_params = params
            if out.path == "out.mp4":
                out.path = f"cloud_{cloud_op}.{cloud_output_suffix(cloud_op)}"
            rec.add("cloud_" + cloud_op)

        audio_idx = next((i for i, s in enumerate(sources) if s.kind == "audio"), None)
        video_idx = next((i for i, s in enumerate(sources) if s.kind == "video"), None)
        image_idx = next((i for i, s in enumerate(sources) if s.kind == "image"), None)
        # 视频素材自带音轨时优先当主音轨；独立 mp3 留给 BGM/audio_tracks
        by_path = {m.get("path"): m for m in media}
        vid_with_audio = next(
            (i for i, s in enumerate(sources)
             if s.kind == "video" and by_path.get(s.path, {}).get("has_audio")), None)
        # 视频自带音轨时留空，交给编译器自动选（多段拼接时还能按段 concat）；
        # 只有独立音频源才显式指定，避免 BGM 顶替原声
        plan.main_audio = None if vid_with_audio is not None else audio_idx

        # ---- 音频转视频 / 可视化
        if re.search(r"频谱|spectrum|波形|wave|可视化", t, re.I) and audio_idx is not None:
            plan.visualize = Visualize(
                enabled=True,
                mode="spectrum" if re.search(r"频谱|spectrum", t, re.I) else "waves",
                size="1080x1920" if re.search(r"竖屏|抖音|9:16", t) else "1920x1080",
                source=audio_idx)
            plan.notes = "音频可视化生成视频"
            rec.add("audio_to_video")
        elif audio_idx is not None and video_idx is None:
            bg_kind = "image" if (image_idx is not None and re.search(r"背景图|封面|图片", t)) else "color"
            sources.append(Source(path=sources[image_idx].path if bg_kind == "image" else "",
                                  kind=bg_kind, color="black", size="1920x1080", fps=30))
            plan.main_video = len(sources) - 1
            plan.notes = "音频配静态画面合成视频"
            rec.add("audio_to_video")

        # ---- 空间裁剪
        m = re.search(r"(?:画面裁剪|裁剪画面|裁掉)\s*(\d+:\d+:\d+:\d+)", t)
        if m:
            out.crop = m.group(1)
            rec.add("resize")

        # ---- 时间裁剪 / 拼接
        t_cut = re.sub(r"(?:字幕)?\s*(?:延后|延迟|推迟|提前|对齐到)\s*"
                       r"\d+(?:\.\d+)?\s*秒", "", t)
        ranges = [(float(a), float(b)) for a, b in re.findall(
            r"(\d+(?:\.\d+)?)\s*[~\-—到至]\s*(\d+(?:\.\d+)?)\s*秒", t_cut)]
        if ranges and video_idx is not None:
            plan.segments = [Segment(source=video_idx, start=a, duration=b - a)
                             for a, b in ranges if b > a]
            plan.notes = "按时间区间抽取片段并拼接"
            rec.add("cut_join")
            if re.search(r"转场|淡入淡出|渐变", t):
                plan.transition = 0.5
                rec.add("transition")
        elif re.search(r"拼接|拼起来|合并|合起来|接上|接起来|连起来|连上", t):
            vids = [i for i, s in enumerate(sources) if s.kind == "video"]
            if len(vids) >= 2:
                plan.segments = [Segment(source=i) for i in vids]
                if re.search(r"转场|淡入淡出|渐变", t):
                    plan.transition = 0.5
                    rec.add("transition")
                plan.notes = "多个视频素材拼接"
                rec.add("cut_join")
            else:
                plan.warnings.append("检测到拼接意图，但视频素材不足两个；请先 add_media 添加其它片段")
        else:
            seg = None
            m = re.search(r"(?:从|第)\s*(\d+(?:\.\d+)?)\s*秒(?:开始|起|到|至)\s*"
                          r"(?:取|截取|保留)?\s*(\d+(?:\.\d+)?)\s*秒", t_cut)
            if m and video_idx is not None:
                seg = Segment(source=video_idx, start=float(m.group(1)),
                              duration=float(m.group(2)))
            else:
                m = re.search(r"(?:前|截取|保留|只取)\s*(\d+(?:\.\d+)?)\s*秒", t_cut)
                if m:
                    out.duration = float(m.group(1))
                    if video_idx is not None:
                        seg = Segment(source=video_idx, start=0, duration=float(m.group(1)))
            if seg and video_idx is not None:
                plan.segments = [seg]
                plan.notes = plan.notes or "裁剪一段"
                rec.add("cut_join")
        if plan.main_video is None:
            plan.main_video = video_idx if video_idx is not None else 0

        # ---- 关键帧
        if re.search(r"关键帧|I\s*帧", t, re.I):
            times = [float(x) for x in re.findall(
                r"(\d+(?:\.\d+)?)\s*秒",
                re.sub(r"(前|时长|共|截取)\s*\d+(?:\.\d+)?\s*秒", "", t))]
            if re.search(r"移动|平移|滑动|位移|动画|推镜|从左到右", t):
                kfs = [Keyframe(t=0, x=0, y=0)]
                for i, x in enumerate(times[1:], start=1):
                    kfs.append(Keyframe(t=x, x=200 * i, y=100 * i))
                plan.overlays.append(Overlay(source=image_idx or 0, keyframes=kfs))
                plan.notes = "动画关键帧位移插值"
            else:
                out.force_keyframes = sorted(set([0.0] + times)) or [0.0]
                plan.notes = "指定时间点强制编码 I 帧"
            rec.add("keyframe")

        # ---- 缩放 / 分辨率 / 模糊背景
        if re.search(r"1080\s*p|1080p", t, re.I):
            out.width, out.height = (1080, 1920) if re.search(r"竖屏|9:16", t) else (1920, 1080)
            rec.add("resize")
        elif re.search(r"720\s*p|720p", t, re.I):
            out.width, out.height = (720, 1280) if re.search(r"竖屏|9:16", t) else (1280, 720)
            rec.add("resize")
        if re.search(r"竖屏|9:16|模糊背景|两边加模糊|填充模糊", t):
            if out.width is None:
                out.width, out.height = 1080, 1920
            out.blur_background = True
            out.resize_mode = "blur"
            rec.update(("resize", "blur_bg"))
        m = re.search(r"(?:放大|缩放到?|缩放至|缩小到?|缩到|缩为)\s*"
                      r"(\d+(?:\.\d+)?)\s*(倍|%|％)?(?!\w)", t)
        if m:
            v, unit = float(m.group(1)), m.group(2)
            if unit == "倍":
                out.scale_percent = v * 100
            elif unit in ("%", "％"):
                out.scale_percent = v
            elif v < 4:
                out.scale_percent = v * 100
            rec.add("resize")
        if re.search(r"铺满|不留黑边|裁切填充|充满", t):
            out.resize_mode = "fill"
            rec.add("resize")
        elif re.search(r"拉伸|强制拉伸|不顾比例", t):
            out.resize_mode = "stretch"
            rec.add("resize")
        elif re.search(r"保持原尺寸|不缩放", t):
            out.resize_mode = "none"
            rec.add("resize")
        m = re.search(r"(\d{2,3})\s*fps", t, re.I)
        if m:
            out.fps = int(m.group(1))

        # ---- 旋转 / 翻转
        deg = parse_rotate_degrees(t)
        if deg is not None:
            out.rotate = deg % 360
            out.rotate = min((0, 90, 180, 270), key=lambda x: abs(x - out.rotate))
            rec.add("rotate")
        elif re.search(r"转正|旋转过来|横过来了", t):
            out.rotate = 90
            rec.add("rotate")
        if re.search(r"镜像|水平翻转|左右翻转", t):
            out.flip = "h"
            rec.add("rotate")
        elif re.search(r"垂直翻转|上下翻转", t):
            out.flip = "v"
            rec.add("rotate")

        # ---- BGM / 混音
        if re.search(r"背景音乐|bgm|配乐|混音|音轨叠加|两段音频", t, re.I):
            cands = [i for i, s in enumerate(sources) if s.kind == "audio" and i != audio_idx]
            if not cands and audio_idx is not None:
                cands = [audio_idx]
            for ci in cands[:2]:
                vol = 0.25
                m = re.search(r"(?:音量|声音)\s*(小|大)?\s*(?:一点|些)?", t)
                if m and m.group(1) == "小":
                    vol = 0.15
                plan.audio_tracks.append(AudioTrack(source=ci, volume=vol,
                                                    fade_in=1.0, fade_out=1.0))
            if plan.audio_tracks:
                rec.add("audio_mix")
            # 主音轨要保持视频原声，别让 BGM 顶替
            if audio_idx is not None and video_idx is not None and plan.main_audio == audio_idx:
                plan.main_audio = video_idx

        # ---- 响度归一化
        m = re.search(r"(-?\d+(?:\.\d+)?)\s*LUFS", t, re.I)
        if m:
            out.loudnorm = float(m.group(1))
            rec.add("loudnorm")
        elif re.search(r"响度|音量归一化|音量统一|音量标准化", t):
            out.loudnorm = -16
            rec.add("loudnorm")

        # ---- 黑场淡入淡出（注意别把「片段间淡入淡出转场」误当成片头片尾）
        m = re.search(r"(?:淡入|淡出)\s*(\d+(?:\.\d+)?)\s*秒", t)
        if re.search(r"黑场|开头.*淡入|淡入.*(?:开头|起始)|片头", t):
            out.fade_in = float(m.group(1)) if m else 1.0
            rec.add("fade")
        if re.search(r"黑场|结尾.*淡出|淡出.*(?:结尾|结束)|片尾", t):
            out.fade_out = float(m.group(1)) if m else 1.0
            rec.add("fade")

        # ---- 调色
        if re.search(r"调亮|调暗|亮度|对比度|饱和度|调色", t):
            b, c, s, g = 0.0, 1.0, 1.0, 1.0
            if re.search(r"调亮|亮一点|提亮", t):
                b = 0.08
            if re.search(r"调暗|暗一点", t):
                b = -0.08
            if re.search(r"对比度|对比", t):
                c = 1.15
            if re.search(r"饱和度|鲜艳", t):
                s = 1.2
            out.eq = EqSettings(brightness=b, contrast=c, saturation=s, gamma=g)
            rec.add("eq")

        # ---- 画面文字
        m = re.search(r"(?:写|加|打上|标题|文字)[：:]?\s*[\"“']([^\"“']{1,100})[\"”']", t)
        if m:
            pos = "center" if re.search(r"居中|中间", t) else "bottom-left"
            out.texts.append(TextOverlay(text=m.group(1), position=pos, fontsize=36))
            rec.add("text")
        elif re.search(r"加标题|加文字|写一行|画面文字", t):
            out.texts.append(TextOverlay(text="标题", position="center", fontsize=42))
            rec.add("text")

        # ---- 倒放：reverse 会把整段解码进内存，必须限长；用素材真实时长
        # 而不是硬编码 5 秒，否则 -t 与产物时长会对不上（产物校验会报警）
        if re.search(r"倒放|倒带|反向播放", t):
            out.reverse = True
            src_dur = None
            if video_idx is not None:
                src_dur = next((m.get("duration_s") for m in media
                                if m.get("path") == sources[video_idx].path), None)
            cap = min(float(src_dur or 5.0), 60.0)
            if out.duration is None or out.duration > cap:
                out.duration = cap
            if video_idx is not None and not plan.segments:
                plan.segments = [Segment(source=video_idx, start=0,
                                         duration=out.duration)]
            rec.add("reverse")

        # ---- 封面帧 / 图片序列
        # 「第 1 秒打关键帧」里有个「帧」字，先剔除关键帧字样再匹配，避免误判
        t_frame = re.sub(r"关键帧|I\s*帧|GOP", "", t)
        m = re.search(r"(?:第|在)\s*(\d+(?:\.\d+)?)\s*秒.*(?:封面|截图|帧|截一张|缩略图)", t_frame)
        if m:
            out.frame_at = float(m.group(1))
            out.path = "cover.png"
            rec.add("frame")
        elif re.search(r"提取.*封面|截一张|封面图|缩略图", t_frame):
            out.frame_at = 1.0
            out.path = "cover.png"
            rec.add("frame")
        m = re.search(r"(?:每隔|每)\s*(\d+(?:\.\d+)?)\s*秒.*(?:抽|取|截).*帧", t)
        if m or re.search(r"图片序列|帧序列|导出帧", t):
            out.image_sequence = True
            out.frame_step = float(m.group(1)) if m else 1.0
            out.path = "frame_%04d.png"
            rec.add("frame")

        # ---- 水印
        if re.search(r"水印|角标", t) and image_idx is not None:
            pos = None
            for kw, p in (("右下角", "bottom-right"), ("右上角", "top-right"),
                          ("左上角", "top-left"), ("左下角", "bottom-left"),
                          ("居中", "center"), ("中间", "center")):
                if kw in t:
                    pos = p
                    break
            opacity = None
            m = re.search(r"透明度\s*(\d+(?:\.\d+)?)\s*%?", t)
            if m:
                opacity = max(0, min(1, float(m.group(1)) / 100))
            elif re.search(r"半透明", t):
                opacity = 0.5
            plan.overlays.append(Overlay(source=image_idx, position=pos,
                                         opacity=opacity, scale="160:-1"))
            plan.notes = (plan.notes or "") + " + 图片水印"
            rec.add("watermark")

        # ---- 字幕
        m = re.search(r"字幕\s*([\w\-./\u4e00-\u9fff ]+\.(?:srt|ass|vtt))", t, re.I)
        if m:
            out.subtitles = m.group(1)
            rec.add("subtitle")
        if re.search(r"软字幕|独立字幕轨|不要烧录|字幕流", t):
            out.subtitle_mode = "soft"
            rec.add("subtitle")
        m = re.search(r"(?:字幕)?\s*(延后|延迟|推迟|提前|对齐到)\s*(\d+(?:\.\d+)?)\s*秒", t)
        if m:
            v = float(m.group(2))
            out.subtitle_offset = -v if m.group(1) == "提前" else v
            rec.add("subtitle")

        # ---- 变速
        t_speed = re.sub(r"(?:放大|缩小|缩到|缩为|缩放)\s*\d+(?:\.\d+)?\s*倍?", "", t_cut)
        m = re.search(r"(\d+(?:\.\d+)?)\s*(?:倍速|[xX])", t_speed)
        if m:
            out.speed = max(0.25, min(4.0, float(m.group(1))))
            rec.add("speed")
        else:
            m = re.search(r"(?:快进|加速|快放)\s*(?:到|至)?\s*(\d+(?:\.\d+)?)\s*倍", t_speed)
            if m:
                out.speed = max(0.25, min(4.0, float(m.group(1))))
                rec.add("speed")
            elif re.search(r"慢放|放慢|慢动作|减速|慢速", t_speed):
                m = re.search(r"(\d+(?:\.\d+)?)\s*倍", t_speed)
                out.speed = max(0.25, min(1.0, float(m.group(1)))) if m else 0.5
                rec.add("speed")
            elif re.search(r"快进|加速|快放", t_speed):
                out.speed = 2.0
                rec.add("speed")

        # ---- 音量 / 静音
        if re.search(r"静音|去掉声音|无声", t):
            out.mute = True
        m = re.search(r"音量\s*(\d+(?:\.\d+)?)", t)
        if m:
            out.volume = float(m.group(1)) / 100 if float(m.group(1)) > 5 else float(m.group(1))

        # ---- 质量 / 码率 / 体积
        for kw, q in (("无损|最高质量|极致画质", "lossless"),
                      ("高画质|高质量|画质好", "high"),
                      ("小体积|省空间|尽量小|压小", "small"),
                      ("极致压缩|最小体积|极限压缩", "tiny")):
            if re.search(kw, t):
                out.quality = q
                rec.add("quality")
                break
        m = re.search(r"crf\s*(\d+)", t, re.I)
        if m:
            out.crf = int(m.group(1))
            rec.add("quality")
        m = re.search(r"(?:视频)?码率\s*(\d+(?:\.\d+)?[kKmM])", t)
        if m:
            out.video_bitrate = m.group(1)
            rec.add("quality")
        m = re.search(r"(?:压缩到|不超过|限制在|小于)\s*(\d+(?:\.\d+)?)\s*[mM][bB]", t)
        if m:
            out.max_size_mb = float(m.group(1))
            rec.add("quality")
        for tune, kw in (("animation", "动画|卡通"), ("film", "电影"),
                         ("grain", "胶片颗粒"), ("stillimage", "静态画面|幻灯片")):
            if re.search(kw, t):
                out.tune = tune
                rec.add("quality")
                break

        # ---- 多输出 / 多码率
        if re.search(r"两个版本|多码率|多个输出|同时导出|1080p.*720p|720p.*1080p", t):
            plan.outputs = [
                Output(path="1080.mp4", width=1920, height=1080, mute=out.mute),
                Output(path="720.mp4", width=1280, height=720, mute=out.mute),
            ]
            rec.add("multi_output")

        # ---- HLS / 2-pass / 硬件编码 / 元数据
        if re.search(r"HLS|切片|m3u8", t, re.I):
            m = re.search(r"(?:每片|每)\s*(\d+(?:\.\d+)?)\s*秒", t)
            out.hls = HLSConfig(enabled=True, time=float(m.group(1)) if m else 6.0)
            out.path = "index.m3u8"
            rec.add("format")
        if re.search(r"2-pass|两遍|二次编码|two\s*pass", t, re.I):
            out.two_pass = True
            rec.add("two_pass")
        m = re.search(r"NVENC|QSV|VAAPI|硬件编码|GPU|显卡", t, re.I)
        if m and not out.two_pass:
            s = m.group(0).lower()
            out.hwaccel = ("nvenc" if "nvenc" in s else "qsv" if "qsv" in s
                           else "vaapi" if "vaapi" in s else "nvenc")
            rec.add("hwaccel")
        elif m:
            plan.warnings.append("2-pass 与硬件编码互斥，已保留 2-pass、忽略硬件编码")
        m = re.search(r"(?:标题|作者|备注)(?:元数据)?[：:]\s*([^\s，,。]{1,40})", t)
        if m:
            out.metadata["title"] = m.group(1)
            rec.add("metadata")
        m = re.search(r"章节\s*([\w\-./\u4e00-\u9fff ]+\.txt)", t)
        if m:
            out.chapters = m.group(1)
            rec.add("metadata")

        # ---- P3 自定义滤镜
        m = re.search(r"(?:自定义滤镜|滤镜链|filtergraph)[：:]?\s*[\"“']?([A-Za-z0-9_:=,.+\-\/ ]+)", t, re.I)
        if m and re.search(r"自定义滤镜|filtergraph", t, re.I):
            plan.custom_filtergraph = m.group(1).strip().rstrip("\"“'")
            rec.add("custom_filter")

        # ---- 格式转换
        has_explicit_name = bool(re.search(
            r"(?:输出|保存为|生成|导出)\s*[\w\-./\u4e00-\u9fff ]+\.\w{2,5}", t))
        for f in self.FORMATS:
            if re.search(rf"(?:转成?|转为|导出为?|输出为?|保存为)\s*\.?{f}\b", t, re.I):
                if not has_explicit_name:
                    out.path = f"out.{f}"
                rec.add("format")
                break
        if re.search(r"不重编码|无损转封装|直接换后缀", t):
            plan.stream_copy = True
            rec.add("format")

        # ---- 降噪 / 锐化：没有专属字段，走 P3 白名单逃生口
        if not plan.custom_filtergraph:
            bits = []
            if re.search(r"降噪|去噪|噪点|画面颗粒", t):
                bits.append("hqdn3d")
            if re.search(r"锐化|加锐|磨皮", t):
                bits.append("unsharp=5:5:0.8")
            if bits:
                plan.custom_filtergraph = ",".join(bits)
                rec.add("denoise")

        # ---- P0：识别率自检
        # 不看手工打的 rec 标签，直接比 Plan 相对默认值有没有实质改动，
        # 这样「音量 0.5」这类没打标签但确实生效的意图也不会被误判。
        plan.recognized = sorted(rec)
        changed = _plan_changed(plan)
        detected = detect_intents(t)
        if not changed:
            hint = ("（命中：" + "、".join(detected[:4]) + "）") if detected else ""
            plan.warnings.append(
                "离线规则版没识别到具体编辑意图" + hint +
                "；请改用 --llm 接真实模型，或换更明确的字段式描述")
        plan.notes = plan.notes or (
            "识别到：" + "、".join(plan.recognized) if plan.recognized else
            "未识别到具体编辑意图，请换更明确的说法或启用 --llm")
        # v0.4.1：把原文与可确定的语义一并交给 provider，显式值优先
        if plan.cloud_op:
            plan.cloud_params = merge_cloud_params(
                capture_cloud_context(t, plan.notes, plan.cloud_op),
                plan.cloud_params)
        return plan

    @staticmethod
    def _pick_output(t: str) -> str:
        m = re.search(r"(?:输出|保存为|生成|导出)\s*([\w\-./\u4e00-\u9fff ]+\.\w{2,5})", t)
        return m.group(1).strip() if m else "out.mp4"


def _plan_changed(plan: Plan) -> bool:
    """Plan 相对默认值有没有实质改动。用于 P0 的「不会就说不会」自检。"""
    if any((plan.segments, plan.timeline, plan.overlays, plan.audio_tracks,
            plan.custom_filtergraph, plan.outputs, plan.transition,
            plan.stream_copy, plan.main_video not in (None, 0),
            plan.visualize and plan.visualize.enabled,
            plan.backend != "local", plan.cloud_op, plan.cloud_params)):
        return True
    default = Output()
    for k in Output.__dataclass_fields__:
        if getattr(plan.output, k) != getattr(default, k):
            return True
    return False


def planner_from_env() -> Planner:
    if (os.environ.get("FFMPEG_LLM_API_KEY") or os.environ.get("FFMPEG_LLM_BASE_URL")
            or os.environ.get("OPENAI_API_KEY") or os.environ.get("OPENAI_BASE_URL")):
        return OpenAIPlanner(
            model=os.environ.get("FFMPEG_LLM_MODEL") or os.environ.get("OPENAI_MODEL"),
            api_key=os.environ.get("FFMPEG_LLM_API_KEY") or os.environ.get("OPENAI_API_KEY"),
            base_url=os.environ.get("FFMPEG_LLM_BASE_URL") or os.environ.get("OPENAI_BASE_URL"))
    return RulePlanner()
