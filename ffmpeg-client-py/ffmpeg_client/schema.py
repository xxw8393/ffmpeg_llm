"""结构化视频编辑计划（LLM 只输出这个，不输出命令行）。

设计原则：让模型描述「意图」，由 compiler.py 把意图翻译成受白名单约束的
FFmpeg argv。这样自然语言永远不能直接变成 shell 命令。
"""
from __future__ import annotations

import re
from dataclasses import dataclass, field, asdict
from typing import Any

SOURCE_KINDS = ("video", "audio", "image", "color", "testsrc")
VIZ_MODES = ("waves", "spectrum")
CONTAINERS = ("mp4", "webm", "mkv", "mov", "avi", "ts", "m4v",
              "gif", "mp3", "wav", "m4a", "flac", "ogg", "opus", "aiff",
              "png", "jpg", "jpeg", "m3u8")
RESIZE_MODES = ("fit", "fill", "stretch", "none", "blur")
POSITIONS = ("top-left", "top-right", "bottom-left", "bottom-right", "center")
SUBTITLE_MODES = ("burn", "soft")
QUALITY_PRESETS = ("lossless", "high", "medium", "small", "tiny")
TUNES = ("film", "animation", "grain", "stillimage", "fastdecode", "zerolatency")
HWACCELS = ("nvenc", "qsv", "vaapi", "videotoolbox", "amf")
EQ_PRESETS = ("bright", "vivid", "cinematic", "soft", "none")

# ---------------------------------------------------------------- 双模后端（v0.4）

BACKENDS = ("local", "cloud", "auto")

# 云端专属能力：本机 FFmpeg 做不了，只能交给可插拔的 CloudProvider。
# 结构：op -> (触发意图的正则, 一句话说明, 默认产物后缀)
CLOUD_CAPABILITIES: dict[str, tuple[str, str, str]] = {
    "super_resolution": (r"超分|画质增强|增强到\s*\d+|提升到\s*\d+|老视频修复|修复画质|"
                         r"提升清晰度|AI\s*修复|生成式增强", "AI 超分 / 画质增强", "mp4"),
    "erase_subtitle": (r"擦[掉除]?字幕|字幕擦[掉除]|去掉?硬字幕|去除(画面)?字幕|"
                       r"字幕擦除|硬字幕.*擦|擦[掉除]?水印|去掉?台标",
                       "硬字幕 / 水印擦除", "mp4"),
    "asr_subtitles": (r"语音转字幕|语音识别.*字幕|自动字幕生成|听写|ASR|生成\s*SRT",
                      "语音转写 SRT 字幕", "srt"),
    "separate_voice": (r"人声分离|声伴分离|扒伴奏|把人声和背景音分开|人声和伴奏|"
                       r"人声.*背景音.*分|背景音.*人声.*分|分离.*人声",
                       "人声 / 背景音分离", "mp3"),
    "highlights": (r"高光智剪|自动出片|影视拆条|智能切片|高光剪辑|剧情.*拆条|"
                   r"剪\s*\d+\s*个.*高光|高光片段|剪.*条高光",
                   "高光智剪 / 自动出片", "mp4"),
    "remove_background": (r"抠图|去掉?背景|背景移除|抠出透明|去背",
                          "图像抠图 / 背景移除", "png"),
}

# 这些「不支持」描述在有 cloud_op 时改为云端路由，而不是硬拒绝
CLOUD_ROUTED_UNSUPPORTED = ("语音识别生成字幕", "AI 视频增强")


def detect_cloud_op(text: str) -> str | None:
    """返回这句话要的云端能力名；没有则返回 None。"""
    for op, (pat, _, _) in CLOUD_CAPABILITIES.items():
        if re.search(pat, text, re.I):
            return op
    return None


def cloud_capability_list() -> list[dict]:
    """给 LLM / 上层 Agent 的机器可读云端能力清单。"""
    return [{"name": op, "description": desc, "hint": pat, "output": ext}
            for op, (pat, desc, ext) in CLOUD_CAPABILITIES.items()]


def cloud_output_suffix(op: str) -> str:
    return CLOUD_CAPABILITIES[op][2]


# ---------------------------------------------------------------- v0.4.1 云端语义透传

# 轻量风格词映射：只做「原文词 → 稳定标签」，不替用户发明语义。
_CLOUD_STYLE_WORDS: tuple[tuple[str, str], ...] = (
    ("高燃", "energetic"), ("燃向", "energetic"), ("快节奏", "fast"),
    ("卡点", "beat"), ("节奏感", "beat"), ("柔美", "soft"), ("温情", "warm"),
    ("治愈", "warm"), ("科技感", "tech"), ("电影感", "cinematic"),
    ("复古", "retro"), ("极简", "minimal"), ("国风", "guofeng"),
    ("清新", "fresh"), ("悬疑", "suspense"), ("搞笑", "funny"),
)
_CN_NUM = {"一": 1, "二": 2, "两": 2, "三": 3, "四": 4, "五": 5,
           "六": 6, "七": 7, "八": 8, "九": 9, "十": 10}


def capture_cloud_context(text: str, notes: str = "",
                          cloud_op: str | None = None) -> dict[str, Any]:
    """把原文与能确定的语义补成 provider 可直接用的参数。

    云端只接受结构化调用，不该让它再理解一遍中文；但只靠 op + resolution 会
    丢掉「剪 3 个 15 秒高光、偏燃向」里的条数 / 时长 / 风格。这里把：

    - ``prompt``：原始自然语言（对话式 provider 可直接转发）
    - ``notes``：Plan 的结构化说明
    - ``clip_count`` / ``clip_duration_s`` / ``style`` / ``aspect_ratio`` /
      ``stem`` / ``language`` / ``target`` / ``resolution`` / ``version``

    一并捕获。返回的是「自动值」，调用方用 :func:`merge_cloud_params` 合并，
    **显式填的 cloud_params 永远优先**，不会被自动捕获覆盖。
    """
    t = (text or "").strip()
    ctx: dict[str, Any] = {}
    if t:
        ctx["prompt"] = t
    n = (notes or "").strip()
    if n and n != t:
        ctx["notes"] = n

    low = t.lower()
    # 分辨率 / 精细化版本（手写 Plan 时的兜底，与 RulePlanner 同口径）
    m = re.search(r"(?<!\d)(\d{3,4})\s*[pP]", t)
    if m:
        ctx["resolution"] = m.group(1) + "p"
    if re.search(r"精细化|pro\b|无痕|高清修复", t, re.I):
        ctx["version"] = "pro"

    # 条数：「剪 3 个」「3 段高光」「三段」「选 5 条」
    m = re.search(r"(?<!\d)(\d{1,2})\s*(?:个|段|条|集|镜头)", t)
    if m and 0 < int(m.group(1)) <= 99:
        ctx["clip_count"] = int(m.group(1))
    else:
        m = re.search(r"([一二两三四五六七八九十])\s*(?:个|段|条|集)", t)
        if m:
            ctx["clip_count"] = _CN_NUM[m.group(1)]

    # 单段时长：只在出现「片段/每段/剪成/高光/时长」这类语境时才认，
    # 避免把「第 5 秒打关键帧」「1080p」误读成片长。
    if re.search(r"每段|单段|每条|片长|时长|一段|切成|剪成|片段|高光", t):
        m = re.search(r"(?<!\d)(\d+(?:\.\d+)?)\s*(秒|分钟|min|s\b)", t)
        if m:
            v = float(m.group(1))
            ctx["clip_duration_s"] = v * 60 if m.group(2) in ("分钟", "min") else v

    for kw, tag in _CLOUD_STYLE_WORDS:
        if kw in t:
            ctx["style"] = tag
            ctx["style_raw"] = kw
            break
    if re.search(r"竖屏|9\s*[:：]\s*16", t):
        ctx["aspect_ratio"] = "9:16"
    elif re.search(r"横屏|16\s*[:：]\s*9", t):
        ctx["aspect_ratio"] = "16:9"

    # 按 op 补它专属的字段
    if cloud_op == "separate_voice":
        if re.search(r"两轨|都要|全部|都留", t):
            ctx["stem"] = "both"
        elif re.search(r"伴奏|背景音|bgm", low):
            ctx["stem"] = "bgm"
        elif re.search(r"人声|主唱|清唱|干声", t):
            ctx["stem"] = "vocals"
    elif cloud_op == "asr_subtitles":
        for kw, code in (("中文", "zh"), ("国语", "zh"), ("英文", "en"),
                         ("英语", "en"), ("日语", "ja"), ("日文", "ja"),
                         ("粤语", "yue"), ("韩语", "ko"), ("韩文", "ko")):
            if kw in t:
                ctx["language"] = code
                break
    elif cloud_op == "erase_subtitle":
        if re.search(r"水印|台标|logo", low):
            ctx["target"] = "watermark"
        elif re.search(r"字幕", t):
            ctx["target"] = "subtitle"
    return ctx


def merge_cloud_params(auto: dict[str, Any],
                       explicit: dict[str, Any] | None = None) -> dict[str, Any]:
    """自动捕获值 + 显式值，显式优先。用于幂等地补齐 plan.cloud_params。"""
    out = dict(auto)
    out.update(explicit or {})
    return out


# ---------------------------------------------------------------- P0 能力清单

CAPABILITIES: dict[str, tuple[str, str]] = {
    # 能力名: (触发意图的正则, 一句话说明)
    "audio_to_video": (r"音频.*(视频|画面)|黑底|配.*画面|波形|频谱|可视化", "音频配画面 / 波形频谱可视化"),
    "cut_join":       (r"裁剪|截取|拼起来|拼接|合并|接起来|连起来|~|—", "时间裁剪与多段拼接"),
    "transition":     (r"转场|淡入淡出|渐变", "片段间 xfade 转场"),
    "speed":          (r"快进|慢放|倍速|加速|放慢|[0-9.]+x\b", "变速（画面 + 声音）"),
    "subtitle":       (r"字幕|srt|ass|vtt", "字幕烧录 / 独立字幕轨 / 时间对齐"),
    "resize":         (r"缩放|放大|缩小|1080p|720p|铺满|拉伸|竖屏|9:16", "缩放、裁剪、竖屏模糊背景"),
    "watermark":      (r"水印|角标|logo", "图片水印（定位 + 透明度）"),
    "text":           (r"标题|文字|写字|加字|drawtext|字幕条", "画面文字 drawtext"),
    "quality":        (r"压缩|画质|crf|码率|体积|MB|高质量|小体积|tune", "画质档 / 码率 / 体积上限"),
    "format":         (r"转成|转为|导出为|webm|avi|mkv|mov|mp3|wav|flac|ogg|opus|HLS|切片", "格式转换 / HLS 切片"),
    "keyframe":       (r"关键帧|I\s*帧|GOP", "编码 I 帧 / 动画关键帧"),
    "audio_mix":      (r"背景音乐|bgm|配乐|混音|两段音频|音轨叠加|声音小一点", "多轨混音 / 背景音乐"),
    "rotate":         (r"旋转|转正|翻转|镜像|横过来|90\s*度|180\s*度", "旋转 / 翻转 / 自动校正手机素材"),
    "loudnorm":       (r"响度|LUFS|音量归一化|音量统一|音量标准化", "响度归一化"),
    "fade":           (r"黑场|开头淡入|结尾淡出|淡入|淡出", "画面/声音淡入淡出"),
    "eq":             (r"调亮|调暗|亮度|对比度|饱和度|调色|滤镜感", "基础调色"),
    "reverse":        (r"倒放|倒带|反向播放", "倒放（含音频）"),
    "frame":          (r"封面|截[一]?张|抽[一]?帧|提取.*帧|缩略图|帧图", "提取封面帧 / 图片序列"),
    "blur_bg":        (r"模糊背景|两边加模糊|填充模糊|高斯模糊背景", "竖屏模糊背景"),
    "multi_output":   (r"两个版本|多码率|多个输出|同时导出|1080p.*720p|720p.*1080p", "多输出 / 多码率"),
    "two_pass":       (r"2-pass|两遍|二次编码|two\s*pass", "2-pass 编码"),
    "hwaccel":        (r"硬件编码|显卡|GPU|NVENC|QSV|VAAPI", "硬件编码（自动回退）"),
    "metadata":       (r"元数据|封面图|章节|chapter|标题信息|作者", "元数据 / 章节 / 封面"),
    "custom_filter":  (r"自定义滤镜|滤镜链|filtergraph|手动指定滤镜", "受校验的自定义滤镜链"),
    "denoise":        (r"降噪|去噪|噪点|锐化|加锐|磨皮|画面颗粒", "降噪 / 锐化（经自定义滤镜逃生口实现）"),
}

# 明确不在本项目范围内：命中就显式拒绝，绝不「假装听懂」
UNSUPPORTED_HINTS: list[tuple[str, str]] = [
    (r"多机位|多轨道时间线|时间线工程|NLE|Premiere|剪映工程", "多轨时间线工程"),
    (r"实时推流|RTMP|推流到|直播推|rtsp://", "实时推流"),
    (r"运动追踪|人脸追踪|跟踪.*打码|自动跟踪", "运动追踪"),
    (r"集群转码|分布式转码|多机转码", "集群转码"),
    (r"贝塞尔|缓动曲线|ease[- ]?in|关键帧曲线", "曲线动画编辑器"),
    (r"语音识别|自动字幕生成|听写|ASR|语音转字幕", "语音识别生成字幕"),
    (r"AI\s*补帧|插帧|超分|AI\s*修复", "AI 视频增强"),
]


class UnsupportedIntent(ValueError):
    """需求明确超出 Client 能力边界。带用户可读的说明，不让 Planner 硬凑 Plan。"""

    def __init__(self, reasons: list[str]):
        self.reasons = reasons
        super().__init__("不支持的需求：" + "、".join(reasons) +
                         "；这些建议交给 MLT / Remotion / 专业 NLE 或专门服务处理")


def detect_unsupported(text: str) -> list[str]:
    return [desc for pat, desc in UNSUPPORTED_HINTS if re.search(pat, text, re.I)]


def detect_unsupported_routed(text: str, cloud_op: str | None = None) -> list[str]:
    """规划期用：命中了云端能力时，把「本机做不了但云端能做」的描述从硬拒绝里摘掉。
    没有 cloud_op 时与 detect_unsupported 完全一致（AI 补帧之类仍显式拒绝）。"""
    hard = detect_unsupported(text)
    if cloud_op:
        hard = [d for d in hard if d not in CLOUD_ROUTED_UNSUPPORTED]
    return hard


def detect_intents(text: str) -> list[str]:
    """返回这句话里命中的能力名，用来判断 Planner 是不是「什么都没识别到」。"""
    return [name for name, (pat, _) in CAPABILITIES.items()
            if re.search(pat, text, re.I)]


def capability_list() -> list[dict]:
    """给 LLM / 上层 Agent 的机器可读能力清单。"""
    return [{"name": k, "description": v[1], "hint": v[0]}
            for k, v in CAPABILITIES.items()]


# ---------------------------------------------------------------- 数据结构

@dataclass
class Source:
    path: str = ""
    kind: str = "video"
    color: str = "black"
    size: str = "1920x1080"
    fps: int = 30
    start: float = 0.0
    duration: float | None = None


@dataclass
class Segment:
    """时间线片段；同一 source 可出现多次并各自裁剪。"""
    source: int
    start: float = 0.0
    duration: float | None = None


@dataclass
class Keyframe:
    t: float
    x: float | None = None
    y: float | None = None


@dataclass
class Overlay:
    source: int
    x: float = 0.0
    y: float = 0.0
    start: float | None = None
    end: float | None = None
    keyframes: list[Keyframe] = field(default_factory=list)
    scale: str | None = None
    opacity: float | None = None
    position: str | None = None


@dataclass
class AudioTrack:
    """附加音轨（背景音乐 / 混音）。主音轨仍由 main_audio / segments 决定。"""
    source: int
    volume: float = 0.3          # 0~2
    fade_in: float = 0.0
    fade_out: float = 0.0
    start: float = 0.0
    duration: float | None = None


@dataclass
class TextOverlay:
    """画面文字。文本会写进工作区的 txt 文件由 drawtext 的 textfile= 读取，
    彻底避开把用户输入塞进滤镜表达式的转义地狱。"""
    text: str = ""
    position: str = "bottom-left"
    x: float | None = None
    y: float | None = None
    fontsize: int = 32
    color: str = "white"
    start: float | None = None
    end: float | None = None
    box: bool = True
    box_color: str = "black@0.5"
    fontfile: str = ""          # 工作区内字体相对路径；空则自动挑系统中文字体


@dataclass
class EqSettings:
    brightness: float = 0.0     # -1 ~ 1
    contrast: float = 1.0       # 0 ~ 3
    saturation: float = 1.0     # 0 ~ 3
    gamma: float = 1.0          # 0.1 ~ 5


@dataclass
class HLSConfig:
    enabled: bool = False
    time: float = 6.0           # 每片秒数
    playlist_type: str = "vod"  # vod | event
    segment_filename: str = ""  # 相对路径模板，如 "seg_%03d.ts"


@dataclass
class Visualize:
    enabled: bool = False
    mode: str = "waves"
    size: str = "1920x1080"
    color: str = "white"
    source: int = 0


@dataclass
class BlurRegion:
    """隐私脱敏区域（boxblur 局部打码 或 delogo 去水印/台标）。"""
    x: int = 0
    y: int = 0
    w: int = 100
    h: int = 100
    radius: int = 12
    start: float | None = None
    end: float | None = None
    mode: str = "boxblur"       # boxblur | delogo


@dataclass
class Output:
    path: str = "out.mp4"
    format: str | None = None
    vcodec: str | None = None
    acodec: str | None = None
    crf: int = 23
    preset: str = "medium"
    quality: str | None = None
    tune: str | None = None
    video_bitrate: str | None = None
    max_size_mb: float | None = None
    width: int | None = None
    height: int | None = None
    fps: int | None = None
    crop: str | None = None
    resize_mode: str = "fit"
    scale_percent: float | None = None
    duration: float | None = None
    volume: float | None = None
    speed: float | None = None
    subtitles: str = ""
    subtitle_offset: float = 0.0
    subtitle_mode: str = "burn"
    force_keyframes: list[float] = field(default_factory=list)
    gop: int | None = None
    mute: bool = False
    # ---- 本轮新增 ----
    rotate: int = 0                       # 0 / 90 / 180 / 270
    flip: str = ""                        # "" | "h" | "v"
    auto_rotate: bool = True              # 按 ffprobe 的 rotation 自动校正
    loudnorm: float | None = None         # 目标 LUFS，如 -16
    fade_in: float = 0.0
    fade_out: float = 0.0
    eq: EqSettings | None = None
    texts: list[TextOverlay] = field(default_factory=list)
    blur_background: bool = False
    reverse: bool = False
    frame_at: float | None = None         # 提取单帧（输出须为图片）
    image_sequence: bool = False          # 输出图片序列
    frame_step: float = 0.0               # >0 时每 N 秒抽一帧
    two_pass: bool = False
    hwaccel: str | None = None
    hls: HLSConfig | None = None
    metadata: dict[str, str] = field(default_factory=dict)
    chapters: str = ""                    # ffmetadata 文件
    cover: str = ""                       # 封面图（attached_pic）
    # ---- 零依赖增强 ----
    audio_denoise: bool = False           # 内置 afftdn 频域降噪
    voice_enhance: bool = False           # 人声增强（highpass + afftdn + acompressor）
    denoise_model: str = ""               # 可选：工作区内 .rnnn 模型路径，经 FFmpeg arnndn 接入
    blur_regions: list[BlurRegion] = field(default_factory=list)
    gif_palette: bool = True              # GIF 输出默认走 palettegen + paletteuse 高质量调色板


@dataclass
class Plan:
    sources: list[Source] = field(default_factory=list)
    main_video: int | None = None
    main_audio: int | None = None
    timeline: list[int] = field(default_factory=list)
    segments: list[Segment] = field(default_factory=list)
    overlays: list[Overlay] = field(default_factory=list)
    audio_tracks: list[AudioTrack] = field(default_factory=list)
    visualize: Visualize | None = None
    transition: float = 0.0
    stream_copy: bool = False
    output: Output = field(default_factory=Output)       # 单输出（兼容旧接口）
    outputs: list[Output] = field(default_factory=list)  # 多输出（优先级更高）
    custom_filtergraph: str = ""                         # P3 逃生口
    # ---- v0.4 双模后端 ----
    backend: str = "local"           # local | cloud | auto（默认本地，绝不静默上云）
    cloud_op: str | None = None      # 云端原子能力名，见 CLOUD_CAPABILITIES
    cloud_params: dict[str, Any] = field(default_factory=dict)  # 透传给 provider
    notes: str = ""
    # P0：Planner 填，Client 读，「不会就说不会」
    recognized: list[str] = field(default_factory=list)
    unsupported: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    step_id: str = ""                # 可选：Pipeline 中具名引用（如 $step_id）

    @property
    def all_outputs(self) -> list[Output]:
        return self.outputs or [self.output]

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> "Plan":
        """宽松解析 LLM 返回的 JSON：缺字段用默认值，多余字段忽略。"""
        if not isinstance(d, dict):
            raise ValueError("Plan 必须是 JSON 对象")

        def obj(klass, raw):
            raw = raw if isinstance(raw, dict) else {}
            allowed = {f for f in klass.__dataclass_fields__}
            return klass(**{k: v for k, v in raw.items() if k in allowed})

        sources = [obj(Source, x) for x in (d.get("sources") or [])]
        segments = [obj(Segment, x) for x in (d.get("segments") or [])]
        overlays = []
        for raw in d.get("overlays") or []:
            o = obj(Overlay, raw)
            o.keyframes = [obj(Keyframe, k) for k in (raw.get("keyframes") or [])]
            overlays.append(o)
        audio_tracks = [obj(AudioTrack, x) for x in (d.get("audio_tracks") or [])]
        viz = obj(Visualize, d["visualize"]) if isinstance(d.get("visualize"), dict) else None

        def parse_out(raw):
            o = obj(Output, raw)
            raw = raw if isinstance(raw, dict) else {}
            o.texts = [obj(TextOverlay, x) for x in (raw.get("texts") or [])]
            o.eq = obj(EqSettings, raw["eq"]) if isinstance(raw.get("eq"), dict) else None
            o.hls = obj(HLSConfig, raw["hls"]) if isinstance(raw.get("hls"), dict) else None
            o.blur_regions = [obj(BlurRegion, x) for x in (raw.get("blur_regions") or [])]
            return o

        out = parse_out(d.get("output"))
        outputs = [parse_out(x) for x in (d.get("outputs") or [])]
        hls = obj(HLSConfig, d["hls"]) if isinstance(d.get("hls"), dict) else None
        if hls and hls.enabled and not out.hls:
            out.hls = hls

        return cls(
            sources=sources,
            main_video=d.get("main_video"),
            main_audio=d.get("main_audio"),
            timeline=list(d.get("timeline") or []),
            segments=segments,
            overlays=overlays,
            audio_tracks=audio_tracks,
            visualize=viz,
            transition=float(d.get("transition") or 0),
            stream_copy=bool(d.get("stream_copy")),
            output=out,
            outputs=outputs,
            custom_filtergraph=str(d.get("custom_filtergraph") or ""),
            backend=str(d.get("backend") or "local"),
            cloud_op=d.get("cloud_op") or None,
            cloud_params=dict(d.get("cloud_params") or {}),
            notes=str(d.get("notes") or ""),
            recognized=list(d.get("recognized") or []),
            unsupported=list(d.get("unsupported") or []),
            warnings=list(d.get("warnings") or []),
            step_id=str(d.get("step_id") or ""),
        )


# ---------------------------------------------------------------- 校验

def validate(plan: Plan) -> None:
    """编译之前做数值、引用与意图校验，越界直接拒绝。"""
    if plan.unsupported:
        raise UnsupportedIntent(plan.unsupported)
    if plan.backend not in BACKENDS:
        raise ValueError(f"backend 必须是 {BACKENDS}，收到 {plan.backend!r}")
    if plan.cloud_op and plan.cloud_op not in CLOUD_CAPABILITIES:
        raise ValueError(f"未知的 cloud_op：{plan.cloud_op}")
    if plan.cloud_op and plan.backend == "local":
        raise ValueError("backend=local 却带了 cloud_op：本机 FFmpeg 做不了这个活，"
                         "请显式把 backend 改成 cloud/auto 并配置 provider，Client 不会静默降级")
    if plan.backend == "cloud" and not plan.cloud_op:
        raise ValueError("backend=cloud 必须指定 cloud_op")
    if not isinstance(plan.cloud_params, dict):
        raise ValueError("cloud_params 必须是对象")
    if not plan.sources:
        raise ValueError("至少需要一个素材源")
    n = len(plan.sources)
    for i, s in enumerate(plan.sources):
        if s.kind not in SOURCE_KINDS:
            raise ValueError(f"sources[{i}].kind 不支持：{s.kind}")
        if s.kind in ("video", "audio", "image") and not s.path:
            raise ValueError(f"sources[{i}] 缺少 path")
        if s.start < 0 or s.start > 86400:
            raise ValueError(f"sources[{i}].start 越界")
        if s.duration is not None and not (0 < s.duration <= 86400):
            raise ValueError(f"sources[{i}].duration 越界")
        if not (1 <= s.fps <= 120):
            raise ValueError(f"sources[{i}].fps 越界")
        _check_size(s.size, f"sources[{i}].size")

    for idx in plan.timeline:
        _check_index(idx, n, "timeline")
    for j, seg in enumerate(plan.segments):
        _check_index(seg.source, n, f"segments[{j}].source")
        if seg.start < 0 or seg.start > 86400:
            raise ValueError(f"segments[{j}].start 越界")
        if seg.duration is not None and not (0 < seg.duration <= 86400):
            raise ValueError(f"segments[{j}].duration 越界")
    for name in ("main_video", "main_audio"):
        v = getattr(plan, name)
        if v is not None:
            _check_index(v, n, name)
    for j, a in enumerate(plan.audio_tracks):
        _check_index(a.source, n, f"audio_tracks[{j}].source")
        if not (0 <= a.volume <= 2):
            raise ValueError(f"audio_tracks[{j}].volume 必须在 0~2")
        if a.fade_in < 0 or a.fade_out < 0 or a.fade_in > 60 or a.fade_out > 60:
            raise ValueError(f"audio_tracks[{j}] 淡入淡出时长越界")
    for i, o in enumerate(plan.overlays):
        _check_index(o.source, n, f"overlays[{i}].source")
        if o.start is not None and o.start < 0:
            raise ValueError(f"overlays[{i}].start 越界")
        if o.end is not None and o.start is not None and o.end <= o.start:
            raise ValueError(f"overlays[{i}].end 必须大于 start")
        if o.opacity is not None and not (0 <= o.opacity <= 1):
            raise ValueError(f"overlays[{i}].opacity 必须在 0~1")
        if o.position is not None and o.position not in POSITIONS:
            raise ValueError(f"overlays[{i}].position 不合法")
        seen = set()
        for k in o.keyframes:
            if k.t < 0 or k.t > 86400:
                raise ValueError(f"overlays[{i}] 关键帧时间越界")
            for ch in ("x", "y"):
                if getattr(k, ch) is not None and k.t in seen:
                    raise ValueError(f"overlays[{i}] 关键帧时间点重复")
            seen.add(k.t)
    if plan.visualize and plan.visualize.enabled:
        _check_index(plan.visualize.source, n, "visualize.source")
        if plan.visualize.mode not in VIZ_MODES:
            raise ValueError("visualize.mode 仅支持 waves / spectrum")
        _check_size(plan.visualize.size, "visualize.size")

    for j, out in enumerate(plan.all_outputs):
        _validate_output(out, n, f"outputs[{j}]" if plan.outputs else "output")
    if not (0 <= plan.transition <= 10):
        raise ValueError("transition 必须在 0~10 秒")
    if plan.outputs and len(plan.outputs) > 8:
        raise ValueError("一次最多 8 路输出")


def _validate_output(out: Output, n: int, label: str) -> None:
    if not out.path:
        raise ValueError(f"{label}.path 不能为空")
    if not (0 <= out.crf <= 51):
        raise ValueError(f"{label}.crf 必须在 0~51")
    if out.quality is not None and out.quality not in QUALITY_PRESETS:
        raise ValueError(f"{label}.quality 不合法")
    if out.tune is not None and out.tune not in TUNES:
        raise ValueError(f"{label}.tune 不合法")
    if out.video_bitrate is not None and not re.fullmatch(
            r"\d+(\.\d+)?[kKmM]", str(out.video_bitrate)):
        raise ValueError(f"{label}.video_bitrate 必须是 2M / 1500k 这样的形式")
    if out.max_size_mb is not None and not (0.01 <= out.max_size_mb <= 100000):
        raise ValueError(f"{label}.max_size_mb 越界")
    if out.preset not in ("ultrafast", "superfast", "veryfast", "faster", "fast",
                          "medium", "slow", "slower", "veryslow"):
        raise ValueError(f"{label}.preset 不合法")
    if out.resize_mode not in RESIZE_MODES:
        raise ValueError(f"{label}.resize_mode 不合法")
    if out.scale_percent is not None and not (10 <= out.scale_percent <= 400):
        raise ValueError(f"{label}.scale_percent 必须在 10~400")
    if out.crop is not None and not re.fullmatch(r"\d+:\d+:\d+:\d+", str(out.crop)):
        raise ValueError(f"{label}.crop 必须是 W:H:X:Y")
    if out.subtitle_mode not in SUBTITLE_MODES:
        raise ValueError(f"{label}.subtitle_mode 必须是 burn / soft")
    if not (-3600 <= out.subtitle_offset <= 3600):
        raise ValueError(f"{label}.subtitle_offset 越界（±3600 秒）")
    if out.volume is not None and not (0 <= out.volume <= 5):
        raise ValueError(f"{label}.volume 必须在 0~5")
    if out.speed is not None and not (0.25 <= out.speed <= 4.0):
        raise ValueError(f"{label}.speed 必须在 0.25~4.0")
    if out.duration is not None and not (0 < out.duration <= 86400):
        raise ValueError(f"{label}.duration 越界")
    if out.width is not None and not (16 <= out.width <= 7680):
        raise ValueError(f"{label}.width 越界")
    if out.height is not None and not (16 <= out.height <= 7680):
        raise ValueError(f"{label}.height 越界")
    if out.fps is not None and not (1 <= out.fps <= 120):
        raise ValueError(f"{label}.fps 越界")
    if out.gop is not None and not (1 <= out.gop <= 1000):
        raise ValueError(f"{label}.gop 越界")
    for t in out.force_keyframes:
        if t < 0 or t > 86400:
            raise ValueError(f"{label}.force_keyframes 时间点越界")
    if out.rotate not in (0, 90, 180, 270):
        raise ValueError(f"{label}.rotate 只能是 0/90/180/270")
    if out.flip not in ("", "h", "v"):
        raise ValueError(f"{label}.flip 只能是 ''/h/v")
    if out.loudnorm is not None and not (-70 <= out.loudnorm <= -5):
        raise ValueError(f"{label}.loudnorm 目标 LUFS 必须在 -70~-5")
    if not (0 <= out.fade_in <= 60) or not (0 <= out.fade_out <= 60):
        raise ValueError(f"{label} 淡入淡出时长必须在 0~60 秒")
    if out.frame_at is not None and not (0 <= out.frame_at <= 86400):
        raise ValueError(f"{label}.frame_at 越界")
    if out.frame_step and not (0.1 <= out.frame_step <= 3600):
        raise ValueError(f"{label}.frame_step 越界")
    if out.hwaccel is not None and out.hwaccel not in HWACCELS:
        raise ValueError(f"{label}.hwaccel 不合法")
    if out.hls and out.hls.enabled:
        if not (1 <= out.hls.time <= 60):
            raise ValueError(f"{label}.hls.time 必须在 1~60 秒")
        if out.hls.playlist_type not in ("vod", "event"):
            raise ValueError(f"{label}.hls.playlist_type 不合法")
    if out.eq:
        e = out.eq
        if not (-1 <= e.brightness <= 1 and 0 <= e.contrast <= 3
                and 0 <= e.saturation <= 3 and 0.1 <= e.gamma <= 5):
            raise ValueError(f"{label}.eq 参数越界")
    for j, tx in enumerate(out.texts):
        if not tx.text or len(tx.text) > 500:
            raise ValueError(f"{label}.texts[{j}].text 长度必须在 1~500")
        if tx.position not in POSITIONS:
            raise ValueError(f"{label}.texts[{j}].position 不合法")
        if not (8 <= tx.fontsize <= 200):
            raise ValueError(f"{label}.texts[{j}].fontsize 越界")
        if not re.fullmatch(r"[A-Za-z0-9@#\.]+", tx.color):
            raise ValueError(f"{label}.texts[{j}].color 不合法")
    for k in out.metadata:
        if not re.fullmatch(r"[A-Za-z0-9_\-]+", k):
            raise ValueError(f"{label}.metadata 键不合法：{k}")
    if out.reverse and (out.duration or 0) > 60:
        raise ValueError("倒放会把整段解码进内存，请先用 duration/裁剪把时长限到 60 秒内")
    if out.two_pass and out.hwaccel:
        raise ValueError("2-pass 与硬件编码不能同时启用")
    if out.denoise_model and not re.fullmatch(r"[A-Za-z0-9_\-./]+", out.denoise_model):
        raise ValueError(f"{label}.denoise_model 路径不合法")
    if out.denoise_model and (".." in out.denoise_model or out.denoise_model.startswith("/")):
        raise ValueError(f"{label}.denoise_model 必须是工作区内的相对路径")
    for j, br in enumerate(out.blur_regions):
        if br.mode not in ("boxblur", "delogo"):
            raise ValueError(f"{label}.blur_regions[{j}].mode 必须是 boxblur / delogo")
        if br.x < 0 or br.y < 0 or br.w <= 0 or br.h <= 0:
            raise ValueError(f"{label}.blur_regions[{j}] 坐标/宽高不合法")
        if not (1 <= br.radius <= 100):
            raise ValueError(f"{label}.blur_regions[{j}].radius 必须在 1~100")


def _check_index(i: Any, n: int, label: str) -> None:
    if not isinstance(i, int) or not (0 <= i < n):
        raise ValueError(f"{label} 索引越界：{i}")


def _check_size(s: str, label: str) -> None:
    parts = str(s).split("x")
    if len(parts) != 2 or not all(p.isdigit() for p in parts):
        raise ValueError(f"{label} 必须是 WxH，例如 1920x1080")
    w, h = int(parts[0]), int(parts[1])
    if not (16 <= w <= 7680 and 16 <= h <= 7680):
        raise ValueError(f"{label} 尺寸越界")
