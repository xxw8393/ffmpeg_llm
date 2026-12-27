"""零依赖 SRT 字幕解析、生成与本地模型自动翻译。

使用纯标准库 urllib.request 调用任意 OpenAI-compatible 端点
（Ollama / oMLX / LM Studio / vLLM），无需安装 openai SDK。
"""
from __future__ import annotations

import json
import re
import urllib.request
from dataclasses import dataclass
from pathlib import Path


@dataclass
class SrtCue:
    index: int
    start: str
    end: str
    text: str


_TIME_RE = re.compile(r"^(\d{2}:\d{2}:\d{2}[,\.]\d{3})\s*-->\s*(\d{2}:\d{2}:\d{2}[,\.]\d{3})")


def parse_srt(content: str) -> list[SrtCue]:
    """解析 SRT 字幕文本，严格保留序号与时间轴。"""
    cues: list[SrtCue] = []
    blocks = re.split(r"\r?\n\r?\n+", content.strip())
    for block in blocks:
        lines = [ln.rstrip("\r") for ln in block.splitlines()]
        if len(lines) < 2:
            continue
        pos = 0
        idx = len(cues) + 1
        if lines[0].strip().isdigit():
            idx = int(lines[0].strip())
            pos = 1
        if pos >= len(lines):
            continue
        m = _TIME_RE.match(lines[pos].strip())
        if not m:
            continue
        text = "\n".join(lines[pos + 1:]).strip()
        cues.append(SrtCue(index=idx, start=m.group(1), end=m.group(2), text=text))
    return cues


def format_srt(cues: list[SrtCue]) -> str:
    """将 SrtCue 列表序列化回标准 SRT 文本。"""
    parts = [f"{c.index}\n{c.start} --> {c.end}\n{c.text}" for c in cues]
    return "\n\n".join(parts) + ("\n" if parts else "")


def _chat_completion(base_url: str, model: str, system: str, user: str,
                     api_key: str = "", timeout: int = 120) -> str:
    url = base_url.rstrip("/") + "/chat/completions"
    payload = {
        "model": model,
        "temperature": 0.2,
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
    return str(data["choices"][0]["message"]["content"]).strip()


def translate_srt(srt_text: str, target_lang: str, base_url: str, model: str,
                  api_key: str = "", batch_size: int = 20, timeout: int = 120) -> str:
    """使用本地 OpenAI-compatible 模型逐批翻译 SRT 字幕，保留原时间轴。"""
    cues = parse_srt(srt_text)
    if not cues:
        return srt_text

    system = (
        f"你是专业字幕翻译器。把输入的 JSON 字符串数组逐条翻译成「{target_lang}」，"
        "严格返回一个等长的 JSON 字符串数组，不要输出任何额外解释或 markdown 代码块。"
    )
    translated: list[SrtCue] = []
    for i in range(0, len(cues), max(1, batch_size)):
        batch = cues[i:i + max(1, batch_size)]
        raw = _chat_completion(
            base_url=base_url,
            model=model,
            system=system,
            user=json.dumps([c.text for c in batch], ensure_ascii=False),
            api_key=api_key,
            timeout=timeout,
        )
        # 兼容模型偶尔包裹 ```json ... ```
        cleaned = re.sub(r"^```(?:json)?\s*|\s*```$", "", raw.strip(), flags=re.I)
        try:
            items = json.loads(cleaned)
            if not isinstance(items, list) or len(items) != len(batch):
                items = [c.text for c in batch]
        except Exception:
            items = [c.text for c in batch]
        for cue, new_text in zip(batch, items):
            translated.append(SrtCue(
                index=cue.index, start=cue.start, end=cue.end, text=str(new_text).strip()
            ))
    return format_srt(translated)


def translate_srt_file(src: str | Path, dst: str | Path, target_lang: str,
                       base_url: str, model: str, api_key: str = "",
                       batch_size: int = 20, timeout: int = 120) -> Path:
    """读取 SRT 文件，用本地模型翻译后写入目标文件。"""
    content = Path(src).read_text(encoding="utf-8")
    out_text = translate_srt(
        content, target_lang=target_lang, base_url=base_url,
        model=model, api_key=api_key, batch_size=batch_size, timeout=timeout,
    )
    out_path = Path(dst)
    out_path.write_text(out_text, encoding="utf-8")
    return out_path


def format_bilingual_srt(src_srt: str, translated_srt: str) -> str:
    """将原文 SRT 与译文 SRT 按序号/顺序合并为双语 SRT（原文在上、译文在下）。"""
    src_cues = parse_srt(src_srt)
    dst_cues = parse_srt(translated_srt)
    merged: list[SrtCue] = []
    for i, sc in enumerate(src_cues):
        dt = dst_cues[i].text if i < len(dst_cues) else ""
        text = f"{sc.text}\n{dt}".strip() if dt and dt != sc.text else sc.text
        merged.append(SrtCue(index=sc.index, start=sc.start, end=sc.end, text=text))
    return format_srt(merged)


def wrap_subtitle_text(text: str, max_chars: int = 16) -> str:
    """借鉴 VideoLingo：按字符数自动折行，避免手机竖屏字幕挤成一团。"""
    if max_chars <= 0:
        return text
    lines: list[str] = []
    for raw_line in text.splitlines():
        if len(raw_line) <= max_chars:
            lines.append(raw_line)
        else:
            for i in range(0, len(raw_line), max_chars):
                lines.append(raw_line[i:i + max_chars])
    return "\n".join(lines)


def to_vtt(cues: list[SrtCue]) -> str:
    """导出 WebVTT (.vtt) 字幕格式。"""
    out = ["WEBVTT", ""]
    for c in cues:
        out.append(f"{c.start.replace(',', '.')} --> {c.end.replace(',', '.')}")
        out.append(c.text)
        out.append("")
    return "\n".join(out)


def _srt_time_to_ass(ts: str) -> str:
    norm = ts.replace(",", ".")
    h, m, s_ms = norm.split(":")
    s, _, ms = s_ms.partition(".")
    cs = (ms + "00")[:2]
    return f"{int(h)}:{m}:{s}.{cs}"


def to_ass(cues: list[SrtCue], title: str = "ffmpeg_client",
           font_name: str = "Microsoft YaHei", font_size: int = 48) -> str:
    """导出带描边/阴影样式预设的 ASS (.ass) 字幕格式。"""
    lines = [
        "[Script Info]",
        f"Title: {title}",
        "ScriptType: v4.00+",
        "PlayResX: 1080",
        "PlayResY: 1920",
        "",
        "[V4+ Styles]",
        "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
        f"Style: Default,{font_name},{font_size},&H00FFFFFF,&H0000FFFF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,3,1,2,40,40,80,1",
        "",
        "[Events]",
        "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text",
    ]
    for c in cues:
        text = c.text.replace("\n", r"\N")
        lines.append(f"Dialogue: 0,{_srt_time_to_ass(c.start)},{_srt_time_to_ass(c.end)},Default,,0,0,0,,{text}")
    return "\n".join(lines) + "\n"


