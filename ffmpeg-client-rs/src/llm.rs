//! 把自然语言变成 Plan 的适配层。
//! - RulePlanner：零依赖离线兜底；
//! - OpenAIPlanner：任意 OpenAI-compatible 端点，用 function calling 只输出结构化 JSON。
//! 两个 Planner 共用 CAPABILITIES / UNSUPPORTED_HINTS，绝不假装听懂。
use crate::json::*;
use crate::schema::*;

pub trait Planner {
    fn plan(&self, text: &str, media: &[Json], revision: &str) -> Result<Plan, String>;
}

pub const SYSTEM_PROMPT: &str = r#"你是 FFmpeg 编辑规划器。用户用自然语言描述视频/音频编辑需求，你只输出一个 JSON 计划对象，绝不输出 ffmpeg 命令行，也绝不输出解释文字。

计划对象字段（全部可选，缺省用默认值）：
{
  "sources": [{"path": "素材相对路径", "kind": "video|audio|image|color|testsrc", "start":0, "duration":null}],
  "main_video": 0, "main_audio": 1,
  "segments": [{"source":0,"start":0,"duration":3},{"source":0,"start":8,"duration":4}],
  "timeline": [0,1], "transition": 0.5,
  "audio_tracks": [{"source":2,"volume":0.25,"fade_in":1,"fade_out":2}],
  "overlays": [{"source":3,"position":"bottom-right","opacity":0.5,"scale":"160:-1",
                "keyframes":[{"t":0,"x":0},{"t":5,"x":800}]}],
  "visualize": {"enabled":true,"mode":"waves|spectrum","source":0},
  "stream_copy": false,
  "outputs": [{"path":"1080.mp4","width":1920,"height":1080},{"path":"720.mp4","width":1280,"height":720}],
  "custom_filtergraph": "",
  "backend": "local", "cloud_op": null, "cloud_params": {},
  "output": {
    "path":"out.mp4","format":null,"width":null,"height":null,"fps":null,
    "crop":"W:H:X:Y","resize_mode":"fit","scale_percent":null,"blur_background":false,
    "rotate":0,"flip":"","auto_rotate":true,"duration":null,"volume":null,"speed":null,
    "reverse":false,"subtitles":"","subtitle_offset":0,"subtitle_mode":"burn",
    "loudnorm":null,"fade_in":0,"fade_out":0,
    "eq":{"brightness":0.08,"contrast":1.1,"saturation":1.1,"gamma":1},
    "texts":[{"text":"标题","position":"bottom-left","fontsize":36,"start":0,"end":5}],
    "quality":"high","crf":23,"preset":"medium","tune":null,"video_bitrate":null,
    "max_size_mb":null,"frame_at":null,"image_sequence":false,"frame_step":0,
    "two_pass":false,"hwaccel":null,
    "hls":{"enabled":false,"time":6,"playlist_type":"vod"},
    "metadata":{},"chapters":"","cover":"",
    "force_keyframes":[0,5],"gop":null,"mute":false
  },
  "notes": "一句话说明这个计划做了什么"
}

字段语义（务必按此填，不要发明新字段）：
1. 裁剪一段/多段拼接 → segments。同一素材抽多段写多个 element 各自 start/duration；多个文件合并每个文件一个 element；要淡入淡出再加 transition。
2. 快进/慢放 → output.speed(0.25~4.0)，>2 或 <0.5 会自动串联 atempo。
3. 字幕对齐 → subtitles + subtitle_offset（正=延后，负=提前）+ subtitle_mode。
4. 缩放 → width/height + resize_mode(fit/fill/stretch/none/blur) 或 scale_percent；crop="W:H:X:Y" 在缩放前生效。竖屏模糊背景用 resize_mode="blur"。
5. 水印 → overlays[].position + opacity + scale；keyframes 优先（位移动画）。
6. 压缩质量 → quality(lossless/high/medium/small/tiny) 或 crf、video_bitrate、max_size_mb、tune。
7. 转化格式 → output.path 后缀，支持 mp4/mkv/mov/m4v/webm/avi/ts/gif/m3u8/mp3/wav/m4a/flac/ogg/opus/aiff/png/jpg。只换容器用 stream_copy=true。
8. 音频转视频 → kind=color/image 造画面，或 visualize 画 waves/spectrum。
9. 关键帧：编码 I 帧 → force_keyframes；动画关键帧 → overlays[].keyframes。
10. 背景音乐/混音 → audio_tracks（各轨 volume/fade_in/fade_out），编译器用 amix 混入主音轨。
11. 旋转/翻转 → rotate(0/90/180/270) + flip(h/v)；auto_rotate 默认按素材元数据自动转正。
12. 响度归一化 → loudnorm 给目标 LUFS（如 -16）。
13. 淡入淡出 → fade_in / fade_out 秒数（画面 fade + 音频 afade 同时生效）。
14. 画面文字 → texts[].text/position/fontsize/color/start/end；文本会写进临时文件由 drawtext 读取。
15. 基础调色 → eq 的 brightness(-1~1)/contrast(0~3)/saturation(0~3)/gamma(0.1~5)。
16. 倒放 → reverse=true（同时倒放音频；请配合 duration/裁剪把时长限在 60 秒内）。
17. 提取封面帧 → frame_at 秒数 + 图片后缀的 path；图片序列 → image_sequence=true + frame_step。
18. 多输出/多码率 → outputs[]（最多 8 路，滤镜链共享）。
19. HLS 切片 → hls={"enabled":true,"time":6}，path 用 .m3u8。
20. 2-pass → two_pass=true（仅单输出）；硬件编码 → hwaccel=nvenc/qsv/vaapi（不可用自动回退）。
21. 元数据/章节/封面 → metadata 字典、chapters 指向 ffmetadata 文件、cover 指向图片。
22. 自定义滤镜 → custom_filtergraph 写逗号串联的滤镜，如 "eq=brightness=0.1,unsharp=5:5:1.0"。滤镜名走白名单，不允许分号、方括号、shell 字符。
23. 双模后端 → backend 默认 "local"（本机 FFmpeg，免费同步）。本机做不了的 AI 类需求
    要写 backend="auto" 或 "cloud" 并填 cloud_op（见下方云端清单），cloud_params 可放
    output / resolution / version 等透传参数。没配云端 provider 时 Client 会明确拒绝，
    **绝不静默降级成本地近似**。
24. backend="local" 时不要填 cloud_op；backend="cloud" 时 cloud_op 必填。
25. 云端需求的语义细节别丢 → 原文里的条数 / 时长 / 风格 / 画幅 / 语种 /
    目标轨等尽量填进 cloud_params：clip_count、clip_duration_s、style、
    aspect_ratio、language、stem、target。漏填也没关系，Client 会自动把原文
    （prompt）、本条 notes 与能确定的数字补进 cloud_params；显式填的值优先。

云端专属能力（本机 FFmpeg 做不到，需 backend=auto/cloud + cloud_op）：
super_resolution(超分/画质增强, .mp4) / erase_subtitle(硬字幕/水印擦除, .mp4) /
asr_subtitles(语音转写 SRT, .srt) / separate_voice(人声/背景音分离, .mp3) /
highlights(高光智剪/自动出片, .mp4) / remove_background(图像抠图/背景移除, .png)。

明确不支持（连云端也不做，不要硬凑 Plan，把说明原样写进 unsupported 数组）：
多轨时间线工程 / 实时推流 / 运动追踪 / 集群转码 / 曲线动画编辑器 / AI 补帧插帧。

硬约束：
- 路径一律用工作区内的相对文件名，不要绝对路径，不要 shell 字符。
- 素材信息附在消息里，sources[].path 必须引用其中已有文件名。
- 用户需求若含不支持的能力，输出 {"sources":[],"output":{},"unsupported":["不支持：xxx"],"notes":"..."}，不要生成可执行计划。
- 只是普通闲聊或无法判断时，把原文意图写进 notes，不要编造素材。
"#;

/// function calling 的精简 schema（足够约束模型输出结构化 Plan）。
pub const TOOL_SCHEMA: &str = r#"{"type":"function","function":{"name":"build_video_plan","description":"把自然语言视频/音频编辑需求编译成结构化编辑计划","parameters":{"type":"object","properties":{"sources":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"kind":{"type":"string"},"start":{"type":"number"},"duration":{}},"required":["path"]}},"main_video":{"type":"integer"},"main_audio":{"type":"integer"},"segments":{"type":"array","items":{"type":"object","properties":{"source":{"type":"integer"},"start":{"type":"number"},"duration":{}},"required":["source"]}},"transition":{"type":"number"},"audio_tracks":{"type":"array","items":{"type":"object","properties":{"source":{"type":"integer"},"volume":{"type":"number"},"fade_in":{"type":"number"},"fade_out":{"type":"number"},"start":{"type":"number"},"duration":{}},"required":["source"]}},"overlays":{"type":"array","items":{"type":"object"}},"visualize":{"type":"object"},"stream_copy":{"type":"boolean"},"outputs":{"type":"array","items":{"type":"object"}},"custom_filtergraph":{"type":"string"},"backend":{"type":"string","enum":["local","cloud","auto"]},"cloud_op":{"type":"string","enum":["super_resolution","erase_subtitle","asr_subtitles","separate_voice","highlights","remove_background"]},"cloud_params":{"type":"object","description":"透传给云端 provider 的参数；除 output/resolution/version 外，把条数 clip_count、单段时长 clip_duration_s、风格 style、画幅 aspect_ratio、语种 language、音轨 stem、擦除目标 target 也填上；漏填时 Client 会自动补 prompt/notes 与可确定的数字"},"unsupported":{"type":"array","items":{"type":"string"}},"output":{"type":"object"},"notes":{"type":"string"}},"required":["sources","output"]}}}"#;

pub const FEWSHOTS: &[(&str, &str)] = &[
    ("把 demo.mp3 做成 1080p 黑底视频，在第 5 秒和 12 秒打关键帧",
     r#"{"sources":[{"path":"demo.mp3","kind":"audio"},{"path":"","kind":"color","size":"1920x1080"}],"main_video":1,"main_audio":0,"output":{"path":"out.mp4","force_keyframes":[0,5,12]},"notes":"音频配黑底画面"}"#),
    ("把 a.mp4 的 0~3 秒和 8~12 秒拼起来",
     r#"{"sources":[{"path":"a.mp4","kind":"video"}],"segments":[{"source":0,"start":0,"duration":3},{"source":0,"start":8,"duration":4}],"output":{"path":"cut.mp4","mute":true},"notes":"同素材抽两段硬切拼接"}"#),
    ("字幕 sub.srt 延后 2 秒，做成独立字幕轨",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"output":{"path":"sub.mp4","subtitles":"sub.srt","subtitle_offset":2,"subtitle_mode":"soft"},"notes":"字幕延后并封装为字幕轨"}"#),
    ("加个背景音乐 bgm.mp3，音量归一化到 -16 LUFS",
     r#"{"sources":[{"path":"in.mp4","kind":"video"},{"path":"bgm.mp3","kind":"audio"}],"audio_tracks":[{"source":1,"volume":0.25,"fade_in":1,"fade_out":2}],"output":{"path":"bgm.mp4","loudnorm":-16},"notes":"混音 + 响度归一化"}"#),
    ("画面旋转 90 度，开头淡入 1 秒，结尾淡出 1 秒",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"output":{"path":"rot.mp4","rotate":90,"fade_in":1,"fade_out":1},"notes":"旋转 + 黑场淡入淡出"}"#),
    ("做成 9:16 竖屏，两边加模糊背景",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"output":{"path":"vertical.mp4","width":1080,"height":1920,"resize_mode":"blur"},"notes":"竖屏模糊背景填充"}"#),
    ("同时导出 1080p 和 720p 两个版本",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"outputs":[{"path":"1080.mp4","width":1920,"height":1080},{"path":"720.mp4","width":1280,"height":720}],"notes":"多码率双输出"}"#),
    ("切成 HLS 切片，每片 6 秒",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"output":{"path":"index.m3u8","hls":{"enabled":true,"time":6}},"notes":"HLS VOD 切片"}"#),
    ("把这个视频增强到 1080p，画质修复一下",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"backend":"auto","cloud_op":"super_resolution","cloud_params":{"resolution":"1080p","version":"standard"},"output":{"path":"enhanced.mp4"},"notes":"云端超分（没配 provider 时会明确拒绝，不会静默走本地 scale）"}"#),
    ("把视频里的硬字幕擦掉",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"backend":"cloud","cloud_op":"erase_subtitle","cloud_params":{"version":"pro","output":"clean.mp4"},"output":{"path":"clean.mp4"},"notes":"云端擦字幕"}"#),
    ("剪 3 个 15 秒高光，偏燃向，做成竖屏",
     r#"{"sources":[{"path":"in.mp4","kind":"video"}],"backend":"cloud","cloud_op":"highlights","cloud_params":{"clip_count":3,"clip_duration_s":15,"style":"energetic","aspect_ratio":"9:16"},"output":{"path":"hl.mp4"},"notes":"高光智剪，条数/时长/风格/画幅都透传给 provider"}"#),
    ("给视频做个实时推流到 RTMP",
     r#"{"sources":[],"output":{},"unsupported":["不支持：实时推流"],"notes":"实时推流超出本 Client 范围"}"#),
];

// ---------------------------------------------------------------- OpenAIPlanner

pub struct OpenAIPlanner {
    pub model: String, pub api_key: String, pub base_url: String,
}
impl OpenAIPlanner {
    pub fn from_env() -> Self {
        let model = std::env::var("FFMPEG_LLM_MODEL")
            .or_else(|_| std::env::var("OPENAI_MODEL"))
            .unwrap_or_else(|_| "gpt-4o-mini".into());
        let api_key = std::env::var("FFMPEG_LLM_API_KEY")
            .or_else(|_| std::env::var("OPENAI_API_KEY"))
            .unwrap_or_default();
        let base_url = std::env::var("FFMPEG_LLM_BASE_URL")
            .or_else(|_| std::env::var("OPENAI_BASE_URL"))
            .unwrap_or_else(|_| "https://api.openai.com/v1".into());
        OpenAIPlanner { model, api_key, base_url }
    }

    /// 快捷构造本机 OpenAI-compatible 模型规划器（Ollama / LM Studio / vLLM，无需 API Key）。
    pub fn local(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        OpenAIPlanner {
            model: model.into(),
            api_key: String::new(),
            base_url: base_url.into(),
        }
    }
}
impl Planner for OpenAIPlanner {
    fn plan(&self, text: &str, media: &[Json], revision: &str) -> Result<Plan, String> {
        let skill_md = include_str!("../../SKILL.md");
        let sys_prompt = format!("{SYSTEM_PROMPT}\n\n---\n{skill_md}");
        let mut msgs: Vec<Json> = vec![jobj(vec![("role", jstr("system")),
                                                ("content", jstr(sys_prompt))])];
        for (q, a) in FEWSHOTS {
            msgs.push(jobj(vec![("role", jstr("user")), ("content", jstr(*q))]));
            msgs.push(jobj(vec![("role", jstr("assistant")), ("content", jstr(*a))]));
        }
        let mut user = format!("素材信息：{}\n\n用户需求：{}",
            jarr(media.to_vec()).dump(), text);
        if !revision.is_empty() { user.push_str(&format!("\n\n上一版需要修改：{revision}")); }
        msgs.push(jobj(vec![("role", jstr("user")), ("content", jstr(user))]));

        let body = jobj(vec![
            ("model", jstr(&self.model)),
            ("messages", jarr(msgs)),
            ("temperature", jnum(0.2)),
            ("tools", jarr(vec![parse(TOOL_SCHEMA).unwrap()])),
            ("tool_choice", jobj(vec![
                ("type", jstr("function")),
                ("function", jobj(vec![("name", jstr("build_video_plan"))])),
            ])),
        ]).dump();
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let mut curl_args: Vec<String> = vec![
            "-sS".into(), "--max-time".into(), "90".into(),
            "-H".into(), "Content-Type: application/json".into(),
        ];
        if !self.api_key.is_empty() {
            curl_args.push("-H".into());
            curl_args.push(format!("Authorization: Bearer {}", self.api_key));
        }
        curl_args.push("-d".into());
        curl_args.push(body);
        curl_args.push(url);
        let out = std::process::Command::new("curl").args(&curl_args).output()
            .map_err(|e| format!("调用 curl 失败（接 LLM 需要系统 curl）：{e}"))?;
        if !out.status.success() {
            return Err(format!("LLM 请求失败：{}", String::from_utf8_lossy(&out.stderr)));
        }
        let resp = parse(&String::from_utf8_lossy(&out.stdout))
            .map_err(|e| format!("LLM 响应不是 JSON：{e}"))?;
        let msg = resp.get("choices")
            .and_then(|c| c.arr().first())
            .and_then(|c| c.get("message")).cloned().unwrap_or(jnull());
        let mut raw = msg.get("tool_calls").and_then(|t| t.arr().first())
            .and_then(|t| t.get("function")).and_then(|f| f.get("arguments"))
            .and_then(|a| a.as_str()).unwrap_or("").to_string();
        if raw.is_empty() { raw = msg.get("content").and_then(|c| c.as_str()).unwrap_or("").to_string(); }
        if raw.is_empty() { return Err("LLM 没有返回计划内容".into()); }
        let j = extract_object(&raw)?;
        let mut plan = Plan::from_json(&j);
        // 兜底：模型没填 cloud_op 时按原文补上，并把「本机做不了但云端能做」
        // 的描述从硬拒绝里摘掉（与 Python 版 OpenAIPlanner 对等）
        let cloud_op = plan.cloud_op.clone().or_else(|| detect_cloud_op(text));
        if let Some(op) = &cloud_op {
            if plan.cloud_op.is_none() {
                plan.cloud_op = Some(op.clone());
                if plan.backend == "local" { plan.backend = "auto".into(); }
            }
            plan.unsupported.retain(|u| !CLOUD_ROUTED_UNSUPPORTED.contains(&u.as_str()));
        }
        let hard = detect_unsupported_routed(text, cloud_op.as_deref());
        for h in hard { if !plan.unsupported.contains(&h) { plan.unsupported.push(h); } }
        if plan.recognized.is_empty() { plan.recognized = detect_intents(text); }
        if plan.cloud_op.is_some() {
            plan.cloud_params = merge_cloud_params(
                &capture_cloud_context(text, &plan.notes, plan.cloud_op.as_deref()),
                &plan.cloud_params);
        }
        Ok(plan)
    }
}

// ---------------------------------------------------------------- 规则版工具

fn low(s: &str) -> String { s.to_lowercase() }
fn has_any(t: &str, kws: &[&str]) -> bool {
    let l = low(t); kws.iter().any(|k| l.contains(&low(k)))
}
fn remove_all(src: &str, words: &[&str]) -> String {
    let mut s = src.to_string();
    for w in words {
        loop {
            let l = low(&s);
            match l.find(&low(w)) {
                Some(p) => { s.replace_range(p..p + w.len(), " "); }
                None => break,
            }
        }
    }
    s
}

/// 扫描字符串里所有数字，返回 (值, 起始字节, 结束字节)。
fn numbers(src: &str) -> Vec<(f64, usize, usize)> {
    let b = src.as_bytes();
    let mut out = vec![]; let mut i = 0;
    while i < b.len() {
        if (b[i] as char).is_ascii_digit() {
            let st = i;
            while i < b.len() && (b[i] as char).is_ascii_digit() { i += 1; }
            if i < b.len() && b[i] == b'.' && i + 1 < b.len() && (b[i+1] as char).is_ascii_digit() {
                i += 1;
                while i < b.len() && (b[i] as char).is_ascii_digit() { i += 1; }
            }
            out.push((src[st..i].parse().unwrap_or(0.0), st, i));
        } else {
            let ch = src[i..].chars().next().unwrap(); i += ch.len_utf8();
        }
    }
    out
}
fn first_num(src: &str) -> Option<f64> { numbers(src).first().map(|x| x.0) }
fn after_num(src: &str, kw: &str) -> Option<f64> {
    let l = low(src); let p = l.find(&low(kw))?;
    numbers(&src[p + kw.len()..]).first().map(|x| x.0)
}
/// 匹配 "0~3 秒" / "8-12秒" / "2到5秒" 这类区间。
fn ranges(src: &str) -> Vec<(f64, f64)> {
    let ns = numbers(src);
    let mut out = vec![];
    for w in ns.windows(2) {
        let between = src[w[0].2..w[1].1].trim();
        let after = src[w[1].2..].trim_start();
        if ["~", "-", "—", "到", "至"].contains(&between) && after.starts_with('秒') {
            if w[1].0 > w[0].0 { out.push((w[0].0, w[1].0)); }
        }
    }
    out
}
fn pick_output(t: &str) -> String {
    // 与 Python 版一致：只有「输出/保存为/生成/导出」后面紧跟的文件名才算产物名，
    // 否则会把「把 t.mp3 做成视频」里的素材名误当成输出。
    for kw in ["输出", "保存为", "生成", "导出"] {
        if let Some(p) = t.find(kw) {
            let tail = &t[p + kw.len()..];
            for tok in tail.split(|c: char| c.is_whitespace() || "，,。;；:：".contains(c)).take(3) {
                let tok = tok.trim();
                if let Some(q) = tok.rfind('.') {
                    let ext = &tok[q + 1..];
                    if !ext.is_empty() && ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric())
                        && q > 0 { return tok.to_string(); }
                }
            }
        }
    }
    "out.mp4".into()
}
/// 只取后面跟着「秒」的数字（关键帧时间点用），避免把 720p / t.mp3 里的数字算进来。
fn numbers_before_seconds(src: &str) -> Vec<f64> {
    numbers(src).iter().filter_map(|(v, _, e)| {
        let after = src[*e..].trim_start();
        if after.starts_with('秒') { Some(*v) } else { None }
    }).collect()
}
fn cn_digit(c: char) -> Option<i64> {
    Some(match c {
        '零' | '〇' => 0, '一' => 1, '二' | '两' => 2, '三' => 3, '四' => 4,
        '五' => 5, '六' => 6, '七' => 7, '八' => 8, '九' => 9,
        _ => return None,
    })
}
fn parse_cn_or_ascii_int(token: &str) -> Option<i64> {
    let s = token.trim();
    if s.is_empty() { return None; }
    if s.chars().all(|c| c.is_ascii_digit()) { return s.parse().ok(); }
    let mut total = 0i64;
    let mut num = 0i64;
    for c in s.chars() {
        if let Some(d) = cn_digit(c) { num = d; }
        else if c == '十' { total += if num == 0 { 1 } else { num } * 10; num = 0; }
        else if c == '百' { total += if num == 0 { 1 } else { num } * 100; num = 0; }
        else if c == '千' { total += if num == 0 { 1 } else { num } * 1000; num = 0; }
        else { return None; }
    }
    Some(total + num)
}
fn parse_rotate_degrees(t: &str) -> Option<i64> {
    let p = t.find("旋转").or_else(|| t.find("转"))?;
    let tail = &t[p..];
    let after_kw = if tail.starts_with("旋转") { &tail["旋转".len()..] }
        else if tail.starts_with('转') { &tail['转'.len_utf8()..] }
        else { tail };
    let after_kw = after_kw.trim_start();
    let deg_at = after_kw.find('度')?;
    parse_cn_or_ascii_int(after_kw[..deg_at].trim())
}
fn quoted_text(t: &str) -> Option<String> {
    for q in ['"', '“', '\''] {
        let close = if q == '“' { '”' } else { q };
        if let Some(a) = t.find(q) {
            if let Some(b) = t[a + q.len_utf8()..].find(close) {
                let s = &t[a + q.len_utf8()..a + q.len_utf8() + b];
                if !s.is_empty() && s.chars().count() <= 100 { return Some(s.to_string()); }
            }
        }
    }
    None
}
fn find_subtitle_file(t: &str) -> Option<String> {
    for tok in t.split_whitespace() {
        let x = tok.trim_matches(|c: char| "，,。;；:：()（）\"'".contains(c));
        let l = low(x);
        if l.ends_with(".srt") || l.ends_with(".ass") || l.ends_with(".vtt") {
            return Some(x.to_string());
        }
    }
    None
}
fn find_named_file(t: &str, exts: &[&str]) -> Option<String> {
    for tok in t.split_whitespace() {
        let x = tok.trim_matches(|c: char| "，,。;；:：()（）\"'".contains(c));
        if exts.iter().any(|e| low(x).ends_with(e)) { return Some(x.to_string()); }
    }
    None
}

const AUDIO_EXT: &[&str] = &[".mp3", ".wav", ".m4a", ".flac", ".aac", ".ogg", ".opus", ".wma"];
const IMAGE_EXT: &[&str] = &[".png", ".jpg", ".jpeg", ".webp", ".bmp", ".gif"];
const VIDEO_EXT: &[&str] = &[".mp4", ".mov", ".mkv", ".webm", ".avi", ".flv", ".m4v", ".ts"];
const SUB_EXT: &[&str] = &[".srt", ".ass", ".vtt"];
const FORMATS: &[&str] = &["mp4", "webm", "mkv", "mov", "m4v", "avi", "ts", "gif", "m3u8",
                            "mp3", "wav", "m4a", "flac", "ogg", "opus", "aiff", "png", "jpg"];

pub struct RulePlanner;
impl Planner for RulePlanner {
    fn plan(&self, text: &str, media: &[Json], _revision: &str) -> Result<Plan, String> {
        let t = text.trim();
        let cloud_op = detect_cloud_op(t);
        let hard = detect_unsupported_routed(t, cloud_op.as_deref());
        if !hard.is_empty() {
            let mut p = Plan::default();
            p.unsupported = hard.clone();
            p.notes = format!("不支持：{}", hard.join("、"));
            return Ok(p);
        }

        let mut files: Vec<String> = media.iter()
            .filter_map(|m| m.get("path").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .filter(|f| !SUB_EXT.iter().any(|e| low(f).ends_with(e))).collect();
        let mentioned: Vec<String> = files.iter().filter(|f| t.contains(f.as_str())).cloned().collect();
        if !mentioned.is_empty() {
            let mut keep: Vec<String> = mentioned.clone();
            if has_any(t, &["水印", "角标", "背景图", "封面", "图片", "logo"]) {
                for f in &files { if IMAGE_EXT.iter().any(|e| low(f).ends_with(e)) { keep.push(f.clone()); } }
            }
            if !keep.iter().any(|f| VIDEO_EXT.iter().any(|e| low(f).ends_with(e))) {
                if let Some(v) = files.iter().find(|f| VIDEO_EXT.iter().any(|e| low(f).ends_with(e))) {
                    keep.push(v.clone());
                }
            }
            keep.sort(); keep.dedup();
            files.retain(|f| keep.contains(f));
        }
        if files.is_empty() { return Err("没有可用素材，请先用 client.add_media() 添加文件".into()); }

        let mut sources: Vec<Source> = files.iter().map(|f| {
            let l = low(f);
            let kind = if AUDIO_EXT.iter().any(|e| l.ends_with(e)) { "audio" }
                else if IMAGE_EXT.iter().any(|e| l.ends_with(e)) { "image" } else { "video" };
            Source::new(f, kind)
        }).collect();

        let mut out = Output::default();
        out.path = pick_output(t);
        let mut plan = Plan { sources: sources.clone(), output: out.clone(), ..Default::default() };
        let mut rec: Vec<String> = vec![];
        let add = |r: &mut Vec<String>, s: &str| {
            if !r.contains(&s.to_string()) { r.push(s.to_string()); }
        };

        // ---- v0.4 双模：云端专属能力走 backend=auto + cloud_op
        if let Some(op) = &cloud_op {
            plan.backend = "auto".into();
            plan.cloud_op = Some(op.clone());
            let mut params: Vec<(String, Json)> = vec![];
            if let Some((v, _, _)) = numbers(t).iter()
                .find(|(v, _, _)| *v == 1080.0 || *v == 720.0 || *v == 480.0) {
                params.push(("resolution".into(), jstr(format!("{}p", *v as i64))));
            }
            if has_any(t, &["精细化", "pro", "无痕"]) {
                params.push(("version".into(), jstr("pro")));
            }
            plan.cloud_params = params;
            if out.path == "out.mp4" {
                let suffix = cloud_output_suffix(op).unwrap_or("mp4");
                out.path = format!("cloud_{op}.{suffix}");
                plan.output.path = out.path.clone();
            }
            add(&mut rec, &format!("cloud_{op}"));
        }

        let audio_idx = sources.iter().position(|s| s.kind == "audio");
        let video_idx = sources.iter().position(|s| s.kind == "video");
        let image_idx = sources.iter().position(|s| s.kind == "image");
        let by_path = |f: &str| -> bool {
            media.iter().any(|m| m.get("path").and_then(|v| v.as_str()) == Some(f)
                && m.get("has_audio").map(|v| v.b_or(false)).unwrap_or(false))
        };
        let vid_with_audio = sources.iter().position(|s| s.kind == "video" && by_path(&s.path));
        plan.main_audio = if vid_with_audio.is_some() { None } else { audio_idx.map(|x| x as i64) };

        // ---- 音频转视频 / 可视化
        if has_any(t, &["频谱", "spectrum", "波形", "wave", "可视化"]) {
            if let Some(ai) = audio_idx {
                plan.visualize = Some(Visualize {
                    enabled: true,
                    mode: if has_any(t, &["频谱", "spectrum"]) { "spectrum" } else { "waves" }.into(),
                    size: if has_any(t, &["竖屏", "抖音", "9:16"]) { "1080x1920" } else { "1920x1080" }.into(),
                    source: ai as i64, ..Default::default()
                });
                plan.notes = "音频可视化生成视频".into();
                add(&mut rec, "audio_to_video");
            }
        } else if audio_idx.is_some() && video_idx.is_none() {
            let bg_is_image = image_idx.is_some() && has_any(t, &["背景图", "封面", "图片"]);
            let mut s = Source::new("", if bg_is_image { "image" } else { "color" });
            if bg_is_image { s.path = sources[image_idx.unwrap()].path.clone(); }
            sources.push(s);
            plan.main_video = Some((sources.len() - 1) as i64);
            plan.notes = "音频配静态画面合成视频".into();
            add(&mut rec, "audio_to_video");
        }
        plan.sources = sources.clone();

        // ---- 空间裁剪
        if let Some(p) = t.find("画面裁剪").or_else(|| t.find("裁剪画面")).or_else(|| t.find("裁掉")) {
            let nums = numbers(&t[p..]);
            if nums.len() >= 4 {
                let v: Vec<i64> = nums.iter().take(4).map(|x| x.0 as i64).collect();
                out.crop = Some(format!("{}:{}:{}:{}", v[0], v[1], v[2], v[3]));
                add(&mut rec, "resize");
            }
        }

        // ---- 时间裁剪 / 拼接
        let t_cut = remove_all(t, &["延后", "延迟", "推迟", "提前", "对齐到"]);
        let rs = ranges(&t_cut);
        if !rs.is_empty() && video_idx.is_some() {
            plan.segments = rs.iter().map(|(a, b)| Segment {
                source: video_idx.unwrap() as i64, start: *a, duration: Some(b - a) }).collect();
            plan.notes = "按时间区间抽取片段并拼接".into();
            add(&mut rec, "cut_join");
            if has_any(t, &["转场", "渐变"]) { plan.transition = 0.5; add(&mut rec, "transition"); }
        } else if has_any(t, &["拼接", "拼起来", "合并", "合起来", "接上", "接起来", "连起来", "连上"]) {
            let vids: Vec<i64> = sources.iter().enumerate()
                .filter(|(_, s)| s.kind == "video").map(|(i, _)| i as i64).collect();
            if vids.len() >= 2 {
                plan.segments = vids.iter().map(|i| Segment { source: *i, ..Default::default() }).collect();
                if has_any(t, &["转场", "渐变"]) { plan.transition = 0.5; add(&mut rec, "transition"); }
                plan.notes = "多个视频素材拼接".into();
                add(&mut rec, "cut_join");
            } else {
                plan.warnings.push("检测到拼接意图，但视频素材不足两个；请先 add_media 添加其它片段".into());
            }
        } else {
            let mut seg: Option<Segment> = None;
            if has_any(&t_cut, &["从", "第"]) && has_any(&t_cut, &["秒开始", "秒起", "秒到", "秒至", "截取", "保留", "取"]) {
                let ns = numbers(&t_cut);
                if ns.len() >= 2 && video_idx.is_some() {
                    seg = Some(Segment { source: video_idx.unwrap() as i64,
                        start: ns[0].0, duration: Some(ns[1].0) });
                }
            } else if has_any(&t_cut, &["前", "截取", "保留", "只取"]) {
                if let Some(n) = after_num(&t_cut, "前").or_else(|| after_num(&t_cut, "截取"))
                    .or_else(|| after_num(&t_cut, "保留")) {
                    out.duration = Some(n);
                    if let Some(vi) = video_idx {
                        seg = Some(Segment { source: vi as i64, start: 0.0, duration: Some(n) });
                    }
                }
            }
            if let Some(s) = seg {
                plan.segments = vec![s];
                if plan.notes.is_empty() { plan.notes = "裁剪一段".into(); }
                add(&mut rec, "cut_join");
            }
        }
        if plan.main_video.is_none() { plan.main_video = Some(video_idx.unwrap_or(0) as i64); }

        // ---- 关键帧
        if has_any(t, &["关键帧", "i 帧"]) {
            let mut times: Vec<f64> = numbers_before_seconds(&remove_all(t, &["前", "时长", "共", "截取"]));
            times.retain(|x| *x <= 3600.0);
            if has_any(t, &["移动", "平移", "滑动", "位移", "动画", "推镜", "从左到右"]) {
                let mut kfs = vec![Keyframe { t: 0.0, x: Some(0.0), y: Some(0.0) }];
                for (i, x) in times.iter().skip(1).enumerate() {
                    kfs.push(Keyframe { t: *x, x: Some(200.0 * (i + 1) as f64),
                                       y: Some(100.0 * (i + 1) as f64) });
                }
                plan.overlays.push(Overlay { source: image_idx.unwrap_or(0) as i64,
                    keyframes: kfs, ..Default::default() });
                plan.notes = "动画关键帧位移插值".into();
            } else {
                let mut kf: Vec<f64> = vec![0.0];
                kf.extend(times); kf.sort_by(|a, b| a.partial_cmp(b).unwrap()); kf.dedup();
                out.force_keyframes = kf;
                plan.notes = "指定时间点强制编码 I 帧".into();
            }
            add(&mut rec, "keyframe");
        }

        // ---- 缩放 / 分辨率 / 模糊背景
        if has_any(t, &["1080p", "1080 p"]) {
            out.width = Some(1080); out.height = Some(1920);
            if !has_any(t, &["竖屏", "9:16"]) { out.width = Some(1920); out.height = Some(1080); }
            add(&mut rec, "resize");
        } else if has_any(t, &["720p", "720 p"]) {
            out.width = Some(720); out.height = Some(1280);
            if !has_any(t, &["竖屏", "9:16"]) { out.width = Some(1280); out.height = Some(720); }
            add(&mut rec, "resize");
        }
        if has_any(t, &["竖屏", "9:16", "模糊背景", "两边加模糊", "填充模糊"]) {
            if out.width.is_none() { out.width = Some(1080); out.height = Some(1920); }
            out.blur_background = true; out.resize_mode = "blur".into();
            add(&mut rec, "resize"); add(&mut rec, "blur_bg");
        }
        if has_any(t, &["放大", "缩放到", "缩放至", "缩小到", "缩到", "缩为", "缩放"]) {
            // 数字后面不能紧跟字母（否则 "720p" 会被当成 72000%）
            let kws = ["缩放到", "缩放至", "缩小到", "缩到", "缩为", "放大", "缩放"];
            for kw in kws {
                if let Some(p0) = t.find(kw) {
                    let tail = &t[p0 + kw.len()..];
                    if let Some((v, _, e)) = numbers(tail).first().copied() {
                        let after = tail[e..].trim_start();
                        if after.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) { continue; }
                        let unit_pct = t.contains('%') || t.contains('％');
                        let unit_x = t.contains('倍');
                        out.scale_percent = Some(if unit_x { v * 100.0 } else if unit_pct { v }
                            else if v < 4.0 { v * 100.0 } else { v });
                        add(&mut rec, "resize");
                        break;
                    }
                }
            }
        }
        if has_any(t, &["铺满", "不留黑边", "裁切填充", "充满"]) {
            out.resize_mode = "fill".into(); add(&mut rec, "resize");
        } else if has_any(t, &["拉伸", "强制拉伸", "不顾比例"]) {
            out.resize_mode = "stretch".into(); add(&mut rec, "resize");
        } else if has_any(t, &["保持原尺寸", "不缩放"]) {
            out.resize_mode = "none".into(); add(&mut rec, "resize");
        }
        if let Some(p) = low(t).find("fps") {
            if let Some(n) = numbers(&t[..p]).last() { out.fps = Some(n.0 as i64); }
        }

        // ---- 旋转 / 翻转
        if t.contains("度") && (t.contains("旋转") || t.contains("转")) {
            if let Some(d0) = parse_rotate_degrees(t) {
                let d = d0 % 360;
                out.rotate = [0, 90, 180, 270].iter()
                    .min_by_key(|x| (**x as i64 - d).abs()).copied().unwrap_or(0);
                add(&mut rec, "rotate");
            }
        } else if has_any(t, &["转正", "旋转过来", "横过来了"]) {
            out.rotate = 90; add(&mut rec, "rotate");
        }
        if has_any(t, &["镜像", "水平翻转", "左右翻转"]) { out.flip = "h".into(); add(&mut rec, "rotate"); }
        else if has_any(t, &["垂直翻转", "上下翻转"]) { out.flip = "v".into(); add(&mut rec, "rotate"); }

        // ---- BGM / 混音
        if has_any(t, &["背景音乐", "bgm", "配乐", "混音", "音轨叠加", "两段音频"]) {
            let mut cands: Vec<usize> = sources.iter().enumerate()
                .filter(|(i, s)| s.kind == "audio" && Some(*i) != audio_idx)
                .map(|(i, _)| i).collect();
            if cands.is_empty() { if let Some(a) = audio_idx { cands.push(a); } }
            for ci in cands.iter().take(2) {
                let vol = if has_any(t, &["声音小", "音量小"]) { 0.15 } else { 0.25 };
                plan.audio_tracks.push(AudioTrack { source: *ci as i64, volume: vol,
                    fade_in: 1.0, fade_out: 1.0, ..Default::default() });
            }
            if !plan.audio_tracks.is_empty() { add(&mut rec, "audio_mix"); }
            if audio_idx.is_some() && video_idx.is_some() && plan.main_audio == audio_idx.map(|x| x as i64) {
                plan.main_audio = Some(video_idx.unwrap() as i64);
            }
        }

        // ---- 响度归一化
        if let Some(p) = low(t).find("lufs") {
            if let Some(n) = numbers(&t[..p]).last() { out.loudnorm = Some(-n.0.abs()); }
            add(&mut rec, "loudnorm");
        } else if has_any(t, &["响度", "音量归一化", "音量统一", "音量标准化"]) {
            out.loudnorm = Some(-16.0); add(&mut rec, "loudnorm");
        }

        // ---- 黑场淡入淡出（别把片段间转场误当片头片尾）
        let fade_n = after_num(t, "淡入").or_else(|| after_num(t, "淡出")).unwrap_or(1.0);
        if has_any(t, &["黑场", "片头"]) || (t.contains("开头") && t.contains("淡入"))
            || (t.contains("淡入") && t.contains("起始")) {
            out.fade_in = fade_n; add(&mut rec, "fade");
        }
        if has_any(t, &["黑场", "片尾"]) || (t.contains("结尾") && t.contains("淡出"))
            || (t.contains("淡出") && t.contains("结束")) {
            out.fade_out = fade_n; add(&mut rec, "fade");
        }

        // ---- 调色
        if has_any(t, &["调亮", "调暗", "亮度", "对比度", "饱和度", "调色"]) {
            let mut e = EqSettings::default();
            if has_any(t, &["调亮", "亮一点", "提亮"]) { e.brightness = 0.08; }
            if has_any(t, &["调暗", "暗一点"]) { e.brightness = -0.08; }
            if has_any(t, &["对比度", "对比"]) { e.contrast = 1.15; }
            if has_any(t, &["饱和度", "鲜艳"]) { e.saturation = 1.2; }
            out.eq = Some(e); add(&mut rec, "eq");
        }

        // ---- 画面文字
        if let Some(s) = quoted_text(t) {
            if has_any(t, &["写", "加", "打上", "标题", "文字"]) {
                let pos = if has_any(t, &["居中", "中间"]) { "center" } else { "bottom-left" };
                out.texts.push(TextOverlay { text: s, position: pos.into(),
                    fontsize: 36, ..Default::default() });
                add(&mut rec, "text");
            }
        } else if has_any(t, &["加标题", "加文字", "写一行", "画面文字"]) {
            out.texts.push(TextOverlay { text: "标题".into(), position: "center".into(),
                fontsize: 42, ..Default::default() });
            add(&mut rec, "text");
        }

        // ---- 倒放：按素材真实时长限长
        if has_any(t, &["倒放", "倒带", "反向播放"]) {
            out.reverse = true;
            let src_dur = video_idx.and_then(|vi| media.iter()
                .find(|m| m.get("path").and_then(|v| v.as_str()) == Some(sources[vi].path.as_str()))
                .and_then(|m| m.get("duration_s")).and_then(|v| v.as_f64()))
                .unwrap_or(5.0);
            let cap = src_dur.min(60.0);
            if out.duration.map(|d| d > cap).unwrap_or(true) { out.duration = Some(cap); }
            if let Some(vi) = video_idx {
                if plan.segments.is_empty() {
                    plan.segments = vec![Segment { source: vi as i64, start: 0.0,
                        duration: out.duration }];
                }
            }
            add(&mut rec, "reverse");
        }

        // ---- 封面帧 / 图片序列
        let t_frame = remove_all(t, &["关键帧", "I 帧", "GOP"]);
        if has_any(&t_frame, &["封面", "截图", "缩略图", "截一张"]) || t_frame.contains("第") && t_frame.contains("帧") {
            out.frame_at = Some(numbers(&t_frame).first().map(|x| x.0).unwrap_or(1.0));
            out.path = "cover.png".into();
            add(&mut rec, "frame");
        } else if has_any(t, &["图片序列", "帧序列", "导出帧"])
            || (has_any(t, &["每隔", "每"]) && t.contains("帧")) {
            out.image_sequence = true;
            out.frame_step = first_num(t).unwrap_or(1.0);
            out.path = "frame_%04d.png".into();
            add(&mut rec, "frame");
        }

        // ---- 水印
        if has_any(t, &["水印", "角标"]) {
            if let Some(ii) = image_idx {
                let pos = if has_any(t, &["右下角"]) { Some("bottom-right") }
                    else if has_any(t, &["右上角"]) { Some("top-right") }
                    else if has_any(t, &["左上角"]) { Some("top-left") }
                    else if has_any(t, &["左下角"]) { Some("bottom-left") }
                    else if has_any(t, &["居中", "中间"]) { Some("center") } else { None };
                let opacity = if let Some(n) = after_num(t, "透明度") { Some((n / 100.0).clamp(0.0, 1.0)) }
                    else if t.contains("半透明") { Some(0.5) } else { None };
                plan.overlays.push(Overlay { source: ii as i64, position: pos.map(|x| x.into()),
                    opacity, scale: Some("160:-1".into()), ..Default::default() });
                plan.notes = format!("{} + 图片水印", plan.notes);
                add(&mut rec, "watermark");
            }
        }

        // ---- 字幕
        if let Some(f) = find_subtitle_file(t) { out.subtitles = f; add(&mut rec, "subtitle"); }
        if has_any(t, &["软字幕", "独立字幕轨", "不要烧录", "字幕流"]) {
            out.subtitle_mode = "soft".into(); add(&mut rec, "subtitle");
        }
        if has_any(t, &["延后", "延迟", "推迟", "提前", "对齐到"]) && t.contains("秒") {
            let v = first_num(t).unwrap_or(0.0);
            out.subtitle_offset = if t.contains("提前") { -v } else { v };
            add(&mut rec, "subtitle");
        }

        // ---- 变速
        let t_speed = remove_all(&t_cut, &["放大", "缩小", "缩到", "缩为", "缩放"]);
        let mut speed: Option<f64> = None;
        for kw in ["倍速", "x", "X", "倍"] {
            if let Some(p) = low(&t_speed).find(&low(kw)) {
                if let Some(n) = numbers(&t_speed[..p]).last() {
                    if has_any(&t_speed, &["快进", "加速", "快放", "慢放", "放慢", "慢动作", "减速", "慢速"])
                        || kw == "倍速" { speed = Some(n.0); break; }
                }
            }
        }
        if speed.is_none() {
            if has_any(&t_speed, &["慢放", "放慢", "慢动作", "减速", "慢速"]) { speed = Some(0.5); }
            else if has_any(&t_speed, &["快进", "加速", "快放"]) { speed = Some(2.0); }
        }
        if let Some(s) = speed {
            out.speed = Some(s.clamp(0.25, 4.0)); add(&mut rec, "speed");
        }

        // ---- 音量 / 静音
        if has_any(t, &["静音", "去掉声音", "无声"]) { out.mute = true; }
        if let Some(n) = after_num(t, "音量") {
            out.volume = Some(if n > 5.0 { n / 100.0 } else { n });
        }

        // ---- 质量 / 码率 / 体积
        for (kws, q) in [
            (vec!["无损", "最高质量", "极致画质"], "lossless"),
            (vec!["高画质", "高质量", "画质好"], "high"),
            (vec!["小体积", "省空间", "尽量小", "压小"], "small"),
            (vec!["极致压缩", "最小体积", "极限压缩"], "tiny"),
        ] {
            if has_any(t, &kws) { out.quality = Some(q.into()); add(&mut rec, "quality"); break; }
        }
        if let Some(n) = after_num(t, "crf") { out.crf = n as i64; add(&mut rec, "quality"); }
        if has_any(t, &["码率"]) {
            if let Some((v, _, e)) = numbers(t).last().copied() {
                let unit = match t[e..].trim_start().chars().next() {
                    Some('m') | Some('M') => "M", _ => "k",
                };
                out.video_bitrate = Some(format!("{}{unit}", num_simple(v)));
                add(&mut rec, "quality");
            }
        }
        if has_any(t, &["压缩到", "不超过", "限制在", "小于"]) && low(t).contains("mb") {
            if let Some(n) = first_num(t) { out.max_size_mb = Some(n); add(&mut rec, "quality"); }
        }
        for (tune, kws) in [
            ("animation", vec!["动画", "卡通"]), ("film", vec!["电影"]),
            ("grain", vec!["胶片颗粒"]), ("stillimage", vec!["静态画面", "幻灯片"]),
        ] {
            if has_any(t, &kws) { out.tune = Some(tune.into()); add(&mut rec, "quality"); break; }
        }

        // ---- 多输出 / 多码率
        if has_any(t, &["两个版本", "多码率", "多个输出", "同时导出"])
            || (t.contains("1080p") && t.contains("720p")) {
            plan.outputs = vec![
                Output { path: "1080.mp4".into(), width: Some(1920), height: Some(1080),
                    mute: out.mute, ..Default::default() },
                Output { path: "720.mp4".into(), width: Some(1280), height: Some(720),
                    mute: out.mute, ..Default::default() },
            ];
            add(&mut rec, "multi_output");
        }

        // ---- HLS / 2-pass / 硬件编码 / 元数据
        if has_any(t, &["hls", "切片", "m3u8"]) {
            let tm = after_num(t, "每片").or_else(|| after_num(t, "每")).unwrap_or(6.0);
            out.hls = Some(HLSConfig { enabled: true, time: tm, ..Default::default() });
            out.path = "index.m3u8".into();
            add(&mut rec, "format");
        }
        if has_any(t, &["2-pass", "两遍", "二次编码", "two pass"]) {
            out.two_pass = true; add(&mut rec, "two_pass");
        }
        if has_any(t, &["nvenc", "qsv", "vaapi", "硬件编码", "gpu", "显卡"]) && !out.two_pass {
            let l = low(t);
            out.hwaccel = Some(if l.contains("nvenc") { "nvenc" }
                else if l.contains("qsv") { "qsv" }
                else if l.contains("vaapi") { "vaapi" } else { "nvenc" }.into());
            add(&mut rec, "hwaccel");
        } else if has_any(t, &["nvenc", "qsv", "vaapi", "硬件编码", "gpu", "显卡"]) {
            plan.warnings.push("2-pass 与硬件编码互斥，已保留 2-pass、忽略硬件编码".into());
        }
        if let Some(p) = t.find("标题") {
            let rest = &t[p..];
            let off = rest.char_indices().find(|(_, c)| *c == ':' || *c == '：')
                .map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
            if off > 0 {
                let v: String = rest[off..].split(|c: char| c.is_whitespace() || "，,。".contains(c))
                    .next().unwrap_or("").to_string();
                if !v.is_empty() { out.metadata.push(("title".into(), v)); add(&mut rec, "metadata"); }
            }
        }
        if has_any(t, &["章节"]) {
            if let Some(f) = find_named_file(t, &[".txt"]) { out.chapters = f; add(&mut rec, "metadata"); }
        }

        // ---- P3 自定义滤镜 / 降噪锐化
        if has_any(t, &["自定义滤镜", "filtergraph"]) {
            if let Some(p) = t.find(":").or_else(|| t.find("：")) {
                let g = t[p + 1..].trim().trim_matches(|c: char| "\"'“” ".contains(c));
                if !g.is_empty() { plan.custom_filtergraph = g.to_string(); add(&mut rec, "custom_filter"); }
            }
        }
        if plan.custom_filtergraph.is_empty() {
            let mut bits = vec![];
            if has_any(t, &["降噪", "去噪", "噪点", "画面颗粒"]) { bits.push("hqdn3d"); }
            if has_any(t, &["锐化", "加锐", "磨皮"]) { bits.push("unsharp=5:5:0.8"); }
            if !bits.is_empty() { plan.custom_filtergraph = bits.join(","); add(&mut rec, "denoise"); }
        }

        // ---- 格式转换
        let has_explicit_name = pick_output(t) != "out.mp4";
        let lt = low(t);
        // 「转成 webm」和「转成webm」都要命中
        let lt_compact: String = lt.chars().filter(|c| !c.is_whitespace()).collect();
        for f in FORMATS {
            let pats = [format!("转成{f}"), format!("转为{f}"), format!("导出为{f}"),
                        format!("输出为{f}"), format!("保存为{f}")];
            if pats.iter().any(|p| lt.contains(p) || lt_compact.contains(p)) {
                if !has_explicit_name { out.path = format!("out.{f}"); }
                add(&mut rec, "format"); break;
            }
        }
        if has_any(t, &["不重编码", "无损转封装", "直接换后缀"]) {
            plan.stream_copy = true; add(&mut rec, "format");
        }

        // ---- P0：识别率自检
        rec.sort(); rec.dedup();
        plan.recognized = rec.clone();
        plan.output = out;
        if !plan_changed(&plan) {
            let detected = detect_intents(t);
            let hint = if detected.is_empty() { String::new() }
                else { format!("（命中：{}）", detected[..detected.len().min(4)].join("、")) };
            plan.warnings.push(format!(
                "离线规则版没识别到具体编辑意图{hint}；请改用 --llm 接真实模型，或换更明确的字段式描述"));
        }
        if plan.notes.is_empty() {
            plan.notes = if plan.recognized.is_empty() {
                "未识别到具体编辑意图，请换更明确的说法或启用 --llm".into()
            } else { format!("识别到：{}", plan.recognized.join("、")) };
        }
        // v0.4.1：把原文与可确定的语义一并交给 provider，显式值优先
        if plan.cloud_op.is_some() {
            plan.cloud_params = merge_cloud_params(
                &capture_cloud_context(t, &plan.notes, plan.cloud_op.as_deref()),
                &plan.cloud_params);
        }
        Ok(plan)
    }
}

fn num_simple(v: f64) -> String {
    if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") }
}

pub fn planner_from_env() -> Box<dyn Planner> {
    if std::env::var("OPENAI_API_KEY").map(|s| !s.is_empty()).unwrap_or(false) {
        Box::new(OpenAIPlanner::from_env())
    } else { Box::new(RulePlanner) }
}
