//! 结构化编辑计划：LLM 只输出这个，不输出命令行。
//! 与 ffmpeg-client-py 的 schema.py 字段一一对应。
use crate::json::*;

pub const SOURCE_KINDS: &[&str] = &["video", "audio", "image", "color", "testsrc"];
pub const VIZ_MODES: &[&str] = &["waves", "spectrum"];
pub const RESIZE_MODES: &[&str] = &["fit", "fill", "stretch", "none", "blur"];
pub const POSITIONS: &[&str] = &["top-left", "top-right", "bottom-left", "bottom-right", "center"];
pub const SUBTITLE_MODES: &[&str] = &["burn", "soft"];
pub const QUALITY_PRESETS: &[&str] = &["lossless", "high", "medium", "small", "tiny"];
pub const TUNES: &[&str] = &["film", "animation", "grain", "stillimage", "fastdecode", "zerolatency"];
pub const HWACCELS: &[&str] = &["nvenc", "qsv", "vaapi", "videotoolbox", "amf"];
pub const IMAGE_FORMATS: &[&str] = &["png", "jpg", "jpeg"];
pub const VIDEO_ONLY_FORMATS: &[&str] = &["mp4", "mkv", "mov", "m4v", "webm", "avi", "ts", "m3u8"];

// ---------------------------------------------------------------- 双模后端（v0.4）

pub const BACKENDS: &[&str] = &["local", "cloud", "auto"];

pub struct CloudCapability {
    pub name: &'static str,
    pub description: &'static str,
    pub output: &'static str,
    /// 触发意图的关键词（Python 版用正则，这里用大小写不敏感子串，语义对等）
    pub hints: &'static [&'static str],
}

/// 云端专属能力：本机 FFmpeg 做不了，只能交给可插拔的 CloudProvider。
pub static CLOUD_CAPABILITIES: &[CloudCapability] = &[
    CloudCapability { name: "super_resolution", description: "AI 超分 / 画质增强", output: "mp4",
        hints: &["超分", "画质增强", "增强到", "提升到", "老视频修复", "修复画质",
                 "提升清晰度", "ai 修复", "生成式增强"] },
    CloudCapability { name: "erase_subtitle", description: "硬字幕 / 水印擦除", output: "mp4",
        hints: &["擦掉字幕", "擦除字幕", "字幕擦掉", "字幕擦除", "硬字幕",
                 "去水印", "擦水印", "去台标", "去除字幕"] },
    CloudCapability { name: "asr_subtitles", description: "语音转写 SRT 字幕", output: "srt",
        hints: &["语音转字幕", "自动字幕生成", "听写", "asr", "生成 srt", "语音识别生成字幕"] },
    CloudCapability { name: "separate_voice", description: "人声 / 背景音分离", output: "mp3",
        hints: &["人声分离", "声伴分离", "扒伴奏", "人声和背景音", "分离人声", "人声和伴奏"] },
    CloudCapability { name: "highlights", description: "高光智剪 / 自动出片", output: "mp4",
        hints: &["高光智剪", "自动出片", "影视拆条", "智能切片", "高光剪辑"] },
    CloudCapability { name: "remove_background", description: "图像抠图 / 背景移除", output: "png",
        hints: &["抠图", "去背景", "背景移除", "抠出透明", "去背"] },
];

/// 这些「不支持」描述在命中云端能力时改为云端路由，而不是硬拒绝。
pub const CLOUD_ROUTED_UNSUPPORTED: &[&str] = &["语音识别生成字幕", "AI 视频增强"];

pub fn detect_cloud_op(text: &str) -> Option<String> {
    let low = text.to_lowercase();
    if let Some(c) = CLOUD_CAPABILITIES.iter()
        .find(|c| c.hints.iter().any(|h| low.contains(&h.to_lowercase()))) {
        return Some(c.name.to_string());
    }
    // 高光智剪的口语说法：「剪 3 个 15 秒高光」「剪三段高光」。
    // 只认「剪」或「数字+量词」的上下文，避免把「把画面高光调亮」误路由到云端。
    let has_num_unit = low.as_bytes().iter().any(|b| b.is_ascii_digit())
        && ["个", "段", "条"].iter().any(|u| low.contains(u));
    if low.contains("高光") && (low.contains("剪") || has_num_unit) {
        return Some("highlights".into());
    }
    None
}

pub fn cloud_output_suffix(op: &str) -> Option<&'static str> {
    CLOUD_CAPABILITIES.iter().find(|c| c.name == op).map(|c| c.output)
}

pub fn cloud_capability_list() -> Json {
    jarr(CLOUD_CAPABILITIES.iter().map(|c| jobj(vec![
        ("name", jstr(c.name)),
        ("description", jstr(c.description)),
        ("hint", jstr(c.hints.join(" | "))),
        ("output", jstr(c.output)),
    ])).collect())
}

// ---------------------------------------------------------------- v0.4.1 云端语义透传

// 轻量风格词映射：只做「原文词 → 稳定标签」，不替用户发明语义。
static CLOUD_STYLE_WORDS: &[(&str, &str)] = &[
    ("高燃", "energetic"), ("燃向", "energetic"), ("快节奏", "fast"),
    ("卡点", "beat"), ("节奏感", "beat"), ("柔美", "soft"), ("温情", "warm"),
    ("治愈", "warm"), ("科技感", "tech"), ("电影感", "cinematic"),
    ("复古", "retro"), ("极简", "minimal"), ("国风", "guofeng"),
    ("清新", "fresh"), ("悬疑", "suspense"), ("搞笑", "funny"),
];
static CN_NUM: &[(char, i64)] = &[
    ('一', 1), ('二', 2), ('两', 2), ('三', 3), ('四', 4), ('五', 5),
    ('六', 6), ('七', 7), ('八', 8), ('九', 9), ('十', 10),
];

/// 扫描字符串里所有数字（值、起始字节、结束字节）。ASCII 数字一定落在 UTF-8 边界上。
fn scan_numbers(src: &str) -> Vec<(f64, usize, usize)> {
    let b = src.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let st = i;
            while i < b.len() && b[i].is_ascii_digit() { i += 1; }
            if i < b.len() && b[i] == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() { i += 1; }
            }
            if let Ok(v) = src[st..i].parse::<f64>() { out.push((v, st, i)); }
        } else { i += 1; }
    }
    out
}

/// 把原文与能确定的语义补成 provider 可直接用的参数。
///
/// 云端只接受结构化调用，不该让它再理解一遍中文；但只靠 op + resolution 会丢掉
/// 「剪 3 个 15 秒高光、偏燃向」里的条数 / 时长 / 风格。这里把原文（prompt）、
/// 计划说明（notes）与可结构化的数字 / 风格一并捕获。返回的是「自动值」，
/// 调用方用 `merge_cloud_params` 合并，**显式填的 cloud_params 永远优先**。
pub fn capture_cloud_context(text: &str, notes: &str,
                             cloud_op: Option<&str>) -> Vec<(String, Json)> {
    let t = text.trim();
    let low = t.to_lowercase();
    let nums = scan_numbers(t);
    let mut out: Vec<(String, Json)> = vec![];
    if !t.is_empty() { out.push(("prompt".into(), jstr(t))); }
    let n = notes.trim();
    if !n.is_empty() && n != t { out.push(("notes".into(), jstr(n))); }

    // 分辨率 / 精细化版本（手写 Plan 时的兜底，与规则版同口径）
    for (v, _, en) in &nums {
        if v.fract() == 0.0 && *v >= 100.0 && *v <= 9999.0 {
            let rest = t[*en..].trim_start();
            if rest.starts_with('p') || rest.starts_with('P') {
                out.push(("resolution".into(), jstr(format!("{}p", *v as i64))));
                break;
            }
        }
    }
    if ["精细化", "pro", "无痕", "高清修复"].iter().any(|k| low.contains(k)) {
        out.push(("version".into(), jstr("pro")));
    }

    // 条数：「剪 3 个」「3 段高光」「三段」「选 5 条」
    let units = ["个", "段", "条", "集", "镜头"];
    let mut count: Option<i64> = None;
    for (v, _, en) in &nums {
        if v.fract() == 0.0 && *v >= 1.0 && *v <= 99.0 {
            let rest = t[*en..].trim_start();
            if units.iter().any(|u| rest.starts_with(u)) { count = Some(*v as i64); break; }
        }
    }
    if count.is_none() {
        'outer: for (ch, val) in CN_NUM {
            for u in &units[..4] {
                if t.contains(&format!("{}{}", ch, u)) { count = Some(*val); break 'outer; }
            }
        }
    }
    if let Some(c) = count { out.push(("clip_count".into(), jnum(c as f64))); }

    // 单段时长：只在出现片段语境时才认，避免把「第 5 秒打关键帧」误读成片长
    let dur_ctx = ["每段", "单段", "每条", "片长", "时长", "一段", "切成",
                   "剪成", "片段", "高光"].iter().any(|k| t.contains(k));
    if dur_ctx {
        for (v, _, en) in &nums {
            let rest = t[*en..].trim_start();
            let s_unit = rest.starts_with('s') && rest.get(1..)
                .and_then(|r| r.chars().next()).map(|c| !c.is_alphanumeric()).unwrap_or(true);
            if rest.starts_with("秒") || s_unit {
                out.push(("clip_duration_s".into(), jnum(*v))); break;
            }
            if rest.starts_with("分钟") || rest.starts_with("min") {
                out.push(("clip_duration_s".into(), jnum(*v * 60.0))); break;
            }
        }
    }

    for &(kw, tag) in CLOUD_STYLE_WORDS {
        if t.contains(kw) {
            out.push(("style".into(), jstr(tag)));
            out.push(("style_raw".into(), jstr(kw)));
            break;
        }
    }
    if t.contains("竖屏") || t.contains("9:16") || t.contains("9：16") {
        out.push(("aspect_ratio".into(), jstr("9:16")));
    } else if t.contains("横屏") || t.contains("16:9") || t.contains("16：9") {
        out.push(("aspect_ratio".into(), jstr("16:9")));
    }

    // 按 op 补它专属的字段
    if let Some(op) = cloud_op {
        match op {
            "separate_voice" => {
                let stem = if ["两轨", "都要", "全部", "都留"].iter().any(|k| t.contains(k)) { "both" }
                    else if ["伴奏", "背景音", "bgm"].iter().any(|k| low.contains(k)) { "bgm" }
                    else if ["人声", "主唱", "清唱", "干声"].iter().any(|k| t.contains(k)) { "vocals" }
                    else { "" };
                if !stem.is_empty() { out.push(("stem".into(), jstr(stem))); }
            }
            "asr_subtitles" => {
                for (kw, code) in [("中文", "zh"), ("国语", "zh"), ("英文", "en"),
                                   ("英语", "en"), ("日语", "ja"), ("日文", "ja"),
                                   ("粤语", "yue"), ("韩语", "ko"), ("韩文", "ko")] {
                    if t.contains(kw) { out.push(("language".into(), jstr(code))); break; }
                }
            }
            "erase_subtitle" => {
                if ["水印", "台标", "logo"].iter().any(|k| low.contains(k)) {
                    out.push(("target".into(), jstr("watermark")));
                } else if t.contains("字幕") {
                    out.push(("target".into(), jstr("subtitle")));
                }
            }
            _ => {}
        }
    }
    out
}

/// 自动捕获值 + 显式值，显式优先。用于幂等地补齐 `plan.cloud_params`。
pub fn merge_cloud_params(auto: &[(String, Json)],
                          explicit: &[(String, Json)]) -> Vec<(String, Json)> {
    let mut out: Vec<(String, Json)> = auto.iter()
        .filter(|(k, _)| !explicit.iter().any(|(ek, _)| ek == k))
        .cloned().collect();
    out.extend(explicit.iter().cloned());
    out
}

// ---------------------------------------------------------------- P0 能力清单

pub struct Capability {
    pub name: &'static str,
    pub description: &'static str,
    /// 触发意图的关键词（Python 版用正则，这里用大小写不敏感的子串匹配，效果等价）
    pub hints: &'static [&'static str],
}

pub static CAPABILITIES: &[Capability] = &[
    Capability { name: "audio_to_video", description: "音频配画面 / 波形频谱可视化",
        hints: &["音频", "黑底", "配画面", "波形", "频谱", "可视化"] },
    Capability { name: "cut_join", description: "时间裁剪与多段拼接",
        hints: &["裁剪", "截取", "拼起来", "拼接", "合并", "接起来", "连起来", "~", "—"] },
    Capability { name: "transition", description: "片段间 xfade 转场",
        hints: &["转场", "渐变"] },
    Capability { name: "speed", description: "变速（画面 + 声音）",
        hints: &["快进", "慢放", "倍速", "加速", "放慢"] },
    Capability { name: "subtitle", description: "字幕烧录 / 独立字幕轨 / 时间对齐",
        hints: &["字幕", "srt", "ass", "vtt"] },
    Capability { name: "resize", description: "缩放、裁剪、竖屏模糊背景",
        hints: &["缩放", "放大", "缩小", "1080p", "720p", "铺满", "拉伸", "竖屏", "9:16"] },
    Capability { name: "watermark", description: "图片水印（定位 + 透明度）",
        hints: &["水印", "角标", "logo"] },
    Capability { name: "text", description: "画面文字 drawtext",
        hints: &["标题", "文字", "写字", "加字", "drawtext", "字幕条"] },
    Capability { name: "quality", description: "画质档 / 码率 / 体积上限",
        hints: &["压缩", "画质", "crf", "码率", "体积", "mb", "高质量", "小体积"] },
    Capability { name: "format", description: "格式转换 / HLS 切片",
        hints: &["转成", "转为", "导出为", "webm", "avi", "mkv", "mov", "mp3", "wav",
                 "flac", "ogg", "opus", "hls", "切片"] },
    Capability { name: "keyframe", description: "编码 I 帧 / 动画关键帧",
        hints: &["关键帧", "i 帧", "gop"] },
    Capability { name: "audio_mix", description: "多轨混音 / 背景音乐",
        hints: &["背景音乐", "bgm", "配乐", "混音", "音轨叠加", "声音小一点"] },
    Capability { name: "rotate", description: "旋转 / 翻转 / 自动校正手机素材",
        hints: &["旋转", "转正", "翻转", "镜像", "横过来", "90 度", "180 度"] },
    Capability { name: "loudnorm", description: "响度归一化",
        hints: &["响度", "lufs", "音量归一化", "音量统一", "音量标准化"] },
    Capability { name: "fade", description: "画面/声音淡入淡出",
        hints: &["黑场", "开头淡入", "结尾淡出", "淡入", "淡出"] },
    Capability { name: "eq", description: "基础调色",
        hints: &["调亮", "调暗", "亮度", "对比度", "饱和度", "调色", "滤镜感"] },
    Capability { name: "reverse", description: "倒放（含音频）",
        hints: &["倒放", "倒带", "反向播放"] },
    Capability { name: "frame", description: "提取封面帧 / 图片序列",
        hints: &["封面", "截一张", "抽一帧", "缩略图", "帧图"] },
    Capability { name: "blur_bg", description: "竖屏模糊背景",
        hints: &["模糊背景", "两边加模糊", "填充模糊", "高斯模糊背景"] },
    Capability { name: "multi_output", description: "多输出 / 多码率",
        hints: &["两个版本", "多码率", "多个输出", "同时导出"] },
    Capability { name: "two_pass", description: "2-pass 编码",
        hints: &["2-pass", "两遍", "二次编码", "two pass"] },
    Capability { name: "hwaccel", description: "硬件编码（自动回退）",
        hints: &["硬件编码", "显卡", "gpu", "nvenc", "qsv", "vaapi"] },
    Capability { name: "metadata", description: "元数据 / 章节 / 封面",
        hints: &["元数据", "封面图", "章节", "chapter", "作者"] },
    Capability { name: "custom_filter", description: "受校验的自定义滤镜链",
        hints: &["自定义滤镜", "滤镜链", "filtergraph", "手动指定滤镜"] },
    Capability { name: "denoise", description: "降噪 / 锐化（经自定义滤镜逃生口实现）",
        hints: &["降噪", "去噪", "噪点", "锐化", "加锐", "磨皮", "画面颗粒"] },
];

/// 明确不在本项目范围内：命中就显式拒绝，绝不「假装听懂」。
pub static UNSUPPORTED_HINTS: &[(&str, &str)] = &[
    ("多机位", "多轨时间线工程"), ("多轨道时间线", "多轨时间线工程"),
    ("时间线工程", "多轨时间线工程"), ("nle", "多轨时间线工程"),
    ("premiere", "多轨时间线工程"), ("剪映工程", "多轨时间线工程"),
    ("实时推流", "实时推流"), ("rtmp", "实时推流"), ("推流到", "实时推流"),
    ("rtsp://", "实时推流"),
    ("运动追踪", "运动追踪"), ("人脸追踪", "运动追踪"),
    ("集群转码", "集群转码"), ("分布式转码", "集群转码"),
    ("贝塞尔", "曲线动画编辑器"), ("缓动曲线", "曲线动画编辑器"), ("ease-in", "曲线动画编辑器"),
    ("语音识别", "语音识别生成字幕"), ("自动字幕生成", "语音识别生成字幕"),
    ("asr", "语音识别生成字幕"),
    ("ai 补帧", "AI 视频增强"), ("插帧", "AI 视频增强"),
    ("超分", "AI 视频增强"), ("ai 修复", "AI 视频增强"),
];

pub fn detect_unsupported(text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    let mut out = Vec::new();
    for (kw, desc) in UNSUPPORTED_HINTS {
        if low.contains(&kw.to_lowercase()) && !out.contains(&desc.to_string()) {
            out.push(desc.to_string());
        }
    }
    out
}

/// 规划期用：命中了云端能力时，把「本机做不了但云端能做」的描述从硬拒绝里摘掉。
/// 没命中云端能力时与 detect_unsupported 完全一致（AI 补帧之类仍显式拒绝）。
pub fn detect_unsupported_routed(text: &str, cloud_op: Option<&str>) -> Vec<String> {
    let mut out = detect_unsupported(text);
    if cloud_op.is_some() {
        out.retain(|d| !CLOUD_ROUTED_UNSUPPORTED.contains(&d.as_str()));
    }
    out
}

pub fn detect_intents(text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    CAPABILITIES.iter()
        .filter(|c| c.hints.iter().any(|h| low.contains(&h.to_lowercase())))
        .map(|c| c.name.to_string()).collect()
}

pub fn capability_list() -> Json {
    jarr(CAPABILITIES.iter().map(|c| jobj(vec![
        ("name", jstr(c.name)),
        ("description", jstr(c.description)),
        ("hint", jstr(c.hints.join(" | "))),
    ])).collect())
}

// ---------------------------------------------------------------- 数据结构

pub trait ToJson { fn to_json(&self) -> Json; }

#[derive(Clone, Debug, Default)]
pub struct Source {
    pub path: String, pub kind: String, pub color: String, pub size: String,
    pub fps: i64, pub start: f64, pub duration: Option<f64>,
}
impl Source {
    pub fn new(path: &str, kind: &str) -> Self {
        Source { path: path.into(), kind: kind.into(), color: "black".into(),
                 size: "1920x1080".into(), fps: 30, ..Default::default() }
    }
}
impl ToJson for Source {
    fn to_json(&self) -> Json { jobj(vec![
        ("path", jstr(&self.path)), ("kind", jstr(&self.kind)),
        ("color", jstr(&self.color)), ("size", jstr(&self.size)),
        ("fps", jint(self.fps)), ("start", jnum(self.start)),
        ("duration", jopt_num(self.duration)),
    ]) }
}

#[derive(Clone, Debug, Default)]
pub struct Segment { pub source: i64, pub start: f64, pub duration: Option<f64> }
impl ToJson for Segment { fn to_json(&self) -> Json { jobj(vec![
    ("source", jint(self.source)), ("start", jnum(self.start)),
    ("duration", jopt_num(self.duration))]) } }

#[derive(Clone, Debug, Default)]
pub struct Keyframe { pub t: f64, pub x: Option<f64>, pub y: Option<f64> }
impl ToJson for Keyframe { fn to_json(&self) -> Json { jobj(vec![
    ("t", jnum(self.t)), ("x", jopt_num(self.x)), ("y", jopt_num(self.y))]) } }

#[derive(Clone, Debug, Default)]
pub struct Overlay {
    pub source: i64, pub x: f64, pub y: f64, pub start: Option<f64>, pub end: Option<f64>,
    pub keyframes: Vec<Keyframe>, pub scale: Option<String>,
    pub opacity: Option<f64>, pub position: Option<String>,
}
impl ToJson for Overlay { fn to_json(&self) -> Json { jobj(vec![
    ("source", jint(self.source)), ("x", jnum(self.x)), ("y", jnum(self.y)),
    ("start", jopt_num(self.start)), ("end", jopt_num(self.end)),
    ("keyframes", jarr(self.keyframes.iter().map(|x| x.to_json()).collect())),
    ("scale", jopt_str(&self.scale)), ("opacity", jopt_num(self.opacity)),
    ("position", jopt_str(&self.position))]) } }

#[derive(Clone, Debug)]
pub struct AudioTrack {
    pub source: i64, pub volume: f64, pub fade_in: f64, pub fade_out: f64,
    pub start: f64, pub duration: Option<f64>,
}
impl Default for AudioTrack {
    fn default() -> Self { AudioTrack { source: 0, volume: 0.3, fade_in: 0.0,
        fade_out: 0.0, start: 0.0, duration: None } }
}
impl ToJson for AudioTrack { fn to_json(&self) -> Json { jobj(vec![
    ("source", jint(self.source)), ("volume", jnum(self.volume)),
    ("fade_in", jnum(self.fade_in)), ("fade_out", jnum(self.fade_out)),
    ("start", jnum(self.start)), ("duration", jopt_num(self.duration))]) } }

#[derive(Clone, Debug)]
pub struct TextOverlay {
    pub text: String, pub position: String, pub x: Option<f64>, pub y: Option<f64>,
    pub fontsize: i64, pub color: String, pub start: Option<f64>, pub end: Option<f64>,
    pub boxed: bool, pub box_color: String, pub fontfile: String,
}
impl Default for TextOverlay {
    fn default() -> Self { TextOverlay { text: String::new(),
        position: "bottom-left".into(), x: None, y: None, fontsize: 32,
        color: "white".into(), start: None, end: None, boxed: true,
        box_color: "black@0.5".into(), fontfile: String::new() } }
}
impl ToJson for TextOverlay { fn to_json(&self) -> Json { jobj(vec![
    ("text", jstr(&self.text)), ("position", jstr(&self.position)),
    ("x", jopt_num(self.x)), ("y", jopt_num(self.y)),
    ("fontsize", jint(self.fontsize)), ("color", jstr(&self.color)),
    ("start", jopt_num(self.start)), ("end", jopt_num(self.end)),
    ("box", jbool(self.boxed)), ("box_color", jstr(&self.box_color)),
    ("fontfile", jstr(&self.fontfile))]) } }

#[derive(Clone, Debug)]
pub struct EqSettings { pub brightness: f64, pub contrast: f64,
                        pub saturation: f64, pub gamma: f64 }
impl Default for EqSettings {
    fn default() -> Self { EqSettings { brightness: 0.0, contrast: 1.0,
        saturation: 1.0, gamma: 1.0 } }
}
impl ToJson for EqSettings { fn to_json(&self) -> Json { jobj(vec![
    ("brightness", jnum(self.brightness)), ("contrast", jnum(self.contrast)),
    ("saturation", jnum(self.saturation)), ("gamma", jnum(self.gamma))]) } }

#[derive(Clone, Debug)]
pub struct HLSConfig { pub enabled: bool, pub time: f64,
                       pub playlist_type: String, pub segment_filename: String }
impl Default for HLSConfig {
    fn default() -> Self { HLSConfig { enabled: false, time: 6.0,
        playlist_type: "vod".into(), segment_filename: String::new() } }
}
impl ToJson for HLSConfig { fn to_json(&self) -> Json { jobj(vec![
    ("enabled", jbool(self.enabled)), ("time", jnum(self.time)),
    ("playlist_type", jstr(&self.playlist_type)),
    ("segment_filename", jstr(&self.segment_filename))]) } }

#[derive(Clone, Debug)]
pub struct Visualize { pub enabled: bool, pub mode: String, pub size: String,
                       pub color: String, pub source: i64 }
impl Default for Visualize {
    fn default() -> Self { Visualize { enabled: false, mode: "waves".into(),
        size: "1920x1080".into(), color: "white".into(), source: 0 } }
}
impl ToJson for Visualize { fn to_json(&self) -> Json { jobj(vec![
    ("enabled", jbool(self.enabled)), ("mode", jstr(&self.mode)),
    ("size", jstr(&self.size)), ("color", jstr(&self.color)),
    ("source", jint(self.source))]) } }

#[derive(Clone, Debug)]
pub struct Output {
    pub path: String, pub format: Option<String>, pub vcodec: Option<String>,
    pub acodec: Option<String>, pub crf: i64, pub preset: String,
    pub quality: Option<String>, pub tune: Option<String>,
    pub video_bitrate: Option<String>, pub max_size_mb: Option<f64>,
    pub width: Option<i64>, pub height: Option<i64>, pub fps: Option<i64>,
    pub crop: Option<String>, pub resize_mode: String,
    pub scale_percent: Option<f64>, pub duration: Option<f64>,
    pub volume: Option<f64>, pub speed: Option<f64>,
    pub subtitles: String, pub subtitle_offset: f64, pub subtitle_mode: String,
    pub force_keyframes: Vec<f64>, pub gop: Option<i64>, pub mute: bool,
    pub rotate: i64, pub flip: String, pub auto_rotate: bool,
    pub loudnorm: Option<f64>, pub fade_in: f64, pub fade_out: f64,
    pub eq: Option<EqSettings>, pub texts: Vec<TextOverlay>,
    pub blur_background: bool, pub reverse: bool, pub frame_at: Option<f64>,
    pub image_sequence: bool, pub frame_step: f64, pub two_pass: bool,
    pub hwaccel: Option<String>, pub hls: Option<HLSConfig>,
    pub metadata: Vec<(String, String)>, pub chapters: String, pub cover: String,
}
impl Default for Output {
    fn default() -> Self { Output {
        path: "out.mp4".into(), format: None, vcodec: None, acodec: None,
        crf: 23, preset: "medium".into(), quality: None, tune: None,
        video_bitrate: None, max_size_mb: None, width: None, height: None,
        fps: None, crop: None, resize_mode: "fit".into(), scale_percent: None,
        duration: None, volume: None, speed: None, subtitles: String::new(),
        subtitle_offset: 0.0, subtitle_mode: "burn".into(),
        force_keyframes: vec![], gop: None, mute: false,
        rotate: 0, flip: String::new(), auto_rotate: true, loudnorm: None,
        fade_in: 0.0, fade_out: 0.0, eq: None, texts: vec![],
        blur_background: false, reverse: false, frame_at: None,
        image_sequence: false, frame_step: 0.0, two_pass: false,
        hwaccel: None, hls: None, metadata: vec![],
        chapters: String::new(), cover: String::new(),
    } }
}
impl ToJson for Output { fn to_json(&self) -> Json { jobj(vec![
    ("path", jstr(&self.path)), ("format", jopt_str(&self.format)),
    ("vcodec", jopt_str(&self.vcodec)), ("acodec", jopt_str(&self.acodec)),
    ("crf", jint(self.crf)), ("preset", jstr(&self.preset)),
    ("quality", jopt_str(&self.quality)), ("tune", jopt_str(&self.tune)),
    ("video_bitrate", jopt_str(&self.video_bitrate)),
    ("max_size_mb", jopt_num(self.max_size_mb)),
    ("width", jopt_int(self.width)), ("height", jopt_int(self.height)),
    ("fps", jopt_int(self.fps)), ("crop", jopt_str(&self.crop)),
    ("resize_mode", jstr(&self.resize_mode)),
    ("scale_percent", jopt_num(self.scale_percent)),
    ("duration", jopt_num(self.duration)), ("volume", jopt_num(self.volume)),
    ("speed", jopt_num(self.speed)), ("subtitles", jstr(&self.subtitles)),
    ("subtitle_offset", jnum(self.subtitle_offset)),
    ("subtitle_mode", jstr(&self.subtitle_mode)),
    ("force_keyframes", nums(&self.force_keyframes)),
    ("gop", jopt_int(self.gop)), ("mute", jbool(self.mute)),
    ("rotate", jint(self.rotate)), ("flip", jstr(&self.flip)),
    ("auto_rotate", jbool(self.auto_rotate)), ("loudnorm", jopt_num(self.loudnorm)),
    ("fade_in", jnum(self.fade_in)), ("fade_out", jnum(self.fade_out)),
    ("eq", self.eq.as_ref().map(|x| x.to_json()).unwrap_or(jnull())),
    ("texts", jarr(self.texts.iter().map(|x| x.to_json()).collect())),
    ("blur_background", jbool(self.blur_background)), ("reverse", jbool(self.reverse)),
    ("frame_at", jopt_num(self.frame_at)), ("image_sequence", jbool(self.image_sequence)),
    ("frame_step", jnum(self.frame_step)), ("two_pass", jbool(self.two_pass)),
    ("hwaccel", jopt_str(&self.hwaccel)),
    ("hls", self.hls.as_ref().map(|x| x.to_json()).unwrap_or(jnull())),
    ("metadata", jobj(self.metadata.iter().map(|(k, v)| (k.as_str(), jstr(v.clone()))).collect())),
    ("chapters", jstr(&self.chapters)), ("cover", jstr(&self.cover)),
]) } }

#[derive(Clone, Debug)]
pub struct Plan {
    pub sources: Vec<Source>, pub main_video: Option<i64>, pub main_audio: Option<i64>,
    pub timeline: Vec<i64>, pub segments: Vec<Segment>, pub overlays: Vec<Overlay>,
    pub audio_tracks: Vec<AudioTrack>, pub visualize: Option<Visualize>,
    pub transition: f64, pub stream_copy: bool,
    pub output: Output, pub outputs: Vec<Output>, pub custom_filtergraph: String,
    // ---- v0.4 双模后端 ----
    pub backend: String,                  // local（默认）| cloud | auto
    pub cloud_op: Option<String>,         // 云端原子能力名
    pub cloud_params: Vec<(String, Json)>,// 透传给 provider
    pub notes: String, pub recognized: Vec<String>, pub unsupported: Vec<String>,
    pub warnings: Vec<String>,
}
impl Default for Plan {
    fn default() -> Self {
        Plan {
            sources: vec![], main_video: None, main_audio: None,
            timeline: vec![], segments: vec![], overlays: vec![],
            audio_tracks: vec![], visualize: None, transition: 0.0, stream_copy: false,
            output: Output::default(), outputs: vec![], custom_filtergraph: String::new(),
            backend: "local".into(), cloud_op: None, cloud_params: vec![],
            notes: String::new(), recognized: vec![], unsupported: vec![], warnings: vec![],
        }
    }
}
/// Vec<(String, Json)> -> Json::Obj（保序）
pub fn params_obj(p: &[(String, Json)]) -> Json {
    Json::Obj(p.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}
impl Plan {
    pub fn all_outputs(&self) -> Vec<Output> {
        if self.outputs.is_empty() { vec![self.output.clone()] } else { self.outputs.clone() }
    }
}
impl ToJson for Plan { fn to_json(&self) -> Json { jobj(vec![
    ("sources", jarr(self.sources.iter().map(|x| x.to_json()).collect())),
    ("main_video", jopt_int(self.main_video)), ("main_audio", jopt_int(self.main_audio)),
    ("timeline", jarr(self.timeline.iter().map(|x| jint(*x)).collect())),
    ("segments", jarr(self.segments.iter().map(|x| x.to_json()).collect())),
    ("overlays", jarr(self.overlays.iter().map(|x| x.to_json()).collect())),
    ("audio_tracks", jarr(self.audio_tracks.iter().map(|x| x.to_json()).collect())),
    ("visualize", self.visualize.as_ref().map(|x| x.to_json()).unwrap_or(jnull())),
    ("transition", jnum(self.transition)), ("stream_copy", jbool(self.stream_copy)),
    ("output", self.output.to_json()),
    ("outputs", jarr(self.outputs.iter().map(|x| x.to_json()).collect())),
    ("custom_filtergraph", jstr(&self.custom_filtergraph)),
    ("backend", jstr(&self.backend)), ("cloud_op", jopt_str(&self.cloud_op)),
    ("cloud_params", params_obj(&self.cloud_params)),
    ("notes", jstr(&self.notes)), ("recognized", strings(&self.recognized)),
    ("unsupported", strings(&self.unsupported)), ("warnings", strings(&self.warnings)),
]) } }

// ---------------------------------------------------------------- 宽松 JSON 解析

fn gs(j: &Json, k: &str, d: &str) -> String {
    j.get(k).map(|v| v.str_or(d)).unwrap_or_else(|| d.to_string())
}
fn gopt_s(j: &Json, k: &str) -> Option<String> {
    match j.get(k) { Some(Json::Str(s)) => Some(s.clone()), _ => None }
}
fn gf(j: &Json, k: &str, d: f64) -> f64 {
    j.get(k).map(|v| v.f_or(d)).unwrap_or(d)
}
fn gopt_f(j: &Json, k: &str) -> Option<f64> {
    match j.get(k) { Some(v) => v.f_opt(), None => None }
}
fn gi(j: &Json, k: &str, d: i64) -> i64 {
    j.get(k).map(|v| v.i_or(d)).unwrap_or(d)
}
fn gopt_i(j: &Json, k: &str) -> Option<i64> {
    match j.get(k) { Some(v) => v.i_opt(), None => None }
}
fn gb(j: &Json, k: &str, d: bool) -> bool {
    j.get(k).map(|v| v.b_or(d)).unwrap_or(d)
}
fn gfnums(j: &Json, k: &str) -> Vec<f64> {
    j.get(k).map(|v| v.arr().iter().filter_map(|x| x.as_f64()).collect()).unwrap_or_default()
}
fn gis(j: &Json, k: &str) -> Vec<i64> {
    j.get(k).map(|v| v.arr().iter().filter_map(|x| x.as_f64().map(|n| n as i64)).collect())
        .unwrap_or_default()
}
fn obj_arr<T, F: Fn(&Json) -> T>(j: &Json, k: &str, f: F) -> Vec<T> {
    j.get(k).map(|v| v.arr().iter().map(f).collect()).unwrap_or_default()
}

impl Plan {
    /// 宽松解析 LLM 返回的 JSON：缺字段用默认值，多余字段忽略（对齐 Python from_dict）。
    pub fn from_json(j: &Json) -> Plan {
        let mut p = Plan::default();
        p.sources = obj_arr(j, "sources", Source::from_json);
        p.main_video = gopt_i(j, "main_video");
        p.main_audio = gopt_i(j, "main_audio");
        p.timeline = gis(j, "timeline");
        p.segments = obj_arr(j, "segments", Segment::from_json);
        p.overlays = obj_arr(j, "overlays", Overlay::from_json);
        p.audio_tracks = obj_arr(j, "audio_tracks", AudioTrack::from_json);
        p.visualize = match j.get("visualize") { Some(v) if v.is_obj() => Some(Visualize::from_json(v)), _ => None };
        p.transition = gf(j, "transition", 0.0);
        p.stream_copy = gb(j, "stream_copy", false);
        p.output = j.get("output").map(Output::from_json).unwrap_or_default();
        p.outputs = obj_arr(j, "outputs", Output::from_json);
        p.custom_filtergraph = gs(j, "custom_filtergraph", "");
        p.backend = gs(j, "backend", "local");
        p.cloud_op = gopt_s(j, "cloud_op");
        p.cloud_params = j.get("cloud_params").map(|v| v.obj().iter()
            .map(|(k, x)| (k.clone(), x.clone())).collect()).unwrap_or_default();
        p.notes = gs(j, "notes", "");
        p.recognized = obj_arr(j, "recognized", |x| x.str_or(""));
        p.unsupported = obj_arr(j, "unsupported", |x| x.str_or(""));
        p.warnings = obj_arr(j, "warnings", |x| x.str_or(""));
        // 顶层 hls 简写兼容
        if p.output.hls.is_none() {
            if let Some(h) = j.get("hls") {
                if h.is_obj() && gb(h, "enabled", false) { p.output.hls = Some(HLSConfig::from_json(h)); }
            }
        }
        p
    }
}
impl Source { fn from_json(j: &Json) -> Source {
    Source { path: gs(j, "path", ""), kind: gs(j, "kind", "video"),
        color: gs(j, "color", "black"), size: gs(j, "size", "1920x1080"),
        fps: gi(j, "fps", 30), start: gf(j, "start", 0.0), duration: gopt_f(j, "duration") }
} }
impl Segment { fn from_json(j: &Json) -> Segment {
    Segment { source: gi(j, "source", 0), start: gf(j, "start", 0.0),
              duration: gopt_f(j, "duration") }
} }
impl Keyframe { fn from_json(j: &Json) -> Keyframe {
    Keyframe { t: gf(j, "t", 0.0), x: gopt_f(j, "x"), y: gopt_f(j, "y") }
} }
impl Overlay { fn from_json(j: &Json) -> Overlay {
    Overlay { source: gi(j, "source", 0), x: gf(j, "x", 0.0), y: gf(j, "y", 0.0),
        start: gopt_f(j, "start"), end: gopt_f(j, "end"),
        keyframes: obj_arr(j, "keyframes", Keyframe::from_json),
        scale: gopt_s(j, "scale"), opacity: gopt_f(j, "opacity"),
        position: gopt_s(j, "position") }
} }
impl AudioTrack { fn from_json(j: &Json) -> AudioTrack {
    AudioTrack { source: gi(j, "source", 0), volume: gf(j, "volume", 0.3),
        fade_in: gf(j, "fade_in", 0.0), fade_out: gf(j, "fade_out", 0.0),
        start: gf(j, "start", 0.0), duration: gopt_f(j, "duration") }
} }
impl TextOverlay { fn from_json(j: &Json) -> TextOverlay {
    let mut t = TextOverlay::default();
    t.text = gs(j, "text", ""); t.position = gs(j, "position", "bottom-left");
    t.x = gopt_f(j, "x"); t.y = gopt_f(j, "y");
    t.fontsize = gi(j, "fontsize", 32); t.color = gs(j, "color", "white");
    t.start = gopt_f(j, "start"); t.end = gopt_f(j, "end");
    t.boxed = gb(j, "box", true); t.box_color = gs(j, "box_color", "black@0.5");
    t.fontfile = gs(j, "fontfile", ""); t
} }
impl EqSettings { fn from_json(j: &Json) -> EqSettings {
    EqSettings { brightness: gf(j, "brightness", 0.0), contrast: gf(j, "contrast", 1.0),
        saturation: gf(j, "saturation", 1.0), gamma: gf(j, "gamma", 1.0) }
} }
impl HLSConfig { fn from_json(j: &Json) -> HLSConfig {
    HLSConfig { enabled: gb(j, "enabled", false), time: gf(j, "time", 6.0),
        playlist_type: gs(j, "playlist_type", "vod"),
        segment_filename: gs(j, "segment_filename", "") }
} }
impl Visualize { fn from_json(j: &Json) -> Visualize {
    Visualize { enabled: gb(j, "enabled", false), mode: gs(j, "mode", "waves"),
        size: gs(j, "size", "1920x1080"), color: gs(j, "color", "white"),
        source: gi(j, "source", 0) }
} }
impl Output { fn from_json(j: &Json) -> Output {
    let mut o = Output::default();
    o.path = gs(j, "path", "out.mp4"); o.format = gopt_s(j, "format");
    o.vcodec = gopt_s(j, "vcodec"); o.acodec = gopt_s(j, "acodec");
    o.crf = gi(j, "crf", 23); o.preset = gs(j, "preset", "medium");
    o.quality = gopt_s(j, "quality"); o.tune = gopt_s(j, "tune");
    o.video_bitrate = gopt_s(j, "video_bitrate"); o.max_size_mb = gopt_f(j, "max_size_mb");
    o.width = gopt_i(j, "width"); o.height = gopt_i(j, "height"); o.fps = gopt_i(j, "fps");
    o.crop = gopt_s(j, "crop"); o.resize_mode = gs(j, "resize_mode", "fit");
    o.scale_percent = gopt_f(j, "scale_percent"); o.duration = gopt_f(j, "duration");
    o.volume = gopt_f(j, "volume"); o.speed = gopt_f(j, "speed");
    o.subtitles = gs(j, "subtitles", ""); o.subtitle_offset = gf(j, "subtitle_offset", 0.0);
    o.subtitle_mode = gs(j, "subtitle_mode", "burn");
    o.force_keyframes = gfnums(j, "force_keyframes"); o.gop = gopt_i(j, "gop");
    o.mute = gb(j, "mute", false);
    o.rotate = gi(j, "rotate", 0); o.flip = gs(j, "flip", "");
    o.auto_rotate = gb(j, "auto_rotate", true); o.loudnorm = gopt_f(j, "loudnorm");
    o.fade_in = gf(j, "fade_in", 0.0); o.fade_out = gf(j, "fade_out", 0.0);
    o.eq = match j.get("eq") { Some(v) if v.is_obj() => Some(EqSettings::from_json(v)), _ => None };
    o.texts = obj_arr(j, "texts", TextOverlay::from_json);
    o.blur_background = gb(j, "blur_background", false);
    o.reverse = gb(j, "reverse", false); o.frame_at = gopt_f(j, "frame_at");
    o.image_sequence = gb(j, "image_sequence", false);
    o.frame_step = gf(j, "frame_step", 0.0); o.two_pass = gb(j, "two_pass", false);
    o.hwaccel = gopt_s(j, "hwaccel");
    o.hls = match j.get("hls") { Some(v) if v.is_obj() => Some(HLSConfig::from_json(v)), _ => None };
    o.metadata = j.get("metadata").map(|v| v.obj().iter()
        .map(|(k, x)| (k.clone(), x.str_or(""))).collect()).unwrap_or_default();
    o.chapters = gs(j, "chapters", ""); o.cover = gs(j, "cover", "");
    o
} }

// ---------------------------------------------------------------- 校验

fn contains(v: &[&str], s: &str) -> bool { v.iter().any(|x| *x == s) }
fn is_digits_colon(s: &str) -> bool {
    let p: Vec<&str> = s.split(':').collect();
    p.len() == 4 && p.iter().all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
}
fn is_size(s: &str) -> Result<(i64, i64), String> {
    let p: Vec<&str> = s.split('x').collect();
    if p.len() != 2 { return Err(format!("尺寸必须是 WxH：{s}")); }
    let w: i64 = p[0].parse().map_err(|_| "尺寸宽非法".to_string())?;
    let h: i64 = p[1].parse().map_err(|_| "尺寸高非法".to_string())?;
    if !(16..=7680).contains(&w) || !(16..=7680).contains(&h) {
        return Err(format!("尺寸越界：{s}"));
    }
    Ok((w, h))
}
fn between(v: f64, a: f64, b: f64) -> bool { a <= v && v <= b }

pub fn validate(plan: &Plan) -> Result<(), String> {
    if !plan.unsupported.is_empty() {
        return Err("明确不支持：".to_string() + &plan.unsupported.join("、"));
    }
    if !contains(BACKENDS, &plan.backend) {
        return Err(format!("backend 必须是 local/cloud/auto，收到 {:?}", plan.backend));
    }
    if let Some(op) = &plan.cloud_op {
        if cloud_output_suffix(op).is_none() {
            return Err(format!("未知的 cloud_op：{op}"));
        }
        if plan.backend == "local" {
            return Err("backend=local 却带了 cloud_op：本机 FFmpeg 做不了这个活，\
                请显式改成 cloud/auto 并配置 provider，Client 不会静默降级".into());
        }
    }
    if plan.backend == "cloud" && plan.cloud_op.is_none() {
        return Err("backend=cloud 必须指定 cloud_op".into());
    }
    if plan.sources.is_empty() { return Err("至少需要一个素材源".into()); }
    let n = plan.sources.len() as i64;
    for (i, s) in plan.sources.iter().enumerate() {
        if !contains(SOURCE_KINDS, &s.kind) { return Err(format!("sources[{i}].kind 不支持：{}", s.kind)); }
        if s.kind != "color" && s.kind != "testsrc" && s.path.is_empty() {
            return Err(format!("sources[{i}] 缺少 path"));
        }
        if !between(s.start, 0.0, 86400.0) { return Err(format!("sources[{i}].start 越界")); }
        if let Some(d) = s.duration { if !(0.0..=86400.0).contains(&d) || d <= 0.0 {
            return Err(format!("sources[{i}].duration 越界")); } }
        if !(1..=120).contains(&s.fps) { return Err(format!("sources[{i}].fps 越界")); }
        is_size(&s.size).map_err(|e| format!("sources[{i}].size {e}"))?;
    }
    let idx = |v: i64, label: &str| -> Result<(), String> {
        if !(0..n).contains(&v) { Err(format!("{label} 索引越界：{v}")) } else { Ok(()) }
    };
    for x in &plan.timeline { idx(*x, "timeline")?; }
    for (j, s) in plan.segments.iter().enumerate() {
        idx(s.source, &format!("segments[{j}].source"))?;
        if !between(s.start, 0.0, 86400.0) { return Err(format!("segments[{j}].start 越界")); }
        if let Some(d) = s.duration { if d <= 0.0 || d > 86400.0 {
            return Err(format!("segments[{j}].duration 越界")); } }
    }
    if let Some(v) = plan.main_video { idx(v, "main_video")?; }
    if let Some(v) = plan.main_audio { idx(v, "main_audio")?; }
    for (j, a) in plan.audio_tracks.iter().enumerate() {
        idx(a.source, &format!("audio_tracks[{j}].source"))?;
        if !between(a.volume, 0.0, 2.0) { return Err(format!("audio_tracks[{j}].volume 必须在 0~2")); }
        if a.fade_in < 0.0 || a.fade_in > 60.0 || a.fade_out < 0.0 || a.fade_out > 60.0 {
            return Err(format!("audio_tracks[{j}] 淡入淡出时长越界"));
        }
    }
    for (i, o) in plan.overlays.iter().enumerate() {
        idx(o.source, &format!("overlays[{i}].source"))?;
        if let Some(st) = o.start { if st < 0.0 { return Err(format!("overlays[{i}].start 越界")); } }
        if let (Some(st), Some(en)) = (o.start, o.end) {
            if en <= st { return Err(format!("overlays[{i}].end 必须大于 start")); }
        }
        if let Some(op) = o.opacity { if !between(op, 0.0, 1.0) {
            return Err(format!("overlays[{i}].opacity 必须在 0~1")); } }
        if let Some(p) = &o.position { if !contains(POSITIONS, p) {
            return Err(format!("overlays[{i}].position 不合法")); } }
        for k in &o.keyframes { if !between(k.t, 0.0, 86400.0) {
            return Err(format!("overlays[{i}] 关键帧时间越界")); } }
    }
    if let Some(v) = &plan.visualize {
        if v.enabled {
            idx(v.source, "visualize.source")?;
            if !contains(VIZ_MODES, &v.mode) { return Err("visualize.mode 仅支持 waves / spectrum".into()); }
            is_size(&v.size).map_err(|e| format!("visualize.size {e}"))?;
        }
    }
    let outs = plan.all_outputs();
    for (j, o) in outs.iter().enumerate() {
        validate_output(o, &format!("outputs[{j}]")).map_err(|e| {
            if plan.outputs.is_empty() { e.replace("outputs[0]", "output") } else { e }
        })?;
    }
    if !between(plan.transition, 0.0, 10.0) { return Err("transition 必须在 0~10 秒".into()); }
    if plan.outputs.len() > 8 { return Err("一次最多 8 路输出".into()); }
    Ok(())
}

fn validate_output(o: &Output, label: &str) -> Result<(), String> {
    let e = |m: &str| -> String { format!("{label}.{m}") };
    if o.path.is_empty() { return Err(e("path 不能为空")); }
    if !(0..=51).contains(&o.crf) { return Err(e("crf 必须在 0~51")); }
    if let Some(q) = &o.quality { if !contains(QUALITY_PRESETS, q) { return Err(e("quality 不合法")); } }
    if let Some(t) = &o.tune { if !contains(TUNES, t) { return Err(e("tune 不合法")); } }
    if let Some(b) = &o.video_bitrate {
        let ok = b.len() > 1 && b[..b.len()-1].chars().all(|c| c.is_ascii_digit() || c == '.')
            && matches!(b.chars().last(), Some('k'|'K'|'m'|'M'));
        if !ok { return Err(e("video_bitrate 必须是 2M / 1500k 这样的形式")); }
    }
    if let Some(m) = o.max_size_mb { if !(0.01..=100000.0).contains(&m) {
        return Err(e("max_size_mb 越界")); } }
    if !["ultrafast","superfast","veryfast","faster","fast","medium","slow","slower","veryslow"]
        .contains(&o.preset.as_str()) { return Err(e("preset 不合法")); }
    if !contains(RESIZE_MODES, &o.resize_mode) { return Err(e("resize_mode 不合法")); }
    if let Some(s) = o.scale_percent { if !(10.0..=400.0).contains(&s) {
        return Err(e("scale_percent 必须在 10~400")); } }
    if let Some(c) = &o.crop { if !is_digits_colon(c) { return Err(e("crop 必须是 W:H:X:Y")); } }
    if !contains(SUBTITLE_MODES, &o.subtitle_mode) { return Err(e("subtitle_mode 必须是 burn / soft")); }
    if !between(o.subtitle_offset, -3600.0, 3600.0) { return Err(e("subtitle_offset 越界")); }
    if let Some(v) = o.volume { if !(0.0..=5.0).contains(&v) { return Err(e("volume 必须在 0~5")); } }
    if let Some(s) = o.speed { if !(0.25..=4.0).contains(&s) { return Err(e("speed 必须在 0.25~4.0")); } }
    if let Some(d) = o.duration { if d <= 0.0 || d > 86400.0 { return Err(e("duration 越界")); } }
    for (k, v) in [("width", o.width), ("height", o.height), ("fps", o.fps)] {
        if let Some(x) = v { if !(16..=7680).contains(&x) && k != "fps" || k == "fps" && !(1..=120).contains(&x) {
            return Err(e(&format!("{k} 越界"))); } }
    }
    if let Some(g) = o.gop { if !(1..=1000).contains(&g) { return Err(e("gop 越界")); } }
    for t in &o.force_keyframes { if !between(*t, 0.0, 86400.0) {
        return Err(e("force_keyframes 时间点越界")); } }
    if ![0, 90, 180, 270].contains(&o.rotate) { return Err(e("rotate 只能是 0/90/180/270")); }
    if !["", "h", "v"].contains(&o.flip.as_str()) { return Err(e("flip 只能是 ''/h/v")); }
    if let Some(l) = o.loudnorm { if !(-70.0..=-5.0).contains(&l) {
        return Err(e("loudnorm 目标 LUFS 必须在 -70~-5")); } }
    if !between(o.fade_in, 0.0, 60.0) || !between(o.fade_out, 0.0, 60.0) {
        return Err(e("淡入淡出时长必须在 0~60 秒")); }
    if let Some(f) = o.frame_at { if !between(f, 0.0, 86400.0) { return Err(e("frame_at 越界")); } }
    if o.frame_step > 0.0 && !(0.1..=3600.0).contains(&o.frame_step) {
        return Err(e("frame_step 越界")); }
    if let Some(h) = &o.hwaccel { if !contains(HWACCELS, h) { return Err(e("hwaccel 不合法")); } }
    if let Some(h) = &o.hls { if h.enabled {
        if !(1.0..=60.0).contains(&h.time) { return Err(e("hls.time 必须在 1~60 秒")); }
        if !["vod", "event"].contains(&h.playlist_type.as_str()) {
            return Err(e("hls.playlist_type 不合法")); }
    } }
    if let Some(q) = &o.eq {
        if !between(q.brightness, -1.0, 1.0) || !between(q.contrast, 0.0, 3.0)
            || !between(q.saturation, 0.0, 3.0) || !between(q.gamma, 0.1, 5.0) {
            return Err(e("eq 参数越界")); }
    }
    for (j, t) in o.texts.iter().enumerate() {
        if t.text.is_empty() || t.text.chars().count() > 500 {
            return Err(e(&format!("texts[{j}].text 长度必须在 1~500"))); }
        if !contains(POSITIONS, &t.position) { return Err(e(&format!("texts[{j}].position 不合法"))); }
        if !(8..=200).contains(&t.fontsize) { return Err(e(&format!("texts[{j}].fontsize 越界"))); }
        if !t.color.chars().all(|c| c.is_ascii_alphanumeric() || "@#.".contains(c)) {
            return Err(e(&format!("texts[{j}].color 不合法"))); }
    }
    for (k, _) in &o.metadata {
        if !k.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
            return Err(e(&format!("metadata 键不合法：{k}"))); }
    }
    if o.reverse && o.duration.unwrap_or(0.0) > 60.0 {
        return Err("倒放会把整段解码进内存，请先用 duration/裁剪把时长限到 60 秒内".into());
    }
    if o.two_pass && o.hwaccel.is_some() {
        return Err("2-pass 与硬件编码不能同时启用".into());
    }
    Ok(())
}

/// 判断 Plan 相对默认值有没有实质改动（P0 零识别自检用）。
pub fn plan_changed(plan: &Plan) -> bool {
    if !plan.segments.is_empty() || !plan.timeline.is_empty() || !plan.overlays.is_empty()
        || !plan.audio_tracks.is_empty() || !plan.custom_filtergraph.is_empty()
        || !plan.outputs.is_empty() || plan.transition != 0.0 || plan.stream_copy
        || plan.main_video.unwrap_or(0) != 0 || plan.backend != "local"
        || plan.cloud_op.is_some() || !plan.cloud_params.is_empty()
        || plan.visualize.as_ref().map(|v| v.enabled).unwrap_or(false) { return true; }
    plan.output.to_json() != Output::default().to_json()
}

