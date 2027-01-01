//! ffprobe 探测 + 受控执行 + 产物校验。
//! 全程 std::process::Command（等价于 Python 的 shell=False），不把任何字符串交给 shell。
use crate::json::*;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static FFMPEG_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);
static FFPROBE_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);

pub fn set_ffmpeg_bin(path: impl Into<String>) {
    if let Ok(mut slot) = FFMPEG_OVERRIDE.lock() {
        *slot = Some(path.into());
    }
}

pub fn set_ffprobe_bin(path: impl Into<String>) {
    if let Ok(mut slot) = FFPROBE_OVERRIDE.lock() {
        *slot = Some(path.into());
    }
}

pub fn clear_bin_overrides() {
    if let Ok(mut slot) = FFMPEG_OVERRIDE.lock() {
        *slot = None;
    }
    if let Ok(mut slot) = FFPROBE_OVERRIDE.lock() {
        *slot = None;
    }
}

pub fn ffmpeg_bin() -> String {
    if let Ok(slot) = FFMPEG_OVERRIDE.lock() {
        if let Some(path) = slot.as_ref() {
            if !path.is_empty() {
                return path.clone();
            }
        }
    }
    std::env::var("FFMPEG_BIN").unwrap_or_else(|_| "ffmpeg".into())
}

pub fn ffprobe_bin() -> String {
    if let Ok(slot) = FFPROBE_OVERRIDE.lock() {
        if let Some(path) = slot.as_ref() {
            if !path.is_empty() {
                return path.clone();
            }
        }
    }
    std::env::var("FFPROBE_BIN").unwrap_or_else(|_| "ffprobe".into())
}

#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub path: String, pub duration: Option<f64>, pub width: Option<i64>, pub height: Option<i64>,
    pub vcodec: String, pub acodec: String, pub has_video: bool, pub has_audio: bool,
    pub has_subtitle: bool, pub fps: Option<f64>, pub bit_rate: Option<i64>,
    pub sample_rate: Option<i64>, pub channels: Option<i64>, pub rotation: f64,
    pub pix_fmt: String, pub color_space: String, pub color_transfer: String,
    pub color_primaries: String, pub time_base: String, pub sar: String,
    pub nb_frames: Option<i64>, pub container: String, pub subtitle_langs: Vec<String>,
}
impl MediaInfo {
    pub fn is_hdr(&self) -> bool {
        let s = (self.color_transfer.clone() + &self.color_primaries).to_lowercase();
        s.contains("smpte2084") || s.contains("arib-std-b67") || s.contains("bt2020")
    }
    pub fn summary(&self) -> Json {
        let mut o: Vec<(&str, Json)> = vec![
            ("path", jstr(Path::new(&self.path).file_name()
                .map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| self.path.clone()))),
        ];
        let mut push = |k: &'static str, v: Json| { if !v.is_null() { o.push((k, v)); } };
        push("duration_s", self.duration.map(|x| jnum((x * 100.0).round() / 100.0)).unwrap_or(jnull()));
        push("resolution", match (self.width, self.height) {
            (Some(w), Some(h)) => jstr(format!("{w}x{h}")), _ => jnull() });
        push("fps", self.fps.map(|x| jnum((x * 100.0).round() / 100.0)).unwrap_or(jnull()));
        push("video", if self.vcodec.is_empty() { jnull() } else { jstr(&self.vcodec) });
        push("audio", if self.acodec.is_empty() { jnull() } else { jstr(&self.acodec) });
        push("sample_rate", self.sample_rate.map(jint).unwrap_or(jnull()));
        push("channels", self.channels.map(jint).unwrap_or(jnull()));
        push("bit_rate_kbps", self.bit_rate.map(|x| jint(x / 1000)).unwrap_or(jnull()));
        push("container", if self.container.is_empty() { jnull() } else { jstr(&self.container) });
        push("rotation", if self.rotation == 0.0 { jnull() } else { jnum(self.rotation) });
        push("pix_fmt", if self.pix_fmt.is_empty() { jnull() } else { jstr(&self.pix_fmt) });
        push("hdr", if self.is_hdr() { jbool(true) } else { jnull() });
        push("nb_frames", self.nb_frames.map(jint).unwrap_or(jnull()));
        push("time_base", if self.time_base.is_empty() { jnull() } else { jstr(&self.time_base) });
        push("subtitle_langs", if self.subtitle_langs.is_empty() { jnull() }
             else { strings(&self.subtitle_langs) });
        Json::Obj(o.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
}

fn f(v: &Json) -> Option<f64> { v.as_f64() }
fn i(v: &Json) -> Option<i64> { v.as_f64().map(|x| x as i64) }
fn s(v: &Json, d: &str) -> String { v.str_or(d) }

pub fn probe(path: impl AsRef<Path>) -> MediaInfo {
    let p = path.as_ref();
    let mut info = MediaInfo { path: p.to_string_lossy().to_string(), ..Default::default() };
    if !p.is_file() { return info; }
    let out = Command::new(ffprobe_bin())
        .args(["-v", "error", "-show_format", "-show_streams", "-of", "json"])
        .arg(p).output();
    let out = match out { Ok(o) if o.status.success() => o, _ => return info };
    let data = match parse(&String::from_utf8_lossy(&out.stdout)) { Ok(j) => j, Err(_) => return info };
    let fmt = data.get("format").cloned().unwrap_or(jnull());
    info.duration = fmt.get("duration").and_then(f);
    info.bit_rate = fmt.get("bit_rate").and_then(i);
    info.container = fmt.get("format_name").map(|v| s(v, "")).unwrap_or_default();

    for st in data.get("streams").map(|v| v.arr()).unwrap_or(&[]) {
        let ctype = s(st.get("codec_type").unwrap_or(&jnull()), "");
        if ctype == "video" && !info.has_video {
            info.has_video = true;
            info.vcodec = s(st.get("codec_name").unwrap_or(&jnull()), "");
            info.width = st.get("width").and_then(i);
            info.height = st.get("height").and_then(i);
            info.pix_fmt = s(st.get("pix_fmt").unwrap_or(&jnull()), "");
            info.color_space = s(st.get("color_space").unwrap_or(&jnull()), "");
            info.color_transfer = s(st.get("color_transfer").unwrap_or(&jnull()), "");
            info.color_primaries = s(st.get("color_primaries").unwrap_or(&jnull()), "");
            info.time_base = s(st.get("time_base").unwrap_or(&jnull()), "");
            info.sar = s(st.get("sample_aspect_ratio").unwrap_or(&jnull()), "");
            info.nb_frames = st.get("nb_frames").and_then(i);
            if let Some(r) = st.get("avg_frame_rate").and_then(|v| v.as_str()) {
                let q: Vec<&str> = r.split('/').collect();
                if q.len() == 2 {
                    if let (Ok(a), Ok(b)) = (q[0].parse::<f64>(), q[1].parse::<f64>()) {
                        if b != 0.0 { info.fps = Some(a / b); }
                    }
                }
            }
            for sd in st.get("side_data_list").map(|v| v.arr()).unwrap_or(&[]) {
                if let Some(r) = sd.get("rotation").and_then(f) { info.rotation = r; }
            }
            if info.rotation == 0.0 {
                info.rotation = st.get("tags").and_then(|t| t.get("rotate")).and_then(f).unwrap_or(0.0);
            }
        } else if ctype == "audio" && !info.has_audio {
            info.has_audio = true;
            info.acodec = s(st.get("codec_name").unwrap_or(&jnull()), "");
            info.sample_rate = st.get("sample_rate").and_then(i);
            info.channels = st.get("channels").and_then(i);
        } else if ctype == "subtitle" {
            info.has_subtitle = true;
            if let Some(l) = st.get("tags").and_then(|t| t.get("language")).and_then(|v| v.as_str()) {
                info.subtitle_langs.push(l.to_string());
            }
        }
    }
    if info.duration.is_none() {
        for st in data.get("streams").map(|v| v.arr()).unwrap_or(&[]) {
            if let Some(d) = st.get("duration").and_then(f) { info.duration = Some(d); break; }
        }
    }
    info
}

static ENCODERS: OnceLock<Vec<String>> = OnceLock::new();
pub fn available_encoders() -> &'static Vec<String> {
    ENCODERS.get_or_init(|| {
        match Command::new(ffmpeg_bin()).args(["-hide_banner", "-encoders"]).output() {
            Ok(o) => String::from_utf8_lossy(&o.stdout).lines().filter_map(|line| {
                let p: Vec<&str> = line.split_whitespace().collect();
                if p.len() >= 2 && (p[0].starts_with('V') || p[0].starts_with('A')) {
                    Some(p[1].to_string())
                } else { None }
            }).collect(),
            Err(_) => vec![],
        }
    })
}

static HW_CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, bool>>> = OnceLock::new();
/// 注册表里有 h264_nvenc 不代表机器有 GPU：真编一帧才知道。
pub fn hw_encoder_usable(enc: &str) -> bool {
    let cache = HW_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(m) = cache.lock() { if let Some(v) = m.get(enc) { return *v; } }
    let ok = Command::new(ffmpeg_bin()).args([
        "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "color=c=black:s=64x64:r=1:d=1",
        "-frames:v", "1", "-c:v", enc, "-f", "null", "-",
    ]).output().map(|o| o.status.success()).unwrap_or(false);
    if let Ok(mut m) = cache.lock() { m.insert(enc.to_string(), ok); }
    ok
}

#[derive(Clone, Debug, Default)]
pub struct RunResult {
    pub ok: bool, pub argv: Vec<String>, pub output_path: String,
    pub returncode: i32, pub stderr_tail: String, pub error: String,
}
impl RunResult {
    pub fn command(&self) -> String { pretty_argv(&self.argv) }
}

pub fn pretty_argv(argv: &[String]) -> String {
    argv.iter().map(|a| {
        if a.chars().any(|c| c.is_whitespace() || "'\"\\$`".contains(c)) {
            format!("'{}'", a.replace('\'', "'\\''"))
        } else { a.clone() }
    }).collect::<Vec<_>>().join(" ")
}

fn run_one(argv: &[String], output_path: &str, timeout_s: u64) -> RunResult {
    let mut r = RunResult { argv: argv.to_vec(), returncode: -1, ..Default::default() };
    if argv.is_empty() || argv[0] != ffmpeg_bin() {
        r.error = "拒绝执行非 FFmpeg 命令".into(); return r;
    }
    let child = Command::new(&argv[0]).args(&argv[1..])
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => { r.error = if e.kind() == std::io::ErrorKind::NotFound {
            format!("找不到 {}，请先安装 FFmpeg", ffmpeg_bin()) } else { format!("执行失败：{e}") };
            return r; }
    };
    let start = Instant::now();
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if start.elapsed() > Duration::from_secs(timeout_s) {
                    let _ = child.kill(); timed_out = true; break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(e) => { r.error = format!("执行失败：{e}"); return r; }
        }
    }
    let out = match child.wait_with_output() {
        Ok(o) => o, Err(e) => { r.error = format!("执行失败：{e}"); return r; }
    };
    r.returncode = out.status.code().unwrap_or(-1);
    let stderr = String::from_utf8_lossy(&out.stderr);
    r.stderr_tail = stderr.trim().lines().rev().take(25).collect::<Vec<_>>()
        .into_iter().rev().collect::<Vec<_>>().join("\n");
    if timed_out { r.error = format!("执行超时（>{timeout_s}s）"); return r; }
    let exists = path_or_template_exists(output_path);
    r.ok = r.returncode == 0 && exists;
    if r.ok { r.output_path = output_path.to_string(); }
    else if r.returncode != 0 {
        r.error = match diagnose_ffmpeg_error(&stderr) {
            Some(hint) => format!("FFmpeg 退出码 {} — {hint}", r.returncode),
            None => format!("FFmpeg 退出码 {}", r.returncode),
        };
    }
    else { r.error = "未生成产物文件".into(); }
    r
}

/// 普通路径看 exists；`%04d` / `%03d` 模板按目录里前缀+后缀匹配。
pub fn path_or_template_exists(t: &str) -> bool {
    if t.is_empty() { return true; }
    if !t.contains('%') { return Path::new(t).exists(); }
    let pos = t.find('%').unwrap();
    let after = &t[pos + 1..];
    let d = after.find('d').unwrap_or(after.len().saturating_sub(1));
    let suffix = &after[d + 1..];
    let prefix = &t[..pos];
    let pp = Path::new(prefix);
    let dir = pp.parent().unwrap_or_else(|| Path::new("."));
    let name_prefix = pp.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    match std::fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).any(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with(&name_prefix) && n.ends_with(suffix)
        }),
        Err(_) => false,
    }
}

pub fn run_commands(commands: &[Vec<String>], output_paths: &[String],
                    timeout_s: u64) -> Vec<RunResult> {
    let mut out = Vec::new();
    for (i, cmd) in commands.iter().enumerate() {
        // 中间 pass 的产物是日志/空文件，不校验；最后一条校验全部产物
        let last = i == commands.len() - 1;
        if !last {
            out.push(run_one(cmd, "", timeout_s));
        } else {
            // run_one 只校验第一个（兼容单输出），执行完再聚合校验全部产物
            let mut r = run_one(cmd, output_paths.first().map(|x| x.as_str()).unwrap_or(""), timeout_s);
            if r.ok {
                let all = output_paths.iter().all(|p| path_or_template_exists(p));
                if !all { r.ok = false; r.error = "未生成全部产物文件".into(); r.output_path.clear(); }
            }
            out.push(r);
        }
        if !out.last().unwrap().ok { break; }
    }
    out
}

pub fn keyframe_times(path: impl AsRef<Path>) -> Vec<f64> {
    let out = Command::new(ffprobe_bin()).args([
        "-v", "error", "-select_streams", "v:0", "-skip_frame", "nokey",
        "-show_entries", "frame=best_effort_timestamp_time", "-of", "csv=p=0",
    ]).arg(path.as_ref()).output();
    let out = match out { Ok(o) if o.status.success() => o, _ => return vec![] };
    let mut v: Vec<f64> = String::from_utf8_lossy(&out.stdout).lines()
        .filter_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok())
        .map(|x| (x * 1000.0).round() / 1000.0).collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v.dedup();
    v.truncate(50);
    v
}

#[derive(Clone, Debug, Default)]
pub struct Expected {
    pub duration: Option<f64>, pub width: Option<i64>, pub height: Option<i64>,
    pub fps: Option<f64>, pub has_audio: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct Verification {
    pub path: String, pub duration: Option<f64>, pub width: Option<i64>,
    pub height: Option<i64>, pub fps: Option<f64>, pub has_audio: bool,
    pub size_bytes: u64, pub issues: Vec<String>,
}
impl Verification {
    pub fn to_json(&self) -> Json { jobj(vec![
        ("path", jstr(Path::new(&self.path).file_name()
            .map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| self.path.clone()))),
        ("duration_s", self.duration.map(|x| jnum((x*100.0).round()/100.0)).unwrap_or(jnull())),
        ("resolution", match (self.width, self.height) {
            (Some(w), Some(h)) => jstr(format!("{w}x{h}")), _ => jnull() }),
        ("fps", self.fps.map(jnum).unwrap_or(jnull())),
        ("has_audio", jbool(self.has_audio)),
        ("size_bytes", jint(self.size_bytes as i64)),
        ("issues", strings(&self.issues)),
    ]) }
}

pub fn verify_output(path: impl AsRef<Path>, expected: &Expected) -> Verification {
    let p = path.as_ref();
    let info = probe(p);
    let mut v = Verification {
        path: p.to_string_lossy().to_string(), duration: info.duration,
        width: info.width, height: info.height, fps: info.fps,
        has_audio: info.has_audio, ..Default::default()
    };
    if let Ok(m) = std::fs::metadata(p) { v.size_bytes = m.len(); }
    if !p.is_file() { v.issues.push("产物文件不存在".into()); return v; }
    if let (Some(exp), Some(real)) = (expected.duration, info.duration) {
        let tol = 0.35_f64.max(exp * 0.12);
        if (real - exp).abs() > tol {
            v.issues.push(format!("时长偏差：期望 {exp:.2}s，实测 {real:.2}s"));
        }
    }
    if let (Some(exp), Some(real)) = (expected.width, info.width) {
        if real != exp { v.issues.push(format!("宽度不符：期望 {exp}，实测 {real}")); }
    }
    if let (Some(exp), Some(real)) = (expected.height, info.height) {
        if real != exp { v.issues.push(format!("高度不符：期望 {exp}，实测 {real}")); }
    }
    if let (Some(exp), Some(real)) = (expected.fps, info.fps) {
        if (real - exp).abs() > 1.0 {
            v.issues.push(format!("帧率偏差：期望 {exp}，实测 {real:.2}"));
        }
    }
    if expected.has_audio == Some(true) && !info.has_audio {
        v.issues.push("预期有音轨，实测没有".into());
    }
    if expected.has_audio == Some(false) && info.has_audio {
        v.issues.push("预期静音，实测仍有音轨".into());
    }
    v
}

/// 解析 FFmpeg silencedetect stderr 输出，返回静音区间 [(start, end), ...]。
pub fn parse_silence_intervals(stderr_text: &str, total_duration: Option<f64>) -> Vec<(f64, f64)> {
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    for line in stderr_text.lines() {
        if let Some(pos) = line.find("silence_start:") {
            let rest = line[pos + "silence_start:".len()..].trim();
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(v) = tok.parse::<f64>() { starts.push(v); }
            }
        }
        if let Some(pos) = line.find("silence_end:") {
            let rest = line[pos + "silence_end:".len()..].trim();
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(v) = tok.parse::<f64>() { ends.push(v); }
            }
        }
    }
    let mut out = Vec::new();
    for (i, s) in starts.into_iter().enumerate() {
        if i < ends.len() {
            let e = ends[i];
            if e > s { out.push((s, e)); }
        } else if let Some(dur) = total_duration {
            if dur > s { out.push((s, dur)); }
        }
    }
    out
}

/// 调用 FFmpeg silencedetect 探测静音区间，零第三方依赖。
pub fn detect_silence(path: impl AsRef<Path>, noise_db: f64, min_duration: f64) -> Vec<(f64, f64)> {
    let p = path.as_ref();
    if !p.is_file() { return vec![]; }
    let info = probe(p);
    let af = format!("silencedetect=noise={noise_db}dB:d={min_duration}");
    let out = Command::new(ffmpeg_bin())
        .args(["-hide_banner", "-i"])
        .arg(p)
        .args(["-af", &af, "-f", "null", "-"])
        .output();
    let out = match out { Ok(o) => o, Err(_) => return vec![] };
    parse_silence_intervals(&String::from_utf8_lossy(&out.stderr), info.duration)
}

/// 解析 FFmpeg blackdetect stderr 输出，返回黑屏区间 [(start, end), ...]。
pub fn parse_black_intervals(stderr_text: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for line in stderr_text.lines() {
        if let (Some(sp), Some(ep)) = (line.find("black_start:"), line.find("black_end:")) {
            let s_tok = line[sp + "black_start:".len()..].split_whitespace().next().unwrap_or("");
            let e_tok = line[ep + "black_end:".len()..].split_whitespace().next().unwrap_or("");
            if let (Ok(s), Ok(e)) = (s_tok.parse::<f64>(), e_tok.parse::<f64>()) {
                if e > s { out.push((s, e)); }
            }
        }
    }
    out
}

/// 调用 FFmpeg blackdetect 探测黑屏区间，零第三方依赖。
pub fn detect_black(path: impl AsRef<Path>, min_duration: f64, pic_th: f64) -> Vec<(f64, f64)> {
    let p = path.as_ref();
    if !p.is_file() { return vec![]; }
    let vf = format!("blackdetect=d={min_duration}:pic_th={pic_th}");
    let out = Command::new(ffmpeg_bin())
        .args(["-hide_banner", "-i"])
        .arg(p)
        .args(["-vf", &vf, "-an", "-f", "null", "-"])
        .output();
    let out = match out { Ok(o) => o, Err(_) => return vec![] };
    parse_black_intervals(&String::from_utf8_lossy(&out.stderr))
}

/// 提取内嵌字幕轨到 .srt / .ass 文件。
pub fn extract_subtitles(src: impl AsRef<Path>, dst: impl AsRef<Path>, stream_index: usize) -> RunResult {
    let argv = vec![
        ffmpeg_bin(),
        "-hide_banner".into(),
        "-y".into(),
        "-i".into(),
        src.as_ref().to_string_lossy().to_string(),
        "-map".into(),
        format!("0:s:{stream_index}"),
        dst.as_ref().to_string_lossy().to_string(),
    ];
    run_one(&argv, &dst.as_ref().to_string_lossy(), 120)
}

/// 从视频抽取适合 ASR（如 FunASR / MNN / Whisper）的单声道 16kHz PCM S16LE WAV 语音音频。
pub fn extract_speech_audio(
    src: impl AsRef<Path>,
    dst: impl AsRef<Path>,
    sample_rate: u32,
    channels: u32,
    enhance: bool,
) -> RunResult {
    let mut argv = vec![
        ffmpeg_bin(),
        "-hide_banner".into(),
        "-y".into(),
        "-i".into(),
        src.as_ref().to_string_lossy().to_string(),
        "-vn".into(),
    ];
    if enhance {
        argv.push("-af".into());
        argv.push("highpass=f=80,afftdn=nf=-25".into());
    }
    argv.extend([
        "-ac".into(),
        channels.to_string(),
        "-ar".into(),
        sample_rate.to_string(),
        "-c:a".into(),
        "pcm_s16le".into(),
        dst.as_ref().to_string_lossy().to_string(),
    ]);
    run_one(&argv, &dst.as_ref().to_string_lossy(), 180)
}

/// 识别用户自装 FFmpeg 的常见命令行/缺失库报错，给出可操作的修复提示。
pub fn diagnose_ffmpeg_error(stderr_text: &str) -> Option<&'static str> {
    let low = stderr_text.to_lowercase();
    if low.contains("unknown encoder") || (low.contains("encoder") && low.contains("not found")) {
        return Some("当前 FFmpeg 缺少对应编码器（如 libx264/libx265/libvpx/libmp3lame）。请改用完整版 FFmpeg、重新运行带 --with-ffmpeg 的构建脚本，或设置 FFMPEG_BIN 指向完整版 ffmpeg。");
    }
    if low.contains("no such filter") || (low.contains("filter") && low.contains("not found")) {
        return Some("当前 FFmpeg 缺少对应滤镜（如 subtitles/drawtext/delogo/arnndn）。精简版通常未编入 libass/libfreetype，请改用完整版 FFmpeg 或设置 FFMPEG_BIN。");
    }
    if low.contains("unrecognized option") || low.contains("option not found") {
        return Some("当前 FFmpeg 版本过旧或不支持该参数。请升级 FFmpeg 到较新版本，或改用随附的完整版二进制。");
    }
    if low.contains("permission denied") {
        return Some("执行 FFmpeg 或写入产物时权限不足，请检查文件/目录权限或更换 --workspace 目录。");
    }
    if low.contains("invalid data found") || low.contains("could not find codec parameters") {
        return Some("输入素材可能损坏，或当前 FFmpeg 无法解码该容器/编码格式。请用 ffprobe 检查输入文件或先转码为标准 mp4。");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnose_common_ffmpeg_errors() {
        assert!(diagnose_ffmpeg_error("Unknown encoder 'libx264'").unwrap().contains("编码器"));
        assert!(diagnose_ffmpeg_error("No such filter: 'subtitles'").unwrap().contains("滤镜"));
        assert!(diagnose_ffmpeg_error("Unrecognized option 'crf'.").unwrap().contains("版本过旧"));
        assert!(diagnose_ffmpeg_error("Invalid data found when processing input").unwrap().contains("损坏"));
        assert!(diagnose_ffmpeg_error("frame=10 fps=30").is_none());
    }

    #[test]
    fn progress_line_formats_percent_and_speed() {
        let s = format_progress_line(5_000_000, Some(10.0), "2.0x");
        assert!(s.contains("50.0%"));
        assert!(s.contains("2.0x"));
    }
}

/// 将 FFmpeg `-progress pipe:1` 的 `out_time_us` 与速度格式化为终端可读进度字符串。
pub fn format_progress_line(out_time_us: u64, total_s: Option<f64>, speed: &str) -> String {
    let cur_s = out_time_us as f64 / 1_000_000.0;
    match total_s {
        Some(tot) if tot > 0.0 => {
            let pct = (cur_s / tot * 100.0).clamp(0.0, 100.0);
            format!("{pct:5.1}% ({cur_s:.1}s / {tot:.1}s) speed={speed}")
        }
        _ => format!("{cur_s:.1}s speed={speed}"),
    }
}

