"""Plan -> FFmpeg argv 的编译器，也是整个 Client 的安全边界。

四条硬规则：
1. 只生成 argv 列表，绝不拼 shell 字符串，执行时 shell=False；
2. 所有用户给的路径限制在 workspace 内，滤镜参数里的路径做转义；
3. 滤镜名与表达式标识符走白名单，LLM 无法注入任意命令；
4. custom_filtergraph 是唯一允许 LLM 写滤镜的口子，仍须逐段过白名单。
"""
from __future__ import annotations

import glob
import re
from dataclasses import dataclass, field
from pathlib import Path

from .runner import MediaInfo, available_encoders, ffmpeg_bin, hw_encoder_usable
from .schema import (Plan, Output, TextOverlay, validate, QUALITY_PRESETS,
                     EQ_PRESETS, POSITIONS)

# 容器 -> (默认视频编码器, 默认音频编码器, 是否含视频)
CONTAINER_DEFAULTS: dict[str, tuple[str, str, bool]] = {
    "mp4":  ("libx264",    "aac",        True),
    "mkv":  ("libx264",    "aac",        True),
    "mov":  ("libx264",    "aac",        True),
    "m4v":  ("libx264",    "aac",        True),
    "webm": ("libvpx-vp9", "libopus",   True),
    "avi":  ("mpeg4",      "libmp3lame", True),
    "ts":   ("libx264",    "aac",        True),
    "m3u8": ("libx264",    "aac",        True),
    "gif":  ("gif",        "",           True),
    "png":  ("png",        "",           True),
    "jpg":  ("mjpeg",      "",           True),
    "jpeg": ("mjpeg",      "",           True),
    "mp3":  ("",           "libmp3lame", False),
    "wav":  ("",           "pcm_s16le",  False),
    "m4a":  ("",           "aac",        False),
    "flac": ("",           "flac",       False),
    "ogg":  ("",           "libvorbis",  False),
    "opus": ("",           "libopus",    False),
    "aiff": ("",           "pcm_s16le",  False),
}
IMAGE_FORMATS = ("png", "jpg", "jpeg")
VIDEO_ONLY_FORMATS = ("mp4", "mkv", "mov", "m4v", "webm", "avi", "ts", "m3u8")

QUALITY_CRF = {"lossless": 0, "high": 18, "medium": 23, "small": 28, "tiny": 32}
SOFT_SUB_CODEC = {"mp4": "mov_text", "mov": "mov_text", "m4v": "mov_text",
                  "mkv": "srt", "webm": "webvtt"}
HW_ENCODER = {
    "nvenc": "h264_nvenc", "qsv": "h264_qsv", "vaapi": "h264_vaapi",
    "videotoolbox": "h264_videotoolbox", "amf": "h264_amf",
}
EQ_PRESET_VALUES = {
    "bright":    (0.08, 1.10, 1.10, 1.00),
    "vivid":     (0.02, 1.18, 1.35, 1.00),
    "cinematic": (-0.03, 1.15, 0.88, 1.05),
    "soft":      (0.03, 0.92, 0.95, 1.00),
    "none":      (0.00, 1.00, 1.00, 1.00),
}

# P3 逃生口白名单：允许 LLM 线性拼接这些滤镜，但不能改图结构、不能造标签
FILTER_WHITELIST = frozenset("""
eq curves colorbalance colorchannelmixer hue saturation lutyuv lut rgbtestsrc
hflip vflip transpose rotate crop scale pad setsar format fps setpts trim
gblur boxblur avgblur unsharp smartblur nlmeans hqdn3d denoise-vaapi
delogo drawbox drawgrid drawtext overlay blend chromakey colorkey
fade afade volume loudnorm acompressor aequalizer highpass lowpass
reverse areverse rotate zoompan vignette negate edgedetect sobel
sharpen noise grayscale geq lut3d colorlevels colortemperature
subtitles ass showwaves showspectrum waveform aformat aresample
tblend framestep shuffleframes setfield separatefields weave
curves colorcontrast colorcorrect colorspace tonemap zscale
""".split())

# 表达式里允许出现的标识符
_ALLOWED_IDS = {
    "t", "n", "w", "h", "W", "H", "iw", "ih", "on", "time", "PI", "E",
    "main_w", "main_h", "overlay_w", "overlay_h",
    "if", "lt", "lte", "gt", "gte", "eq", "between",
    "min", "max", "abs", "sin", "cos", "tan", "pow", "sqrt",
    "floor", "ceil", "clip", "random", "trunc",
}
_ALLOWED_SYMBOLS = set("0123456789 +-*/()<>=?:,.\t\n")
_IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# % 只用于编译器自己生成的图片序列 / HLS 切片模板，不是 shell 元字符
_PATH_RE = re.compile(r"^[\w\-./\u4e00-\u9fff %]+$")
_COLOR_RE = re.compile(r"^[A-Za-z0-9#]+$")
_SCALE_RE = re.compile(r"^\d+(:-1|:\d+)$|^\d+x\d+$")
# 滤镜参数允许的字符集：刻意不含 ; [ ] $ ` | & > < 换行
_FILTER_ARG_CHARS = re.compile(r"^[A-Za-z0-9_:=.,+\-/'@#%() *]+$")


@dataclass
class CompileResult:
    argv: list[str]                                  # 第一条命令（兼容旧接口）
    commands: list[list[str]] = field(default_factory=list)
    filtergraph: str = ""
    output_path: str = ""                            # 第一个产物（兼容旧接口）
    output_paths: list[str] = field(default_factory=list)
    expected: dict = field(default_factory=dict)     # 给 verify_output 用
    warnings: list[str] = field(default_factory=list)
    unsupported: list[str] = field(default_factory=list)

    def __post_init__(self):
        if not self.commands:
            self.commands = [self.argv]
        if not self.output_paths:
            self.output_paths = [self.output_path] if self.output_path else []


# ---------------------------------------------------------------- 安全工具

def _safe_path(root: Path, raw: str) -> Path:
    if not isinstance(raw, str) or not raw.strip():
        raise ValueError("路径为空")
    if not _PATH_RE.match(raw):
        raise ValueError(f"路径含不允许的字符：{raw!r}")
    p = (root / raw).resolve()
    if root != p and root not in p.parents:
        raise ValueError(f"路径越出工作区：{raw!r}")
    return p


def _escape_filter_path(p: Path) -> str:
    s = str(p)
    for ch, rep in (("\\", "\\\\"), (":", "\\:"), ("'", "\\'"),
                    (",", "\\,"), ("[", "\\["), ("]", "\\]")):
        s = s.replace(ch, rep)
    return "'" + s + "'"


def _check_expr(expr: str) -> str:
    ids = _IDENT_RE.findall(expr)
    bad = sorted({i for i in ids if i not in _ALLOWED_IDS})
    if bad:
        raise ValueError(f"表达式含不允许的标识符：{bad}")
    rest = set(_IDENT_RE.sub("", expr))
    if not rest <= _ALLOWED_SYMBOLS:
        raise ValueError(f"表达式含不允许的符号：{sorted(rest - _ALLOWED_SYMBOLS)}")
    return expr


def check_custom_filtergraph(graph: str, root: Path) -> str:
    """P3 逃生口：校验一串线性滤镜，允许 file= 引用工作区内文件。

    只允许 `,` 串联，禁止 `;`（不能另起链）、`[`/`]`（不能自造标签、
    不能劫持已有标签），滤镜名与参数字符集都走白名单。
    """
    if not graph or not graph.strip():
        return ""
    g = graph.strip()
    if any(c in g for c in ";[]$`|&<>\n\r\\"):
        raise ValueError("custom_filtergraph 不允许 ; [ ] $ ` | & < > 和反斜杠")
    parts = []
    for seg in g.split(","):
        seg = seg.strip()
        if not seg:
            continue
        name = seg.split("=", 1)[0].strip()
        if name not in FILTER_WHITELIST:
            raise ValueError(f"滤镜 {name!r} 不在白名单内")
        if "=" in seg:
            arg = seg.split("=", 1)[1]
            # file= / filename= 这类参数把相对路径换成工作区内绝对路径
            m = re.search(r"\b(file|filename|fontfile)=([^:]+)", arg)
            if m and not m.group(2).startswith("/"):
                p = _safe_path(root, m.group(2))
                if not p.is_file():
                    raise ValueError(f"滤镜引用文件不存在：{m.group(2)}")
                arg = arg.replace(m.group(0),
                                  f"{m.group(1)}={_escape_filter_path(p)}")
            if not _FILTER_ARG_CHARS.match(arg):
                raise ValueError(f"滤镜 {name} 的参数含不允许的字符")
            seg = f"{name}={arg}"
        parts.append(seg)
    if not parts:
        raise ValueError("custom_filtergraph 为空")
    if len(parts) > 24:
        raise ValueError("custom_filtergraph 滤镜数超过 24 个")
    return ",".join(parts)


def _num(v: float) -> str:
    return f"{float(v):.4f}".rstrip("0").rstrip(".")


def _size(s: str) -> tuple[int, int]:
    w, h = (int(x) for x in s.split("x"))
    return w, h


def _even(v: int) -> int:
    return v - v % 2


# ---------------------------------------------------------------- 能力工具

def _atempo_chain(speed: float) -> list[str]:
    if 0.5 <= speed <= 2.0:
        return [f"atempo={_num(speed)}"]
    parts: list[str] = []
    s = speed
    while s > 2.0:
        parts.append("atempo=2")
        s /= 2.0
    while s < 0.5:
        parts.append("atempo=0.5")
        s *= 2.0
    parts.append(f"atempo={_num(s)}")
    return parts


def _scale_pad(W: int, H: int) -> str:
    return (f"scale={W}:{H}:force_original_aspect_ratio=decrease,"
            f"pad={W}:{H}:(ow-iw)/2:(oh-ih)/2,setsar=1")


def _resize_chain(W: int, H: int, out: Output) -> list[str]:
    """画面裁剪 + 缩放策略。crop 在最前，保证裁的是原始画面。"""
    parts: list[str] = []
    if out.crop:
        w, h, x, y = (int(v) for v in out.crop.split(":"))
        parts.append(f"crop={w}:{h}:{x}:{y}")
    mode = "blur" if (out.blur_background or out.resize_mode == "blur") else out.resize_mode
    if mode == "none":
        parts.append("setsar=1")
        return parts
    if out.scale_percent is not None and out.width is None and out.height is None:
        r = out.scale_percent / 100.0
        parts.append(f"scale=trunc(iw*{_num(r)}/2)*2:trunc(ih*{_num(r)}/2)*2,setsar=1")
        return parts
    W2, H2 = _even(W), _even(H)
    if mode in ("fit", "blur"):
        # blur 模式的前半段先做等比适配，后面由 _blur_background_chains 接管
        parts.append(_scale_pad(W2, H2))
    elif mode == "fill":
        parts.append(f"scale={W2}:{H2}:force_original_aspect_ratio=increase,"
                     f"crop={W2}:{H2},setsar=1")
    elif mode == "stretch":
        parts.append(f"scale={W2}:{H2},setsar=1")
    return parts


def _blur_background_chain(label_in: str, label_out: str, W: int, H: int) -> str:
    """竖屏模糊背景：原画面放大铺满 + 高斯模糊，再把等比版居中叠回去。

    split 出来的两路都从同一帧来，所以不需要额外输入。
    """
    W2, H2 = _even(W), _even(H)
    return (
        f"{label_in}split=2[bg0][fg0];"
        f"[bg0]scale={W2}:{H2}:force_original_aspect_ratio=increase,"
        f"crop={W2}:{H2},gblur=sigma=20,setsar=1[bg1];"
        f"[fg0]scale={W2}:{H2}:force_original_aspect_ratio=decrease,setsar=1[fg1];"
        f"[bg1][fg1]overlay=(W-w)/2:(H-h)/2{label_out}"
    )


_POSITION_EXPR = {
    "top-left":     ("10", "10"),
    "top-right":    ("W-w-10", "10"),
    "bottom-left":  ("10", "H-h-10"),
    "bottom-right": ("W-w-10", "H-h-10"),
    "center":       ("(W-w)/2", "(H-h)/2"),
}
_TEXT_POSITION_EXPR = {
    "top-left":     ("20", "20"),
    "top-right":    ("w-tw-20", "20"),
    "bottom-left":  ("20", "h-th-20"),
    "bottom-right": ("w-tw-20", "h-th-20"),
    "center":       ("(w-tw)/2", "(h-th)/2"),
}


def _position_xy(position: str) -> tuple[str, str]:
    x, y = _POSITION_EXPR[position]
    _check_expr(x)
    _check_expr(y)
    return x, y


def _find_font() -> str:
    """挑一个能渲染中文的字体；编译器自己选，不经过用户路径。"""
    pats = ["/usr/share/fonts/**/*wqy*", "/usr/share/fonts/**/*WenQuanYi*",
            "/usr/share/fonts/**/*NotoSansCJK*", "/usr/share/fonts/**/*DroidSansFallback*",
            "/usr/share/fonts/**/DejaVuSans.ttf"]
    for pat in pats:
        hit = [p for p in glob.glob(pat, recursive=True)
               if p.lower().endswith((".ttf", ".ttc", ".otf"))]
        if hit:
            return hit[0]
    return ""


def _text_filter(tx: TextOverlay, root: Path, idx: int) -> str:
    """drawtext 用 textfile= 读文件，避免把用户输入拼进滤镜表达式。"""
    txt = root / f"_text_{idx}.txt"
    txt.write_text(tx.text, encoding="utf-8")
    font = ""
    if tx.fontfile:
        font = str(_safe_path(root, tx.fontfile))
    else:
        font = _find_font()
    x, y = _TEXT_POSITION_EXPR[tx.position]
    if tx.x is not None:
        x = _num(tx.x)
    if tx.y is not None:
        y = _num(tx.y)
    parts = [f"drawtext=textfile={_escape_filter_path(txt)}",
             f"x='{x}'", f"y='{y}'",
             f"fontsize={int(tx.fontsize)}", f"fontcolor={tx.color}"]
    if font:
        parts.append(f"fontfile={_escape_filter_path(Path(font))}")
    if tx.box:
        parts += ["box=1", f"boxcolor={tx.box_color}", "boxborderw=8"]
    if tx.start is not None or tx.end is not None:
        a = _num(tx.start if tx.start is not None else 0)
        b = _num(tx.end if tx.end is not None else 999999)
        parts.append(f"enable='between(t,{a},{b})'")
    return ":".join(parts)


def _rotation_filters(out: Output, media: dict[int, MediaInfo],
                      main_idx: int | None, warnings: list[str]) -> list[str]:
    deg = out.rotate
    if out.auto_rotate and main_idx is not None and main_idx in media:
        r = media[main_idx].rotation
        if r and not deg:
            deg = int((360 - r) % 360)
            warnings.append(f"检测到素材带 rotation={r:.0f}° 元数据，已自动转正")
    parts = []
    if deg == 90:
        parts.append("transpose=1")
    elif deg == 180:
        parts += ["transpose=1", "transpose=1"]
    elif deg == 270:
        parts.append("transpose=2")
    if out.flip == "h":
        parts.append("hflip")
    elif out.flip == "v":
        parts.append("vflip")
    return parts


def _eq_filter(out: Output) -> str:
    if not out.eq:
        return ""
    e = out.eq
    return (f"eq=brightness={_num(e.brightness)}:contrast={_num(e.contrast)}:"
            f"saturation={_num(e.saturation)}:gamma={_num(e.gamma)}")


def _video_fade_filters(out: Output, final_t: float) -> list[str]:
    parts = []
    if out.fade_in > 0:
        parts.append(f"fade=t=in:st=0:d={_num(out.fade_in)}:color=black")
    if out.fade_out > 0:
        st = max(0.0, final_t - out.fade_out)
        parts.append(f"fade=t=out:st={_num(st)}:d={_num(out.fade_out)}:color=black")
    return parts


def _audio_fade_filters(out: Output, final_t: float) -> list[str]:
    parts = []
    if out.fade_in > 0:
        parts.append(f"afade=t=in:st=0:d={_num(out.fade_in)}")
    if out.fade_out > 0:
        st = max(0.0, final_t - out.fade_out)
        parts.append(f"afade=t=out:st={_num(st)}:d={_num(out.fade_out)}")
    return parts


def _ts_shift(ts: str, offset: float) -> str:
    neg = ts.startswith("-")
    body = ts.lstrip("-")
    sep = "," if "," in body else "."
    bits = body.replace(",", ".").split(":")
    if len(bits) != 3:
        return ts
    try:
        h, m, rest = int(bits[0]), int(bits[1]), float(bits[2])
    except ValueError:
        return ts
    total = max(0.0, h * 3600 + m * 60 + rest + (offset if not neg else -offset))
    hh, rem = divmod(total, 3600)
    mm, ss = divmod(rem, 60)
    frac = ss - int(ss)
    if sep == ",":
        return f"{int(hh):02d}:{int(mm):02d}:{int(ss):02d},{round(frac * 1000):03d}"
    if len(bits[2].split(".")[-1]) == 2:
        return f"{int(hh)}:{int(mm):02d}:{int(ss):02d}.{round(frac * 100):02d}"
    return f"{int(hh):02d}:{int(mm):02d}:{int(ss):02d}.{round(frac * 1000):03d}"


def shift_subtitle(src: Path, dst: Path, offset: float) -> int:
    text = src.read_text(encoding="utf-8-sig", errors="replace")
    ext = src.suffix.lower()
    count = 0
    if ext == ".ass":
        pat = re.compile(
            r"(Dialogue:\s*[^,]*,)(\d+:\d{2}:\d{2}\.\d{2}),(\d+:\d{2}:\d{2}\.\d{2})")

        def rep(m):
            nonlocal count
            count += 1
            return m.group(1) + _ts_shift(m.group(2), offset) + "," + _ts_shift(m.group(3), offset)

        text = pat.sub(rep, text)
    else:
        pat = re.compile(r"(\d{2}:\d{2}:\d{2}[,.]\d{3})\s*-->\s*(\d{2}:\d{2}:\d{2}[,.]\d{3})")

        def rep(m):
            nonlocal count
            count += 1
            return _ts_shift(m.group(1), offset) + " --> " + _ts_shift(m.group(2), offset)

        text = pat.sub(rep, text)
    dst.write_text(text, encoding="utf-8")
    return count


def resolve_entries(plan: Plan, media: dict[int, MediaInfo]) -> list[tuple[int, float, float | None]]:
    if plan.segments:
        out = []
        for seg in plan.segments:
            d = seg.duration
            if d is None and seg.source in media:
                d = media[seg.source].duration
            out.append((seg.source, seg.start, d))
        return out
    tl = plan.timeline or ([plan.main_video] if plan.main_video is not None else [])
    out = []
    for idx in tl:
        s = plan.sources[idx]
        d = s.duration
        if d is None and idx in media:
            d = media[idx].duration
        out.append((idx, s.start, d))
    return out


def keyframe_expr(keyframes, channel: str, default: float) -> str:
    pts: list[tuple[float, float]] = []
    for k in sorted(keyframes, key=lambda z: z.t):
        v = getattr(k, channel, None)
        if v is None:
            continue
        if pts and abs(k.t - pts[-1][0]) < 1e-6:
            raise ValueError(f"关键帧通道 {channel} 在 t={k.t} 重复")
        pts.append((float(k.t), float(v)))
    for t, v in pts:
        _check_expr(str(v))
    if not pts:
        return _num(default)
    if len(pts) == 1:
        return _num(pts[0][1])
    expr = _num(pts[-1][1])
    for (t0, v0), (t1, v1) in reversed(list(zip(pts, pts[1:]))):
        seg = f"({_num(v0)}+(t-{_num(t0)})*({_num(v1)}-{_num(v0)})/{_num(t1 - t0)})"
        expr = f"if(lt(t,{_num(t1)}),{seg},{expr})"
    expr = f"if(lt(t,{_num(pts[0][0])}),{_num(pts[0][1])},{expr})"
    _check_expr(expr)
    return expr


# ---------------------------------------------------------------- 音频链

def _audio_chain(plan: Plan, out: Output, label: str,
                 audio_entries: list[tuple[int, float, float | None]],
                 single: tuple[int, float, float | None] | None,
                 final_t: float, tracks: list | None = None) -> str:
    """主音轨 + 多段 concat + 附加音轨 amix + 响度 + 淡入淡出 + 倒放。"""
    common: list[str] = []
    if out.volume is not None:
        common.append(f"volume={_num(out.volume)}")
    if out.speed is not None:
        common += _atempo_chain(out.speed)

    def one(idx: int, start: float, dur: float | None, uniform: bool,
            volume: float | None = None, fi: float = 0, fo: float = 0) -> str:
        trim = f"atrim=start={_num(start)}"
        if dur is not None:
            trim += f":duration={_num(dur)}"
        parts = [trim, "asetpts=PTS-STARTPTS"]
        if volume is not None:
            parts.append(f"volume={_num(volume)}")
        if fi:
            parts.append(f"afade=t=in:st=0:d={_num(fi)}")
        if fo:
            parts.append(f"afade=t=out:st={_num(max(0, final_t - fo))}:d={_num(fo)}")
        if uniform:
            parts += ["aresample=48000", "aformat=channel_layouts=stereo"]
        return f"[{idx}:a]" + ",".join(parts)

    tracks = tracks if tracks is not None else plan.audio_tracks
    segs = [single] if single is not None else audio_entries
    if not segs and not tracks:
        raise ValueError("没有可用音轨")
    if not segs and tracks:
        # 视频素材本身没音轨，把第一条附加轨提升为主轨
        tr = tracks[0]
        tracks = tracks[1:]
        segs = [(tr.source, tr.start, tr.duration)]
        if out.volume is None:
            common.insert(0, f"volume={_num(tr.volume)}")
    chains: list[str] = []
    main_label = label

    if len(segs) == 1:
        idx, st, du = segs[0]
        base = one(idx, st, du, False)
    else:
        labs = []
        for j, (idx, st, du) in enumerate(segs):
            lab = f"[a{j}]"
            chains.append(one(idx, st, du, True) + lab)
            labs.append(lab)
        main_label = "[amain]"
        chains.append("".join(labs) + f"concat=n={len(labs)}:v=0:a=1{main_label}")
        base = None

    if tracks:
        if base is not None:
            chains.append(base + "[atrack0]")
            base = None
        else:
            chains.append(main_label + "anull[atrack0]")
        mix_inputs = ["[atrack0]"]
        for j, tr in enumerate(tracks, start=1):
            lab = f"[atrack{j}]"
            du = tr.duration
            if du is None and tr.source < len(plan.sources):
                pass
            chains.append(one(tr.source, tr.start, du, True,
                              volume=tr.volume, fi=tr.fade_in, fo=tr.fade_out) + lab)
            mix_inputs.append(lab)
        n = len(mix_inputs)
        chains.append("".join(mix_inputs) +
                      f"amix=inputs={n}:duration=first:dropout_transition=0[amixed]")
        main_label = "[amixed]"

    tail = list(common)
    if out.reverse:
        tail.append("areverse")
    if out.denoise_model:
        tail.append(f"arnndn=m={_escape_filter_path(out.denoise_model)}")
    if out.voice_enhance:
        tail.append("highpass=f=80")
        if not out.denoise_model:
            tail.append("afftdn=nf=-25")
        tail.append("acompressor=threshold=-18dB:ratio=3:attack=5:release=50")
    elif out.audio_denoise and not out.denoise_model:
        tail.append("afftdn=nf=-25")
    if out.loudnorm is not None:
        tail.append(f"loudnorm=I={_num(out.loudnorm)}:TP=-1.5:LRA=11")
        # loudnorm 固定输出 192kHz fltp，用 aformat 明确目标参数，避免
        # aresample 在 mono/stereo 之间选不出 channel layout
        tail.append("aformat=sample_rates=48000:channel_layouts=stereo")
    tail += _audio_fade_filters(out, final_t)

    if base is not None:
        # base 末尾是滤镜名，追加滤镜要用逗号
        chains.append(base + ("," + ",".join(tail) if tail else "") + label)
    else:
        # main_label 是标签，后面直接跟滤镜名；没有 tail 时用 anull 兜底
        chains.append(main_label + (",".join(tail) if tail else "anull") + label)
    return ";".join(chains)


# ---------------------------------------------------------------- 输出参数组

def _hw_vcodec(vcodec: str, hwaccel: str | None, warnings: list[str]) -> tuple[str, bool]:
    if not hwaccel:
        return vcodec, False
    enc = HW_ENCODER.get(hwaccel, "")
    if (enc and enc in available_encoders() and hw_encoder_usable(enc)):
        return enc, True
    warnings.append(
        f"{hwaccel} 硬件编码器（{enc or '未知'}）注册表存在但设备不可用或编码失败，"
        f"已自动回退软件编码 {vcodec}")
    return vcodec, False


def _output_args(out: Output, fmt: str, vcodec: str, acodec: str,
                 cur_a: str, sub_input_idx: int | None, FPS: int,
                 final_t: float, warnings: list[str], is_last: bool) -> list[str]:
    """生成一个输出文件所需的全部参数（不含输出路径）。"""
    eff_crf = QUALITY_CRF[out.quality] if out.quality else out.crf
    argv: list[str] = []
    hw = out.hwaccel
    enc, is_hw = _hw_vcodec(vcodec, hw, warnings)
    # gif / png / mjpeg 有自己的像素格式，不能硬塞 yuv420p（否则编码器拒绝）
    if fmt not in ("gif", *IMAGE_FORMATS):
        argv += ["-c:v", enc, "-pix_fmt", "yuv420p"]

    if fmt == "gif":
        argv += ["-c:v", "gif", "-an", "-loop", "0"]
        if out.gif_palette:
            argv += ["-vf", "split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=5"]
        else:
            warnings.append("GIF 走单遍量化，未使用 palettegen，颜色质量有限")
    elif fmt in IMAGE_FORMATS:
        argv += ["-c:v", enc]
    elif is_hw:
        # 硬件编码器不吃 libx264 的 crf/preset/tune，统一走码率
        argv += ["-b:v", out.video_bitrate or "5M"]
        warnings.append(f"硬件编码 {enc} 使用固定码率，crf/preset/tune 已忽略")
    elif enc.startswith("libvpx"):
        if out.video_bitrate:
            argv += ["-b:v", out.video_bitrate]
        else:
            argv += ["-b:v", "0", "-crf", str(eff_crf)]
        argv += ["-deadline", "realtime", "-cpu-used", "8"]
    elif enc == "libx264":
        if out.two_pass:
            # libx264 明确禁止 CRF + 2pass，必须给目标码率
            argv += ["-b:v", out.video_bitrate or "2M"]
        elif out.video_bitrate:
            argv += ["-b:v", out.video_bitrate]
        else:
            argv += ["-crf", str(eff_crf)]
        argv += ["-preset", out.preset]
        if out.tune:
            argv += ["-tune", out.tune]
    elif enc == "mpeg4":
        q = max(2, min(31, round(eff_crf * 31 / 51)))
        argv += ["-q:v", str(q)]
    elif enc in ("png", "mjpeg"):
        argv += ["-q:v", "2"]

    if cur_a and fmt != "gif":
        argv += ["-c:a", acodec]
        if acodec in ("aac", "libmp3lame", "libopus", "libvorbis"):
            argv += ["-b:a", "192k"]

    gop = out.gop or FPS * 2
    argv += ["-g", str(int(gop))]
    if out.force_keyframes:
        argv += ["-force_key_frames",
                 ",".join(_num(t) for t in sorted(set(out.force_keyframes)))]
    if out.hls and out.hls.enabled:
        argv += ["-sc_threshold", "0"]   # 避免场景切换打乱切片边界

    argv += ["-t", _num(final_t)]
    if cur_a and sub_input_idx is None:
        argv += ["-shortest"]
    if out.max_size_mb is not None:
        argv += ["-fs", str(int(out.max_size_mb * 1024 * 1024))]
        warnings.append(f"已设 -fs {out.max_size_mb}MB 上限，达到后 FFmpeg 会提前收尾（内容可能被截断）")
    for k, v in (out.metadata or {}).items():
        if re.fullmatch(r"[\w\-./\u4e00-\u9fff :]+", str(v)):
            argv += ["-metadata", f"{k}={v}"]
        else:
            warnings.append(f"元数据 {k} 的值含不允许字符，已跳过")
    if fmt in ("mp4", "mov", "m4v"):
        argv += ["-movflags", "+faststart"]
    return argv


# ---------------------------------------------------------------- 主编译

def compile_plan(
    plan: Plan,
    workspace: str | Path,
    media: dict[int, MediaInfo] | None = None,
) -> CompileResult:
    validate(plan)
    root = Path(workspace).resolve()
    root.mkdir(parents=True, exist_ok=True)
    media = media or {}
    warnings: list[str] = list(plan.warnings)

    resolved: list[Path | None] = []
    for i, s in enumerate(plan.sources):
        if s.kind in ("color", "testsrc"):
            if not _COLOR_RE.match(s.color):
                raise ValueError(f"sources[{i}].color 不合法")
            resolved.append(None)
        else:
            p = _safe_path(root, s.path)
            if not p.is_file():
                raise ValueError(f"素材不存在：{s.path}")
            resolved.append(p)

    outs = plan.outputs or [plan.output]
    out = outs[0]                      # 主输出：所有滤镜链按它构建
    out_path = _safe_path(root, out.path)
    fmt = (out.format or out_path.suffix.lstrip(".") or "mp4").lower()
    if fmt not in CONTAINER_DEFAULTS:
        raise ValueError(f"不支持的输出格式：{fmt}")
    v_def, a_def, want_video = CONTAINER_DEFAULTS[fmt]
    vcodec = out.vcodec or v_def
    acodec = out.acodec or a_def
    if vcodec and not re.fullmatch(r"[A-Za-z0-9_\-]+", vcodec):
        raise ValueError("vcodec 不合法")
    if acodec and not re.fullmatch(r"[A-Za-z0-9_\-]+", acodec):
        raise ValueError("acodec 不合法")

    if len(outs) > 1:
        for j, o in enumerate(outs):
            f2 = (o.format or o.path.rsplit(".", 1)[-1] or "mp4").lower()
            if f2 not in VIDEO_ONLY_FORMATS:
                raise ValueError(f"多输出只支持视频容器，outputs[{j}] 的 {f2} 不行")
        warnings.append(f"多输出 {len(outs)} 路：滤镜链共享，各路独立的分辨率/码率/容器在输出级处理")

    def has_audio(i: int) -> bool:
        if i in media:
            return media[i].has_audio
        return plan.sources[i].kind == "audio"

    def src_duration(i: int) -> float | None:
        s = plan.sources[i]
        return s.duration if s.duration is not None else (
            media[i].duration if i in media else None)

    # ---------------- 快速通道 1：提取单帧封面
    if out.frame_at is not None:
        if fmt not in IMAGE_FORMATS:
            fmt = "png"
            out_path = _safe_path(root, out_path.stem + ".png")
            warnings.append("提取单帧要求图片输出，已把后缀改为 .png")
        vi = plan.main_video
        if vi is None or vi >= len(resolved) or resolved[vi] is None:
            vi = next((i for i, s in enumerate(plan.sources)
                       if s.kind in ("video", "image") and resolved[i] is not None), None)
        if vi is None:
            raise ValueError("提取封面帧需要一个实体视频/图片素材，合成源（color/testsrc）不支持")
        argv = [ffmpeg_bin(), "-hide_banner", "-y",
                "-ss", _num(out.frame_at), "-i", str(resolved[vi]),
                "-frames:v", "1", "-update", "1", "-an",
                "-c:v", CONTAINER_DEFAULTS[fmt][0]]
        if fmt in ("jpg", "jpeg"):
            argv += ["-q:v", "2"]
        argv += [str(out_path)]
        return CompileResult(argv=argv, output_path=str(out_path),
                             warnings=warnings,
                             expected={"width": out.width, "height": out.height})

    # ---------------- 快速通道 2：纯转封装
    if plan.stream_copy:
        if len(plan.sources) != 1 or len(outs) > 1:
            raise ValueError("stream_copy 只支持单个输入和单个输出")
        argv = [ffmpeg_bin(), "-hide_banner", "-y", "-i", str(resolved[0]),
                "-map", "0", "-c", "copy"]
        if not want_video:
            argv.append("-vn")
        for k, v in (out.metadata or {}).items():
            argv += ["-metadata", f"{k}={v}"]
        argv.append(str(out_path))
        return CompileResult(argv=argv, output_path=str(out_path),
                             warnings=warnings + ["stream_copy 不重编码，容器需与源编码兼容"])

    # ---------------- 主视频参数
    main_idx = plan.main_video
    if main_idx is None and plan.timeline:
        main_idx = plan.timeline[0]
    if main_idx is None and plan.segments:
        main_idx = plan.segments[0].source
    if main_idx is None:
        main_idx = next((i for i, s in enumerate(plan.sources)
                         if s.kind in ("video", "image", "color", "testsrc")), None)
    if main_idx is None and not (plan.visualize and plan.visualize.enabled) and want_video:
        raise ValueError("找不到主视频源；请指定 sources / main_video / visualize")

    w0, h0 = _size(plan.sources[main_idx].size) if main_idx is not None else (1920, 1080)
    if main_idx in media and media[main_idx].width:
        w0, h0 = media[main_idx].width, media[main_idx].height
    W, H = out.width or w0, out.height or h0
    FPS = out.fps or (plan.sources[main_idx].fps if main_idx is not None else 30)

    audio_idx = plan.main_audio
    if audio_idx is None:
        # 优先用视频素材自带的原声，其次才是独立音频文件（BGM）
        audio_idx = next((i for i, s in enumerate(plan.sources)
                          if s.kind == "video" and has_audio(i)), None)
        if audio_idx is None:
            audio_idx = next((i for i, s in enumerate(plan.sources)
                              if s.kind == "audio"), None)
        if audio_idx is None:
            audio_idx = next((i for i in range(len(plan.sources))
                              if has_audio(i)), None)

    base_duration = out.duration or (src_duration(audio_idx) if audio_idx is not None else None) or 5.0
    synth_duration = base_duration * max(1.0, 1.0 / (out.speed or 1.0))

    argv: list[str] = [ffmpeg_bin(), "-hide_banner", "-y"]
    for i, s in enumerate(plan.sources):
        if s.kind == "color":
            argv += ["-f", "lavfi", "-t", _num(synth_duration),
                     "-i", f"color=c={s.color}:s={s.size}:r={s.fps}"]
        elif s.kind == "testsrc":
            argv += ["-f", "lavfi", "-t", _num(synth_duration),
                     "-i", f"testsrc=s={s.size}:r={s.fps}"]
        elif s.kind == "image":
            argv += ["-loop", "1", "-framerate", str(s.fps),
                     "-t", _num(synth_duration), "-i", str(resolved[i])]
        else:
            argv += ["-i", str(resolved[i])]

    # ---------------- 字幕 / 章节 / 封面 等附加输入
    sub_path: Path | None = None
    sub_input_idx: int | None = None
    subtitle_mode = out.subtitle_mode
    if out.subtitles:
        sub_path = _safe_path(root, out.subtitles)
        if not sub_path.is_file():
            raise ValueError(f"字幕文件不存在：{out.subtitles}")
        if abs(out.subtitle_offset) > 1e-6:
            tag = str(int(round(out.subtitle_offset * 1000))).replace("-", "m")
            shifted = root / f"_subshift_{tag}{sub_path.suffix.lower()}"
            n_lines = shift_subtitle(sub_path, shifted, out.subtitle_offset)
            warnings.append(f"字幕整体平移 {out.subtitle_offset:+.2f}s（{n_lines} 条时间轴）")
            sub_path = shifted
        if subtitle_mode == "soft":
            if fmt not in SOFT_SUB_CODEC:
                warnings.append(f"{fmt} 不支持独立字幕轨，已回退为烧录")
                subtitle_mode = "burn"
            else:
                sub_input_idx = len(plan.sources)
                argv += ["-i", str(sub_path)]

    chapters_idx = None
    if out.chapters:
        cp = _safe_path(root, out.chapters)
        if not cp.is_file():
            raise ValueError(f"章节文件不存在：{out.chapters}")
        chapters_idx = len(plan.sources) + (1 if sub_input_idx is not None else 0)
        argv += ["-i", str(cp)]

    cover_idx = None
    if out.cover:
        cv = _safe_path(root, out.cover)
        if not cv.is_file():
            raise ValueError(f"封面图不存在：{out.cover}")
        cover_idx = len(plan.sources) + (1 if sub_input_idx is not None else 0) + (1 if chapters_idx is not None else 0)
        argv += ["-i", str(cv)]

    chains: list[str] = []
    cur_v = ""
    cur_a = ""

    # ---------------- 时长预估（fade / -t / 校验共用同一个值）
    entries = resolve_entries(plan, media)
    if not entries and main_idx is not None:
        entries = [(main_idx, plan.sources[main_idx].start, src_duration(main_idx))]
    spd = out.speed or 1.0
    viz = plan.visualize
    seg_durations = [(d or 0) / spd for _, _, d in entries]
    if out.duration:
        final_t = out.duration
    elif viz and viz.enabled and audio_idx is not None:
        final_t = base_duration / spd
    elif len(seg_durations) > 1 and all(x > 0 for x in seg_durations):
        final_t = max(0.1, sum(seg_durations) - plan.transition * (len(seg_durations) - 1))
    elif len(seg_durations) == 1 and seg_durations[0] > 0:
        final_t = seg_durations[0]
    else:
        final_t = base_duration / spd
    if out.reverse and final_t > 60:
        warnings.append(f"倒放需要把 {final_t:.1f}s 全部解码进内存，可能较慢")

    # ---------------- 纯音频输出
    if not want_video:
        if audio_idx is None:
            raise ValueError(f"输出 {fmt} 是纯音频格式，但计划里没有音轨")
        cur_a = "[a]"
        single = (audio_idx, plan.sources[audio_idx].start, src_duration(audio_idx))
        chains.append(_audio_chain(plan, out, cur_a, [], single, final_t))
        argv += ["-filter_complex", ";".join(chains), "-map", cur_a, "-vn",
                 "-c:a", acodec]
        if acodec in ("aac", "libmp3lame", "libopus", "libvorbis"):
            argv += ["-b:a", "192k"]
        if out.duration:
            argv += ["-t", _num(out.duration)]
        argv.append(str(out_path))
        return CompileResult(argv=argv, filtergraph=";".join(chains),
                             output_path=str(out_path), warnings=warnings,
                             expected={"duration": final_t, "has_audio": True})

    # ---------------- 主视频链
    if viz and viz.enabled:
        vw, vh = _size(viz.size)
        vf = (f"showwaves=s={vw}x{vh}:mode=line:rate={FPS}" if viz.mode == "waves"
              else f"showspectrum=s={vw}x{vh}:slide=1:mode=combined")
        chains.append(f"[{viz.source}:a]{vf},{_scale_pad(_even(W), _even(H))},"
                      f"fps={FPS},format=yuv420p[viz]")
        cur_v = "[viz]"
        warnings.append("音频可视化输出的是生成画面，原素材若无音轨会失败")

    seg_labels: list[str] = []
    if entries and not (viz and viz.enabled):
        rot = _rotation_filters(out, media, main_idx, warnings)
        eqf = _eq_filter(out)
        blur = out.blur_background or out.resize_mode == "blur"
        for j, (si, seg_start, seg_dur) in enumerate(entries):
            trim = f"trim=start={_num(seg_start)}"
            if seg_dur is not None:
                trim += f":duration={_num(seg_dur)}"
            setpts = (f"setpts=(PTS-STARTPTS)/{_num(out.speed)}"
                      if out.speed else "setpts=PTS-STARTPTS")
            parts = [f"[{si}:v]", trim, setpts] + rot
            parts += _resize_chain(W, H, out)
            parts += [f"fps={FPS}"]
            if eqf:
                parts.append(eqf)
            for br in out.blur_regions:
                enable = ""
                if br.start is not None or br.end is not None:
                    s = _num(br.start or 0.0)
                    cond = f"gte(t,{s})" if br.end is None else f"between(t,{s},{_num(br.end)})"
                    enable = f":enable='{cond}'"
                if br.mode == "delogo":
                    parts.append(f"delogo=x={br.x}:y={br.y}:w={br.w}:h={br.h}{enable}")
                else:
                    parts.append(f"boxblur=luma_radius={br.radius}:luma_power=1{enable}")
            if out.frame_step > 0:
                parts.append(f"fps=1/{_num(out.frame_step)}")
            parts.append("format=yuv420p")
            if subtitle_mode == "burn" and sub_path:
                parts.append(f"subtitles=filename={_escape_filter_path(sub_path)}")
            label = f"[v{j}]"
            body = f"[{si}:v]" + ",".join(parts[1:])
            if blur:
                body += "[preblur]"
                chains.append(body)
                chains.append(_blur_background_chain("[preblur]", label, W, H))
            else:
                chains.append(body + label)
            seg_labels.append(label)
        if len(seg_labels) == 1:
            cur_v = seg_labels[0]
        elif plan.transition > 0 and all(x > 0 for x in seg_durations):
            cur_v = seg_labels[0]
            elapsed = seg_durations[0]
            for j in range(1, len(seg_labels)):
                off = max(0.0, elapsed - plan.transition)
                nxt = f"[vx{j}]"
                chains.append(f"{cur_v}{seg_labels[j]}xfade=transition=fade:"
                              f"duration={_num(plan.transition)}:offset={_num(off)}{nxt}")
                elapsed += seg_durations[j] - plan.transition
                cur_v = nxt
            warnings.append("xfade 转场已启用；音轨仍是硬切 concat，过渡可能略有偏差")
        else:
            if plan.transition > 0:
                warnings.append("部分片段时长未知，转场退化为直接拼接 concat")
            cur_v = "[vcat]"
            chains.append("".join(seg_labels) +
                          f"concat=n={len(seg_labels)}:v=1:a=0{cur_v}")

    if not cur_v:
        raise ValueError("无法构建主视频链")

    # ---------------- 叠加层 / 文字 / 淡入淡出 / 倒放 / 自定义滤镜
    for j, ov in enumerate(plan.overlays):
        src = f"[{ov.source}:v]"
        ov_label = f"[ov{j}]"
        sc = ov.scale or "iw:ih"
        if not _SCALE_RE.match(sc):
            raise ValueError(f"overlays[{j}].scale 不合法：{sc}")
        ov_parts = [f"scale={sc}", "format=rgba"]
        if ov.opacity is not None:
            ov_parts.append(f"colorchannelmixer=aa={_num(ov.opacity)}")
        chains.append(f"{src}" + ",".join(ov_parts) + ov_label)
        if ov.keyframes:
            x = keyframe_expr(ov.keyframes, "x", ov.x)
            y = keyframe_expr(ov.keyframes, "y", ov.y)
        elif ov.position:
            x, y = _position_xy(ov.position)
        else:
            x, y = _num(ov.x), _num(ov.y)
        opts = f"overlay=x='{x}':y='{y}'"
        if ov.start is not None or ov.end is not None:
            a = _num(ov.start if ov.start is not None else 0)
            b = _num(ov.end if ov.end is not None else 999999)
            opts += f":enable='between(t,{a},{b})'"
        nxt = f"[vm{j}]"
        chains.append(f"{cur_v}{ov_label}{opts}{nxt}")
        cur_v = nxt

    tail_filters = []
    for j, tx in enumerate(out.texts):
        tail_filters.append(_text_filter(tx, root, j))
    tail_filters += _video_fade_filters(out, final_t)
    if out.reverse:
        tail_filters.append("reverse")
    if plan.custom_filtergraph:
        checked = check_custom_filtergraph(plan.custom_filtergraph, root)
        tail_filters.append(checked)
        warnings.append("已启用受白名单校验的 custom_filtergraph")
    if tail_filters:
        nxt = "[vtail]"
        chains.append(cur_v + ",".join(tail_filters) + nxt)
        cur_v = nxt
    vout = "[vout]"
    chains.append(f"{cur_v}format=yuv420p{vout}")
    cur_v = vout

    # ---------------- 音频链
    tracks = list(plan.audio_tracks)
    if (audio_idx is not None or tracks) and not out.mute and acodec:
        cur_a = "[aout]"
        a_entries = [e for e in entries if has_audio(e[0])]
        if audio_idx is None:
            # 视频素材没有音轨，_audio_chain 会把第一条附加轨提升为主轨
            chains.append(_audio_chain(plan, out, cur_a, [], None, final_t, tracks))
        elif plan.main_audio is not None or not a_entries:
            single = (audio_idx, plan.sources[audio_idx].start, src_duration(audio_idx))
            chains.append(_audio_chain(plan, out, cur_a, [], single, final_t, tracks))
        else:
            chains.append(_audio_chain(plan, out, cur_a, a_entries, None, final_t, tracks))
            if len(a_entries) > 1 and plan.transition > 0:
                warnings.append("画面用了 xfade 转场，音轨仍是硬切 concat，过渡可能略有偏差")
        if tracks:
            warnings.append(f"已混入 {len(tracks)} 条附加音轨（amix 会做归一化，请用各轨 volume 调平衡）")
        if out.loudnorm is not None:
            warnings.append(f"响度归一化到 {out.loudnorm} LUFS（单趟 loudnorm，精度有限）")

    # ---------------- 多输出：视频 split + 音频 asplit + 各路独立缩放标签
    # filter_complex 的一个输出标签只能被 map 一次，多路输出必须各分一份
    vlabels: list[str] = []
    alabels: list[str] = []
    if len(outs) > 1:
        raw = "".join(f"[vo{j}]" for j in range(len(outs)))
        chains.append(f"{cur_v}split={len(outs)}{raw}")
        for j, o in enumerate(outs):
            lab = f"[vo{j}]"
            tw, th = o.width or W, o.height or H
            if (tw, th) != (W, H) or o.fps and o.fps != FPS:
                nxt = f"[vo{j}s]"
                bits = [f"scale={_even(tw)}:{_even(th)},setsar=1"]
                if o.fps and o.fps != FPS:
                    bits.append(f"fps={o.fps}")
                chains.append(lab + ",".join(bits) + nxt)
                lab = nxt
            vlabels.append(lab)
        if cur_a:
            araw = "".join(f"[ao{j}]" for j in range(len(outs)))
            chains.append(f"{cur_a}asplit={len(outs)}{araw}")
            alabels = [f"[ao{j}]" for j in range(len(outs))]
        else:
            alabels = [""] * len(outs)
    else:
        vlabels = [cur_v]
        alabels = [cur_a]

    argv += ["-filter_complex", ";".join(chains)]

    # ---------------- 图片序列 / HLS 路径整理
    out_paths: list[str] = []
    for j, o in enumerate(outs):
        p = _safe_path(root, o.path)
        f = (o.format or p.suffix.lstrip(".") or "mp4").lower()
        if o.image_sequence and f in IMAGE_FORMATS and "%" not in p.name:
            p = p.with_name(p.stem + "_%04d." + f)
        if o.hls and o.hls.enabled:
            p = _safe_path(root, p.stem + ".m3u8")
        out_paths.append(str(p))
    if out.image_sequence or out.frame_step > 0:
        warnings.append("图片序列输出为多个文件；产物路径是模板，校验按目录内匹配文件数进行")

    # ---------------- 拼装输出组
    commands: list[list[str]] = []
    base_cmd = list(argv)
    for j, (o, path) in enumerate(zip(outs, out_paths)):
        f = (o.format or Path(path).suffix.lstrip(".") or "mp4").lower()
        vd, ad, _ = CONTAINER_DEFAULTS.get(f, CONTAINER_DEFAULTS["mp4"])
        vj = o.vcodec or vd
        aj = o.acodec or ad
        a_j = alabels[j] if j < len(alabels) else ""
        base_cmd += ["-map", vlabels[j]]
        if a_j and f != "gif":
            base_cmd += ["-map", a_j]
        if sub_input_idx is not None and j == 0:
            base_cmd += ["-map", f"{sub_input_idx}:s:0?", "-c:s", SOFT_SUB_CODEC.get(f, "srt")]
        if chapters_idx is not None and j == 0:
            base_cmd += ["-map_chapters", str(chapters_idx)]
        base_cmd += _output_args(o, f, vj, aj, cur_a,
                                 sub_input_idx if j == 0 else None,
                                 o.fps or FPS, final_t, warnings,
                                 is_last=(j == len(outs) - 1))
        if cover_idx is not None and j == 0:
            # 放在通用 -c:v 之后，流专属的 -c:v:1 才能生效
            base_cmd += ["-map", f"{cover_idx}:v:0", "-c:v:1", "mjpeg",
                         "-disposition:v:1", "attached_pic"]
            warnings.append("封面图以 attached_pic 附加（mp4 支持有限，mkv 更稳）")
        if o.hls and o.hls.enabled:
            seg = o.hls.segment_filename or (Path(path).stem + "_%03d.ts")
            segp = _safe_path(root, seg)
            base_cmd += ["-f", "hls", "-hls_time", _num(o.hls.time),
                         "-hls_playlist_type", o.hls.playlist_type,
                         "-hls_segment_filename", str(segp)]
            warnings.append(f"HLS 切片 {o.hls.time}s/片，切片文件：{seg}")
        if o.image_sequence:
            base_cmd += ["-f", "image2", "-start_number", "0"]
        base_cmd.append(path)

    if out.two_pass and len(outs) > 1:
        raise ValueError("2-pass 只支持单输出；多码率请分别执行")
    if out.two_pass:
        # 2-pass：先跑一次写日志（输出到 null），再跑第二次真正编码
        passlog = str(root / "_2pass")
        p1 = [ffmpeg_bin(), "-hide_banner", "-y"] + base_cmd[3:]
        # 把最后的输出参数换成 -pass 1 + null muxer
        p1 = _strip_last_output(p1)
        p1 += ["-pass", "1", "-passlogfile", passlog, "-an", "-f", "null", "-"]
        p2 = list(base_cmd)
        p2 = _inject_before_last(p2, ["-pass", "2", "-passlogfile", passlog])
        commands = [p1, p2]
        warnings.append("2-pass 编码：先分析再编码，总耗时约为单遍的两倍")
    else:
        commands = [base_cmd]

    # scale_percent 模式下实际尺寸由素材决定，不能拿目标 W/H 去校验
    wh_known = (out.resize_mode != "none"
                and not (out.scale_percent is not None
                         and out.width is None and out.height is None))
    expected = {
        "duration": final_t,
        "width": W if wh_known else None,
        "height": H if wh_known else None,
        "fps": FPS if not out.frame_step else None,
        "has_audio": bool(cur_a) and not out.mute,
    }
    return CompileResult(
        argv=commands[0], commands=commands, filtergraph=";".join(chains),
        output_path=out_paths[0], output_paths=out_paths,
        expected=expected, warnings=warnings, unsupported=plan.unsupported,
    )


def _strip_last_output(argv: list[str]) -> list[str]:
    """去掉 argv 末尾的输出路径（2-pass 第一遍用）。"""
    return list(argv[:-1])


def _inject_before_last(argv: list[str], extra: list[str]) -> list[str]:
    """在末尾输出路径之前插入参数。"""
    return list(argv[:-1]) + extra + [argv[-1]]
