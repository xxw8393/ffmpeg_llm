//! Plan -> FFmpeg argv 的编译器，也是整个 Client 的安全边界。
//! 与 ffmpeg-client-py/compiler.py 逐能力对等。
use crate::runner::{available_encoders, hw_encoder_usable, ffmpeg_bin, Expected, MediaInfo};
use crate::schema::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// 容器 -> (默认视频编码器, 默认音频编码器, 是否含视频)
pub fn container_defaults(fmt: &str) -> Option<(&'static str, &'static str, bool)> {
    Some(match fmt {
        "mp4" => ("libx264", "aac", true), "mkv" => ("libx264", "aac", true),
        "mov" => ("libx264", "aac", true), "m4v" => ("libx264", "aac", true),
        "webm" => ("libvpx-vp9", "libopus", true),
        "avi" => ("mpeg4", "libmp3lame", true), "ts" => ("libx264", "aac", true),
        "m3u8" => ("libx264", "aac", true), "gif" => ("gif", "", true),
        "png" => ("png", "", true), "jpg" | "jpeg" => ("mjpeg", "", true),
        "mp3" => ("", "libmp3lame", false), "wav" => ("", "pcm_s16le", false),
        "m4a" => ("", "aac", false), "flac" => ("", "flac", false),
        "ogg" => ("", "libvorbis", false), "opus" => ("", "libopus", false),
        "aiff" => ("", "pcm_s16le", false),
        _ => return None,
    })
}
pub fn quality_crf(q: &str) -> i64 {
    match q { "lossless" => 0, "high" => 18, "medium" => 23,
              "small" => 28, "tiny" => 32, _ => 23 }
}
pub fn soft_sub_codec(fmt: &str) -> Option<&'static str> {
    match fmt { "mp4" | "mov" | "m4v" => Some("mov_text"), "mkv" => Some("srt"),
                "webm" => Some("webvtt"), _ => None }
}
pub fn hw_encoder(hw: &str) -> &'static str {
    match hw { "nvenc" => "h264_nvenc", "qsv" => "h264_qsv",
               "vaapi" => "h264_vaapi", "videotoolbox" => "h264_videotoolbox",
               "amf" => "h264_amf", _ => "" }
}

/// P3 逃生口白名单：允许 LLM 线性拼接这些滤镜，但不能改图结构、不能造标签。
pub static FILTER_WHITELIST: &[&str] = &[
    "eq","curves","colorbalance","colorchannelmixer","hue","saturation","lutyuv","lut","rgbtestsrc",
    "hflip","vflip","transpose","rotate","crop","scale","pad","setsar","format","fps","setpts","trim",
    "gblur","boxblur","avgblur","unsharp","smartblur","nlmeans","hqdn3d","denoise-vaapi",
    "delogo","drawbox","drawgrid","drawtext","overlay","blend","chromakey","colorkey",
    "fade","afade","volume","loudnorm","acompressor","aequalizer","highpass","lowpass",
    "reverse","areverse","zoompan","vignette","negate","edgedetect","sobel",
    "noise","grayscale","geq","lut3d","colorlevels","colortemperature",
    "subtitles","ass","showwaves","showspectrum","waveform","aformat","aresample",
    "tblend","framestep","shuffleframes","setfield","separatefields","weave",
    "colorcontrast","colorcorrect","colorspace","tonemap","zscale","sharpen",
];

const ALLOWED_IDS: &[&str] = &[
    "t","n","w","h","W","H","iw","ih","on","time","PI","E",
    "main_w","main_h","overlay_w","overlay_h",
    "if","lt","lte","gt","gte","eq","between",
    "min","max","abs","sin","cos","tan","pow","sqrt",
    "floor","ceil","clip","random","trunc",
];

#[derive(Clone, Debug)]
pub struct CompileResult {
    pub commands: Vec<Vec<String>>, pub filtergraph: String,
    pub output_paths: Vec<String>, pub expected: Expected, pub warnings: Vec<String>,
}
impl CompileResult {
    pub fn argv(&self) -> &Vec<String> { &self.commands[0] }
    pub fn output_path(&self) -> String { self.output_paths.first().cloned().unwrap_or_default() }
}

// ---------------------------------------------------------------- 安全工具

fn path_char_ok(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-' || c == '.' || c == '/'
        || c == ' ' || c == '%' || ('\u{4e00}'..='\u{9fff}').contains(&c)
}
fn safe_path(root: &Path, raw: &str) -> Result<PathBuf, String> {
    if raw.trim().is_empty() { return Err("路径为空".into()); }
    if !raw.chars().all(path_char_ok) {
        return Err(format!("路径含不允许的字符：{raw:?}"));
    }
    let p = root.join(raw);
    let p = p.canonicalize().unwrap_or_else(|_| normalize_path(&p));
    let r = root.canonicalize().unwrap_or_else(|_| normalize_path(root));
    if p != r && !p.starts_with(&r) {
        return Err(format!("路径越出工作区：{raw:?}"));
    }
    Ok(p)
}
fn normalize_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => { out.pop(); }
            std::path::Component::CurDir => {}
            x => out.push(x.as_os_str()),
        }
    }
    out
}

fn escape_filter_path(p: &Path) -> String {
    let mut s = p.to_string_lossy().to_string();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_string();
    }
    for (ch, rep) in [("\\", "\\\\"), (":", "\\:"), ("'", "\\'"),
                      (",", "\\,"), ("[", "\\["), ("]", "\\]")] {
        s = s.replace(ch, rep);
    }
    format!("'{s}'")
}

pub fn check_expr(expr: &str) -> Result<(), String> {
    let bytes = expr.as_bytes();
    let mut i = 0;
    let mut bad_ids: Vec<String> = vec![];
    let mut rest = String::new();
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_alphabetic() || c == '_' {
            let st = i; i += 1;
            while i < bytes.len() && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; }
            let id = &expr[st..i];
            if !ALLOWED_IDS.contains(&id) && !bad_ids.contains(&id.to_string()) { bad_ids.push(id.to_string()); }
        } else { rest.push(c); i += 1; }
    }
    if !bad_ids.is_empty() { return Err(format!("表达式含不允许的标识符：{bad_ids:?}")); }
    let allowed = "0123456789 +-*/()<>=?:,.\t\n";
    let bad: Vec<char> = rest.chars().filter(|c| !allowed.contains(*c)).collect();
    if !bad.is_empty() { return Err(format!("表达式含不允许的符号：{bad:?}")); }
    Ok(())
}

/// P3 逃生口：校验一串线性滤镜，允许 file= 引用工作区内文件。
pub fn check_custom_filtergraph(graph: &str, root: &Path) -> Result<String, String> {
    let g = graph.trim();
    if g.is_empty() { return Ok(String::new()); }
    if g.chars().any(|c| ";[]$`|&<>\\".contains(c) || c == '\n' || c == '\r') {
        return Err("custom_filtergraph 不允许 ; [ ] $ ` | & < > 和反斜杠".into());
    }
    let mut parts = Vec::new();
    for seg in g.split(',') {
        let seg = seg.trim();
        if seg.is_empty() { continue; }
        let (name, arg) = match seg.split_once('=') {
            Some((a, b)) => (a.trim(), Some(b)), None => (seg.trim(), None),
        };
        if !FILTER_WHITELIST.contains(&name) {
            return Err(format!("滤镜 {name:?} 不在白名单内"));
        }
        let mut full = name.to_string();
        if let Some(arg0) = arg {
            let mut a = arg0.to_string();
            // file= / filename= / fontfile= 相对路径换成工作区内绝对路径
            for key in ["file", "filename", "fontfile"] {
                if let Some(pos) = a.find(&format!("{key}=")) {
                    let st = pos + key.len() + 1;
                    let en = a[st..].find(':').map(|x| st + x).unwrap_or(a.len());
                    let raw = a[st..en].to_string();
                    if !raw.starts_with('/') {
                        let p = safe_path(root, &raw)?;
                        if !p.is_file() { return Err(format!("滤镜引用文件不存在：{raw}")); }
                        a = format!("{}{}{}", &a[..st], escape_filter_path(&p), &a[en..]);
                    }
                    break;
                }
            }
            // 转义路径里会出现反斜杠，允许它；其余字符仍严格受限
            if !a.chars().all(|c| c.is_ascii_alphanumeric()
                || "_:=.,+\\-/'@#%() *".contains(c)) {
                return Err(format!("滤镜 {name} 的参数含不允许的字符"));
            }
            full = format!("{name}={a}");
        }
        parts.push(full);
    }
    if parts.is_empty() { return Err("custom_filtergraph 为空".into()); }
    if parts.len() > 24 { return Err("custom_filtergraph 滤镜数超过 24 个".into()); }
    Ok(parts.join(","))
}

fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" { "0".into() } else { s.to_string() }
}
fn size(s: &str) -> (i64, i64) {
    let p: Vec<&str> = s.split('x').collect();
    (p[0].parse().unwrap_or(1920), p[1].parse().unwrap_or(1080))
}
fn even(v: i64) -> i64 { v - v % 2 }

// ---------------------------------------------------------------- 能力工具

fn atempo_chain(speed: f64) -> Vec<String> {
    if (0.5..=2.0).contains(&speed) { return vec![format!("atempo={}", num(speed))]; }
    let mut parts = vec![]; let mut s = speed;
    while s > 2.0 { parts.push("atempo=2".into()); s /= 2.0; }
    while s < 0.5 { parts.push("atempo=0.5".into()); s *= 2.0; }
    parts.push(format!("atempo={}", num(s)));
    parts
}
fn scale_pad(w: i64, h: i64) -> String {
    format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1")
}
fn resize_chain(w: i64, h: i64, out: &Output) -> Vec<String> {
    let mut parts = vec![];
    if let Some(c) = &out.crop { parts.push(format!("crop={c}")); }
    let mode = if out.blur_background || out.resize_mode == "blur" { "blur" } else { out.resize_mode.as_str() };
    if mode == "none" { parts.push("setsar=1".into()); return parts; }
    if let Some(r) = out.scale_percent {
        if out.width.is_none() && out.height.is_none() {
            parts.push(format!("scale=trunc(iw*{}/2)*2:trunc(ih*{}/2)*2,setsar=1", num(r/100.0), num(r/100.0)));
            return parts;
        }
    }
    let (w2, h2) = (even(w), even(h));
    match mode {
        "fit" | "blur" => parts.push(scale_pad(w2, h2)),
        "fill" => parts.push(format!("scale={w2}:{h2}:force_original_aspect_ratio=increase,crop={w2}:{h2},setsar=1")),
        "stretch" => parts.push(format!("scale={w2}:{h2},setsar=1")),
        _ => {}
    }
    parts
}
fn blur_background_chain(label_in: &str, label_out: &str, w: i64, h: i64) -> String {
    let (w2, h2) = (even(w), even(h));
    format!("{label_in}split=2[bg0][fg0];\
[bg0]scale={w2}:{h2}:force_original_aspect_ratio=increase,crop={w2}:{h2},gblur=sigma=20,setsar=1[bg1];\
[fg0]scale={w2}:{h2}:force_original_aspect_ratio=decrease,setsar=1[fg1];\
[bg1][fg1]overlay=(W-w)/2:(H-h)/2{label_out}")
}
fn position_xy(pos: &str) -> (String, String) {
    let (x, y) = match pos {
        "top-left" => ("10", "10"), "top-right" => ("W-w-10", "10"),
        "bottom-left" => ("10", "H-h-10"), "bottom-right" => ("W-w-10", "H-h-10"),
        _ => ("(W-w)/2", "(H-h)/2"),
    };
    let _ = check_expr(x); let _ = check_expr(y);
    (x.into(), y.into())
}
fn text_position_xy(pos: &str) -> (String, String) {
    let (x, y) = match pos {
        "top-left" => ("20", "20"), "top-right" => ("w-tw-20", "20"),
        "bottom-left" => ("20", "h-th-20"), "bottom-right" => ("w-tw-20", "h-th-20"),
        _ => ("(w-tw)/2", "(h-th)/2"),
    };
    (x.into(), y.into())
}

fn find_font() -> String {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        if out.len() > 200 { return; }
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.filter_map(|x| x.ok()) {
                let p = e.path();
                if p.is_dir() { walk(&p, out); }
                else if let Some(ext) = p.extension().and_then(|x| x.to_str()) {
                    if ["ttf", "ttc", "otf"].contains(&ext) { out.push(p); }
                }
            }
        }
    }
    let mut all = vec![];
    walk(Path::new("/usr/share/fonts"), &mut all);
    let low = |p: &PathBuf| p.to_string_lossy().to_lowercase();
    for key in ["wqy", "wenquanyi", "notosanscjk", "droidsansfallback", "dejavusans.ttf"] {
        if let Some(p) = all.iter().find(|p| low(p).contains(key)) {
            return p.to_string_lossy().to_string();
        }
    }
    String::new()
}

fn text_filter(tx: &TextOverlay, root: &Path, idx: usize) -> Result<String, String> {
    let txt = root.join(format!("_text_{idx}.txt"));
    std::fs::write(&txt, &tx.text).map_err(|e| format!("写文字文件失败：{e}"))?;
    let font = if !tx.fontfile.is_empty() {
        safe_path(root, &tx.fontfile)?.to_string_lossy().to_string()
    } else { find_font() };
    let (mut x, mut y) = text_position_xy(&tx.position);
    if let Some(v) = tx.x { x = num(v); }
    if let Some(v) = tx.y { y = num(v); }
    let mut parts = vec![
        format!("drawtext=textfile={}", escape_filter_path(&txt)),
        format!("x='{x}'"), format!("y='{y}'"),
        format!("fontsize={}", tx.fontsize), format!("fontcolor={}", tx.color),
    ];
    if !font.is_empty() { parts.push(format!("fontfile={}", escape_filter_path(Path::new(&font)))); }
    if tx.boxed {
        parts.push("box=1".into());
        parts.push(format!("boxcolor={}", tx.box_color));
        parts.push("boxborderw=8".into());
    }
    if tx.start.is_some() || tx.end.is_some() {
        parts.push(format!("enable='between(t,{},{})'",
            num(tx.start.unwrap_or(0.0)), num(tx.end.unwrap_or(999999.0))));
    }
    Ok(parts.join(":"))
}

fn rotation_filters(out: &Output, media: &HashMap<i64, MediaInfo>,
                    main_idx: Option<i64>, warnings: &mut Vec<String>) -> Vec<String> {
    let mut deg = out.rotate;
    if out.auto_rotate {
        if let Some(i) = main_idx {
            if let Some(m) = media.get(&i) {
                if m.rotation != 0.0 && deg == 0 {
                    deg = ((360.0 - m.rotation) % 360.0) as i64;
                    warnings.push(format!("检测到素材带 rotation={:.0}° 元数据，已自动转正", m.rotation));
                }
            }
        }
    }
    let mut p = vec![];
    match deg {
        90 => p.push("transpose=1".into()),
        180 => { p.push("transpose=1".into()); p.push("transpose=1".into()); }
        270 => p.push("transpose=2".into()),
        _ => {}
    }
    if out.flip == "h" { p.push("hflip".into()); }
    else if out.flip == "v" { p.push("vflip".into()); }
    p
}
fn eq_filter(out: &Output) -> Option<String> {
    out.eq.as_ref().map(|e| format!("eq=brightness={}:contrast={}:saturation={}:gamma={}",
        num(e.brightness), num(e.contrast), num(e.saturation), num(e.gamma)))
}
fn video_fade_filters(out: &Output, final_t: f64) -> Vec<String> {
    let mut p = vec![];
    if out.fade_in > 0.0 { p.push(format!("fade=t=in:st=0:d={}:color=black", num(out.fade_in))); }
    if out.fade_out > 0.0 {
        p.push(format!("fade=t=out:st={}:d={}:color=black",
            num(0.0_f64.max(final_t - out.fade_out)), num(out.fade_out)));
    }
    p
}
fn audio_fade_filters(out: &Output, final_t: f64) -> Vec<String> {
    let mut p = vec![];
    if out.fade_in > 0.0 { p.push(format!("afade=t=in:st=0:d={}", num(out.fade_in))); }
    if out.fade_out > 0.0 {
        p.push(format!("afade=t=out:st={}:d={}",
            num(0.0_f64.max(final_t - out.fade_out)), num(out.fade_out)));
    }
    p
}

fn ts_shift(ts: &str, offset: f64) -> String {
    let (neg, body) = if let Some(b) = ts.strip_prefix('-') { (true, b) } else { (false, ts) };
    let sep = if body.contains(',') { ',' } else { '.' };
    let normalized = body.replace(',', ".");
    let bits: Vec<&str> = normalized.split(':').collect();
    if bits.len() != 3 { return ts.to_string(); }
    let (h, m, rest): (i64, i64, f64) = match (bits[0].parse(), bits[1].parse(), bits[2].parse()) {
        (Ok(a), Ok(b), Ok(c)) => (a, b, c), _ => return ts.to_string(),
    };
    let total = 0.0_f64.max(h as f64 * 3600.0 + m as f64 * 60.0 + rest
        + if neg { -offset } else { offset });
    let hh = (total / 3600.0) as i64;
    let rem = total % 3600.0;
    let mm = (rem / 60.0) as i64;
    let ss = rem % 60.0;
    let frac = ss - ss.floor();
    let si = ss as i64;
    if sep == ',' {
        format!("{hh:02}:{mm:02}:{si:02},{:03}", (frac * 1000.0).round() as i64)
    } else if bits[2].split('.').last().map(|x| x.len()) == Some(2) {
        format!("{hh}:{mm:02}:{si:02}.{:02}", (frac * 100.0).round() as i64)
    } else {
        format!("{hh:02}:{mm:02}:{si:02}.{:03}", (frac * 1000.0).round() as i64)
    }
}

/// 平移字幕时间戳，返回改到的行数。支持 SRT / VTT / ASS。
pub fn shift_subtitle(src: &Path, dst: &Path, offset: f64) -> Result<i64, String> {
    let text = std::fs::read_to_string(src).map_err(|e| format!("读字幕失败：{e}"))?;
    let mut count = 0i64;
    let mut out_lines = Vec::new();
    for line in text.lines() {
        let mut out = String::new();
        let b = line.as_bytes();
        let mut i = 0;
        let mut changed = false;
        while i < b.len() {
            if (b[i] as char).is_ascii_digit() {
                // 尝试 H[H]:MM:SS[,.]mmm 或 H:MM:SS.cc
                let st = i; let mut j = i;
                while j < b.len() && (b[j] as char).is_ascii_digit() { j += 1; }
                if j < b.len() && b[j] == b':' {
                    let mut k = j + 1;
                    while k < b.len() && (b[k] as char).is_ascii_digit() { k += 1; }
                    if k < b.len() && b[k] == b':' && k - (j + 1) == 2 {
                        let mut l = k + 1;
                        while l < b.len() && (b[l] as char).is_ascii_digit() { l += 1; }
                        if l < b.len() && (b[l] == b',' || b[l] == b'.') && l - (k + 1) == 2 {
                            let mut e = l + 1;
                            while e < b.len() && (b[e] as char).is_ascii_digit() { e += 1; }
                            let nd = e - (l + 1);
                            if nd == 2 || nd == 3 {
                                let ts = &line[st..e];
                                out.push_str(&ts_shift(ts, offset));
                                i = e; changed = true; continue;
                            }
                        }
                    }
                }
                out.push_str(&line[st..j]); i = j; continue;
            }
            let ch = line[i..].chars().next().unwrap();
            out.push(ch); i += ch.len_utf8();
        }
        if changed { count += 1; }
        out_lines.push(out);
    }
    std::fs::write(dst, out_lines.join("\n") + "\n").map_err(|e| format!("写字幕失败：{e}"))?;
    Ok(count)
}

pub type Entry = (i64, f64, Option<f64>);
pub fn resolve_entries(plan: &Plan, media: &HashMap<i64, MediaInfo>) -> Vec<Entry> {
    if !plan.segments.is_empty() {
        return plan.segments.iter().map(|s| {
            let d = s.duration.or_else(|| media.get(&s.source).and_then(|m| m.duration));
            (s.source, s.start, d)
        }).collect();
    }
    let tl: Vec<i64> = if !plan.timeline.is_empty() { plan.timeline.clone() }
        else if let Some(v) = plan.main_video { vec![v] } else { vec![] };
    tl.iter().map(|idx| {
        let s = &plan.sources[*idx as usize];
        let d = s.duration.or_else(|| media.get(idx).and_then(|m| m.duration));
        (*idx, s.start, d)
    }).collect()
}

pub fn keyframe_expr(kfs: &[Keyframe], channel: &str, default: f64) -> Result<String, String> {
    let mut pts: Vec<(f64, f64)> = kfs.iter().filter_map(|k| {
        let v = if channel == "x" { k.x } else { k.y };
        v.map(|v| (k.t, v))
    }).collect();
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    for w in pts.windows(2) {
        if (w[1].0 - w[0].0).abs() < 1e-6 {
            return Err(format!("关键帧通道 {channel} 在 t={} 重复", w[0].0));
        }
    }
    if pts.is_empty() { return Ok(num(default)); }
    if pts.len() == 1 { return Ok(num(pts[0].1)); }
    let mut expr = num(pts.last().unwrap().1);
    for w in pts.windows(2).rev() {
        let (t0, v0) = w[0]; let (t1, v1) = w[1];
        let seg = format!("({}+(t-{})*({}-{})/{})",
            num(v0), num(t0), num(v1), num(v0), num(t1 - t0));
        expr = format!("if(lt(t,{}),{seg},{expr})", num(t1));
    }
    expr = format!("if(lt(t,{}),{},{expr})", num(pts[0].0), num(pts[0].1));
    check_expr(&expr)?;
    Ok(expr)
}

// ---------------------------------------------------------------- 音频链

#[allow(clippy::too_many_arguments)]
fn audio_chain(_plan: &Plan, out: &Output, label: &str,
               audio_entries: &[Entry], single: Option<Entry>, final_t: f64,
               tracks: &[AudioTrack]) -> Result<String, String> {
    let mut common: Vec<String> = vec![];
    if let Some(v) = out.volume { common.push(format!("volume={}", num(v))); }
    if let Some(s) = out.speed { common.extend(atempo_chain(s)); }

    fn one(idx: i64, start: f64, dur: Option<f64>, uniform: bool,
           volume: Option<f64>, fi: f64, fo: f64, final_t: f64) -> String {
        let mut trim = format!("atrim=start={}", num(start));
        if let Some(d) = dur { trim.push_str(&format!(":duration={}", num(d))); }
        let mut parts = vec![trim, "asetpts=PTS-STARTPTS".into()];
        if let Some(v) = volume { parts.push(format!("volume={}", num(v))); }
        if fi > 0.0 { parts.push(format!("afade=t=in:st=0:d={}", num(fi))); }
        if fo > 0.0 { parts.push(format!("afade=t=out:st={}:d={}",
            num(0.0_f64.max(final_t - fo)), num(fo))); }
        if uniform { parts.push("aresample=48000".into());
                     parts.push("aformat=channel_layouts=stereo".into()); }
        format!("[{idx}:a]{}", parts.join(","))
    }

    let mut tracks = tracks.to_vec();
    let mut segs: Vec<Entry> = if let Some(s) = single { vec![s] } else { audio_entries.to_vec() };
    if segs.is_empty() && !tracks.is_empty() {
        // 视频素材本身没音轨，把第一条附加轨提升为主轨
        let tr = tracks.remove(0);
        segs = vec![(tr.source, tr.start, tr.duration)];
        if out.volume.is_none() { common.insert(0, format!("volume={}", num(tr.volume))); }
    }
    if segs.is_empty() { return Err("没有可用音轨".into()); }

    let mut chains: Vec<String> = vec![];
    let mut main_label = label.to_string();
    let mut base: Option<String> = None;
    if segs.len() == 1 {
        let (idx, st, du) = segs[0];
        base = Some(one(idx, st, du, false, None, 0.0, 0.0, final_t));
    } else {
        let mut labs = vec![];
        for (j, (idx, st, du)) in segs.iter().enumerate() {
            let lab = format!("[a{j}]");
            chains.push(format!("{}{}", one(*idx, *st, *du, true, None, 0.0, 0.0, final_t), lab));
            labs.push(lab);
        }
        main_label = "[amain]".into();
        chains.push(format!("{}concat=n={}:v=0:a=1{}", labs.join(""), labs.len(), main_label));
    }
    if !tracks.is_empty() {
        if let Some(b) = base.take() { chains.push(format!("{b}[atrack0]")); }
        else { chains.push(format!("{main_label}anull[atrack0]")); }
        let mut mix = vec!["[atrack0]".to_string()];
        for (j, tr) in tracks.iter().enumerate() {
            let lab = format!("[atrack{}]", j + 1);
            chains.push(format!("{}{}", one(tr.source, tr.start, tr.duration, true,
                Some(tr.volume), tr.fade_in, tr.fade_out, final_t), lab));
            mix.push(lab);
        }
        chains.push(format!("{}amix=inputs={}:duration=first:dropout_transition=0[amixed]",
            mix.join(""), mix.len()));
        main_label = "[amixed]".into();
    }
    let mut tail = common;
    if out.reverse { tail.push("areverse".into()); }
    if let Some(l) = out.loudnorm {
        tail.push(format!("loudnorm=I={}:TP=-1.5:LRA=11", num(l)));
        tail.push("aformat=sample_rates=48000:channel_layouts=stereo".into());
    }
    tail.extend(audio_fade_filters(out, final_t));
    if let Some(b) = base {
        let t = if tail.is_empty() { String::new() } else { format!(",{}", tail.join(",")) };
        chains.push(format!("{b}{t}{label}"));
    } else {
        let t = if tail.is_empty() { "anull".into() } else { tail.join(",") };
        chains.push(format!("{main_label}{t}{label}"));
    }
    Ok(chains.join(";"))
}

// ---------------------------------------------------------------- 输出参数组

fn hw_vcodec(vcodec: &str, hw: Option<&String>, warnings: &mut Vec<String>) -> (String, bool) {
    let hw = match hw { Some(h) => h.as_str(), None => return (vcodec.into(), false) };
    let enc = hw_encoder(hw);
    if !enc.is_empty() && available_encoders().iter().any(|x| x == enc) && hw_encoder_usable(enc) {
        return (enc.into(), true);
    }
    warnings.push(format!("{hw} 硬件编码器（{enc}）注册表存在但设备不可用或编码失败，已自动回退软件编码 {vcodec}"));
    (vcodec.into(), false)
}

#[allow(clippy::too_many_arguments)]
fn output_args(out: &Output, fmt: &str, vcodec: &str, acodec: &str,
               has_audio_map: bool, fps: i64, final_t: f64,
               warnings: &mut Vec<String>) -> Vec<String> {
    let eff_crf = out.quality.as_ref().map(|q| quality_crf(q)).unwrap_or(out.crf);
    let mut a = vec![];
    let (enc, is_hw) = hw_vcodec(vcodec, out.hwaccel.as_ref(), warnings);
    let is_image = IMAGE_FORMATS.contains(&fmt);
    if fmt != "gif" && !is_image { a.extend(["-c:v".into(), enc.clone(), "-pix_fmt".into(), "yuv420p".into()]); }
    if fmt == "gif" {
        a.extend(["-c:v".into(), "gif".into(), "-an".into(), "-loop".into(), "0".into()]);
        warnings.push("GIF 走单遍量化，未使用 palettegen，颜色质量有限".into());
    } else if is_image {
        a.extend(["-c:v".into(), enc.clone()]);
        if fmt != "png" { a.extend(["-q:v".into(), "2".into()]); }
    } else if is_hw {
        a.extend(["-b:v".into(), out.video_bitrate.clone().unwrap_or_else(|| "5M".into())]);
        warnings.push(format!("硬件编码 {enc} 使用固定码率，crf/preset/tune 已忽略"));
    } else if enc.starts_with("libvpx") {
        if let Some(b) = &out.video_bitrate { a.extend(["-b:v".into(), b.clone()]); }
        else { a.extend(["-b:v".into(), "0".into(), "-crf".into(), eff_crf.to_string()]); }
        a.extend(["-deadline".into(), "realtime".into(), "-cpu-used".into(), "8".into()]);
    } else if enc == "libx264" {
        if out.two_pass {
            a.extend(["-b:v".into(), out.video_bitrate.clone().unwrap_or_else(|| "2M".into())]);
        } else if let Some(b) = &out.video_bitrate { a.extend(["-b:v".into(), b.clone()]); }
        else { a.extend(["-crf".into(), eff_crf.to_string()]); }
        a.extend(["-preset".into(), out.preset.clone()]);
        if let Some(t) = &out.tune { a.extend(["-tune".into(), t.clone()]); }
    } else if enc == "mpeg4" {
        let q = (eff_crf as f64 * 31.0 / 51.0).round().clamp(2.0, 31.0) as i64;
        a.extend(["-q:v".into(), q.to_string()]);
    }
    if has_audio_map && fmt != "gif" {
        a.extend(["-c:a".into(), acodec.into()]);
        if ["aac", "libmp3lame", "libopus", "libvorbis"].contains(&acodec) {
            a.extend(["-b:a".into(), "192k".into()]);
        }
    }
    let gop = out.gop.unwrap_or(fps * 2);
    a.extend(["-g".into(), gop.to_string()]);
    if !out.force_keyframes.is_empty() {
        let mut t: Vec<f64> = out.force_keyframes.clone();
        t.sort_by(|x, y| x.partial_cmp(y).unwrap()); t.dedup();
        a.extend(["-force_key_frames".into(), t.iter().map(|x| num(*x)).collect::<Vec<_>>().join(",")]);
    }
    if let Some(h) = &out.hls { if h.enabled { a.extend(["-sc_threshold".into(), "0".into()]); } }
    a.extend(["-t".into(), num(final_t)]);
    if has_audio_map { a.push("-shortest".into()); }   // 软字幕流场景在外层不加
    if let Some(m) = out.max_size_mb {
        a.extend(["-fs".into(), ((m * 1024.0 * 1024.0) as i64).to_string()]);
        warnings.push(format!("已设 -fs {m}MB 上限，达到后 FFmpeg 会提前收尾（内容可能被截断）"));
    }
    for (k, v) in &out.metadata {
        if v.chars().all(|c| c.is_alphanumeric() || "_-./ :".contains(c)) {
            a.extend(["-metadata".into(), format!("{k}={v}")]);
        } else { warnings.push(format!("元数据 {k} 的值含不允许字符，已跳过")); }
    }
    if ["mp4", "mov", "m4v"].contains(&fmt) { a.extend(["-movflags".into(), "+faststart".into()]); }
    a
}

// ---------------------------------------------------------------- 主编译

pub fn compile_plan(plan: &Plan, workspace: &Path,
                    media: &HashMap<i64, MediaInfo>) -> Result<CompileResult, String> {
    validate(plan)?;
    let root = workspace.canonicalize().unwrap_or_else(|_| normalize_path(workspace));
    let _ = std::fs::create_dir_all(&root);
    let mut warnings: Vec<String> = plan.warnings.clone();

    let mut resolved: Vec<Option<PathBuf>> = vec![];
    for (i, s) in plan.sources.iter().enumerate() {
        if s.kind == "color" || s.kind == "testsrc" {
            if !s.color.chars().all(|c| c.is_ascii_alphanumeric() || c == '#') {
                return Err(format!("sources[{i}].color 不合法"));
            }
            resolved.push(None);
        } else {
            let p = safe_path(&root, &s.path)?;
            if !p.is_file() { return Err(format!("素材不存在：{}", s.path)); }
            resolved.push(Some(p));
        }
    }

    let mut outs = plan.all_outputs();
    let out = outs[0].clone();
    let mut out_path = safe_path(&root, &out.path)?;
    let mut fmt = out.format.clone().unwrap_or_else(|| {
        out_path.extension().and_then(|x| x.to_str()).unwrap_or("mp4").to_lowercase()
    }).to_lowercase();
    let (v_def, a_def, want_video) = container_defaults(&fmt)
        .ok_or_else(|| format!("不支持的输出格式：{fmt}"))?;
    let vcodec = out.vcodec.clone().unwrap_or_else(|| v_def.into());
    let acodec = out.acodec.clone().unwrap_or_else(|| a_def.into());
    if !vcodec.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
        return Err("vcodec 不合法".into()); }
    if !acodec.is_empty() && !acodec.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
        return Err("acodec 不合法".into()); }
    // 输出不能覆盖输入素材（FFmpeg 会拒绝 in-place 编辑）
    for r in resolved.iter().flatten() {
        if *r == out_path {
            return Err(format!("输出路径与输入素材同名：{}；请换一个 output.path", out.path));
        }
    }
    if outs.len() > 1 {
        for (j, o) in outs.iter().enumerate() {
            let f2 = o.format.clone().unwrap_or_else(|| {
                o.path.rsplit('.').next().unwrap_or("mp4").to_lowercase()
            }).to_lowercase();
            if !VIDEO_ONLY_FORMATS.contains(&f2.as_str()) {
                return Err(format!("多输出只支持视频容器，outputs[{j}] 的 {f2} 不行"));
            }
        }
        warnings.push(format!("多输出 {} 路：滤镜链共享，各路独立的分辨率/码率/容器在输出级处理", outs.len()));
    }

    let has_audio = |i: i64| -> bool {
        media.get(&i).map(|m| m.has_audio).unwrap_or_else(|| plan.sources[i as usize].kind == "audio")
    };
    let src_duration = |i: i64| -> Option<f64> {
        plan.sources[i as usize].duration.or_else(|| media.get(&i).and_then(|m| m.duration))
    };

    // ---------------- 快速通道 1：提取单帧封面
    if let Some(frame_at) = out.frame_at {
        if !IMAGE_FORMATS.contains(&fmt.as_str()) {
            fmt = "png".into();
            out_path = safe_path(&root, &format!("{}.png", out_path.file_stem().unwrap().to_string_lossy()))?;
            warnings.push("提取单帧要求图片输出，已把后缀改为 .png".into());
        }
        let mut vi = plan.main_video;
        if vi.is_none() || vi.map(|x| resolved.get(x as usize).map(|r| r.is_none()).unwrap_or(true)).unwrap_or(true) {
            vi = plan.sources.iter().enumerate()
                .find(|(i, s)| (s.kind == "video" || s.kind == "image")
                    && resolved.get(*i).map(|r| r.is_some()).unwrap_or(false))
                .map(|(i, _)| i as i64);
        }
        let vi = vi.ok_or("提取封面帧需要一个实体视频/图片素材，合成源（color/testsrc）不支持")?;
        let mut argv = vec![ffmpeg_bin(), "-hide_banner".into(), "-y".into(),
            "-ss".into(), num(frame_at), "-i".into(),
            resolved[vi as usize].clone().unwrap().to_string_lossy().to_string(),
            "-frames:v".into(), "1".into(), "-update".into(), "1".into(), "-an".into(),
            "-c:v".into(), container_defaults(&fmt).unwrap().0.into()];
        if fmt != "png" { argv.extend(["-q:v".into(), "2".into()]); }
        argv.push(out_path.to_string_lossy().to_string());
        return Ok(CompileResult {
            commands: vec![argv], filtergraph: String::new(),
            output_paths: vec![out_path.to_string_lossy().to_string()],
            expected: Expected { width: out.width, height: out.height, ..Default::default() },
            warnings,
        });
    }

    // ---------------- 快速通道 2：纯转封装
    if plan.stream_copy {
        if plan.sources.len() != 1 || outs.len() > 1 {
            return Err("stream_copy 只支持单个输入和单个输出".into());
        }
        let mut argv = vec![ffmpeg_bin(), "-hide_banner".into(), "-y".into(),
            "-i".into(), resolved[0].clone().unwrap().to_string_lossy().to_string(),
            "-map".into(), "0".into(), "-c".into(), "copy".into()];
        if !want_video { argv.push("-vn".into()); }
        for (k, v) in &out.metadata { argv.extend(["-metadata".into(), format!("{k}={v}")]); }
        argv.push(out_path.to_string_lossy().to_string());
        warnings.push("stream_copy 不重编码，容器需与源编码兼容".into());
        return Ok(CompileResult {
            commands: vec![argv], filtergraph: String::new(),
            output_paths: vec![out_path.to_string_lossy().to_string()],
            expected: Expected::default(), warnings,
        });
    }

    // ---------------- 主视频参数
    let mut main_idx = plan.main_video;
    if main_idx.is_none() && !plan.timeline.is_empty() { main_idx = Some(plan.timeline[0]); }
    if main_idx.is_none() && !plan.segments.is_empty() { main_idx = Some(plan.segments[0].source); }
    if main_idx.is_none() {
        main_idx = plan.sources.iter().position(|s| ["video", "image", "color", "testsrc"].contains(&s.kind.as_str()))
            .map(|x| x as i64);
    }
    let viz_on = plan.visualize.as_ref().map(|v| v.enabled).unwrap_or(false);
    if main_idx.is_none() && !viz_on && want_video {
        return Err("找不到主视频源；请指定 sources / main_video / visualize".into());
    }
    let (mut w0, mut h0) = main_idx.map(|i| size(&plan.sources[i as usize].size)).unwrap_or((1920, 1080));
    if let Some(i) = main_idx {
        if let Some(m) = media.get(&i) { if let Some(w) = m.width { w0 = w; h0 = m.height.unwrap_or(h0); } }
    }
    let (w, h) = (out.width.unwrap_or(w0), out.height.unwrap_or(h0));
    let fps = out.fps.unwrap_or_else(|| main_idx.map(|i| plan.sources[i as usize].fps).unwrap_or(30));

    let mut audio_idx = plan.main_audio;
    if audio_idx.is_none() {
        // 优先用视频素材自带的原声，其次才是独立音频文件（BGM）
        audio_idx = (0..plan.sources.len() as i64).find(|i| {
            plan.sources[*i as usize].kind == "video" && has_audio(*i)
        });
    }
    if audio_idx.is_none() {
        audio_idx = plan.sources.iter().position(|s| s.kind == "audio").map(|x| x as i64);
    }
    if audio_idx.is_none() {
        audio_idx = (0..plan.sources.len() as i64).find(|i| has_audio(*i));
    }

    let base_duration = out.duration
        .or_else(|| audio_idx.and_then(|i| src_duration(i))).unwrap_or(5.0);
    let synth_duration = base_duration * 1.0_f64.max(1.0 / out.speed.unwrap_or(1.0));

    let mut argv: Vec<String> = vec![ffmpeg_bin(), "-hide_banner".into(), "-y".into()];
    for (i, s) in plan.sources.iter().enumerate() {
        match s.kind.as_str() {
            "color" => argv.extend(["-f".into(), "lavfi".into(), "-t".into(), num(synth_duration),
                "-i".into(), format!("color=c={}:s={}:r={}", s.color, s.size, s.fps)]),
            "testsrc" => argv.extend(["-f".into(), "lavfi".into(), "-t".into(), num(synth_duration),
                "-i".into(), format!("testsrc=s={}:r={}", s.size, s.fps)]),
            "image" => argv.extend(["-loop".into(), "1".into(), "-framerate".into(), s.fps.to_string(),
                "-t".into(), num(synth_duration), "-i".into(),
                resolved[i].clone().unwrap().to_string_lossy().to_string()]),
            _ => argv.extend(["-i".into(), resolved[i].clone().unwrap().to_string_lossy().to_string()]),
        }
    }

    // ---------------- 字幕 / 章节 / 封面 附加输入
    let mut sub_path: Option<PathBuf> = None;
    let mut sub_input_idx: Option<i64> = None;
    let mut subtitle_mode = out.subtitle_mode.clone();
    if !out.subtitles.is_empty() {
        let sp = safe_path(&root, &out.subtitles)?;
        if !sp.is_file() { return Err(format!("字幕文件不存在：{}", out.subtitles)); }
        let mut sp = sp;
        if out.subtitle_offset.abs() > 1e-6 {
            let tag = (out.subtitle_offset * 1000.0).round().to_string().replace('-', "m");
            let ext = sp.extension().and_then(|x| x.to_str()).unwrap_or("srt").to_lowercase();
            let shifted = root.join(format!("_subshift_{tag}.{ext}"));
            let n = shift_subtitle(&sp, &shifted, out.subtitle_offset)?;
            warnings.push(format!("字幕整体平移 {:+.2}s（{} 条时间轴）", out.subtitle_offset, n));
            sp = shifted;
        }
        if subtitle_mode == "soft" {
            if soft_sub_codec(&fmt).is_none() {
                warnings.push(format!("{fmt} 不支持独立字幕轨，已回退为烧录"));
                subtitle_mode = "burn".into();
            } else {
                sub_input_idx = Some(plan.sources.len() as i64);
                argv.extend(["-i".into(), sp.to_string_lossy().to_string()]);
            }
        }
        sub_path = Some(sp);
    }
    let mut chapters_idx: Option<i64> = None;
    if !out.chapters.is_empty() {
        let cp = safe_path(&root, &out.chapters)?;
        if !cp.is_file() { return Err(format!("章节文件不存在：{}", out.chapters)); }
        chapters_idx = Some(plan.sources.len() as i64 + if sub_input_idx.is_some() { 1 } else { 0 });
        argv.extend(["-i".into(), cp.to_string_lossy().to_string()]);
    }
    let mut cover_idx: Option<i64> = None;
    if !out.cover.is_empty() {
        let cv = safe_path(&root, &out.cover)?;
        if !cv.is_file() { return Err(format!("封面图不存在：{}", out.cover)); }
        cover_idx = Some(plan.sources.len() as i64
            + if sub_input_idx.is_some() { 1 } else { 0 }
            + if chapters_idx.is_some() { 1 } else { 0 });
        argv.extend(["-i".into(), cv.to_string_lossy().to_string()]);
    }

    let mut chains: Vec<String> = vec![];
    let mut cur_v = String::new();
    let mut cur_a = String::new();

    // ---------------- 时长预估
    let mut entries = resolve_entries(plan, media);
    if entries.is_empty() {
        if let Some(mi) = main_idx {
            entries = vec![(mi, plan.sources[mi as usize].start, src_duration(mi))];
        }
    }
    let spd = out.speed.unwrap_or(1.0);
    let seg_durations: Vec<f64> = entries.iter().map(|(_, _, d)| d.unwrap_or(0.0) / spd).collect();
    let final_t = if let Some(d) = out.duration { d }
        else if viz_on && audio_idx.is_some() { base_duration / spd }
        else if seg_durations.len() > 1 && seg_durations.iter().all(|x| *x > 0.0) {
            0.1_f64.max(seg_durations.iter().sum::<f64>() - plan.transition * (seg_durations.len() - 1) as f64)
        } else if seg_durations.len() == 1 && seg_durations[0] > 0.0 { seg_durations[0] }
        else { base_duration / spd };
    if out.reverse && final_t > 60.0 {
        warnings.push(format!("倒放需要把 {final_t:.1}s 全部解码进内存，可能较慢"));
    }

    // ---------------- 纯音频输出
    if !want_video {
        let ai = audio_idx.ok_or_else(|| format!("输出 {fmt} 是纯音频格式，但计划里没有音轨"))?;
        cur_a = "[a]".into();
        let single = (ai, plan.sources[ai as usize].start, src_duration(ai));
        chains.push(audio_chain(plan, &out, &cur_a, &[], Some(single), final_t, &plan.audio_tracks)?);
        argv.extend(["-filter_complex".into(), chains.join(";"), "-map".into(), cur_a.clone(),
            "-vn".into(), "-c:a".into(), acodec.clone()]);
        if ["aac", "libmp3lame", "libopus", "libvorbis"].contains(&acodec.as_str()) {
            argv.extend(["-b:a".into(), "192k".into()]);
        }
        if let Some(d) = out.duration { argv.extend(["-t".into(), num(d)]); }
        argv.push(out_path.to_string_lossy().to_string());
        return Ok(CompileResult {
            commands: vec![argv], filtergraph: chains.join(";"),
            output_paths: vec![out_path.to_string_lossy().to_string()],
            expected: Expected { duration: Some(final_t), has_audio: Some(true), ..Default::default() },
            warnings,
        });
    }

    // ---------------- 主视频链
    if let Some(viz) = &plan.visualize {
        if viz.enabled {
            let (vw, vh) = size(&viz.size);
            let vf = if viz.mode == "waves" {
                format!("showwaves=s={vw}x{vh}:mode=line:rate={fps}")
            } else { format!("showspectrum=s={vw}x{vh}:slide=1:mode=combined") };
            chains.push(format!("[{}:a]{vf},{},fps={fps},format=yuv420p[viz]",
                viz.source, scale_pad(even(w), even(h))));
            cur_v = "[viz]".into();
            warnings.push("音频可视化输出的是生成画面，原素材若无音轨会失败".into());
        }
    }

    let mut seg_labels: Vec<String> = vec![];
    if !entries.is_empty() && !viz_on {
        let rot = rotation_filters(&out, media, main_idx, &mut warnings);
        let eqf = eq_filter(&out);
        let blur = out.blur_background || out.resize_mode == "blur";
        for (j, (si, seg_start, seg_dur)) in entries.iter().enumerate() {
            let mut trim = format!("trim=start={}", num(*seg_start));
            if let Some(d) = seg_dur { trim.push_str(&format!(":duration={}", num(*d))); }
            let setpts = if let Some(s) = out.speed {
                format!("setpts=(PTS-STARTPTS)/{}", num(s))
            } else { "setpts=PTS-STARTPTS".into() };
            let mut parts = vec![format!("[{si}:v]"), trim, setpts];
            parts.extend(rot.clone());
            parts.extend(resize_chain(w, h, &out));
            parts.push(format!("fps={fps}"));
            if let Some(e) = &eqf { parts.push(e.clone()); }
            if out.frame_step > 0.0 { parts.push(format!("fps=1/{}", num(out.frame_step))); }
            parts.push("format=yuv420p".into());
            if subtitle_mode == "burn" {
                if let Some(sp) = &sub_path {
                    parts.push(format!("subtitles=filename={}", escape_filter_path(sp)));
                }
            }
            let label = format!("[v{j}]");
            // 输入标签必须紧贴第一个滤镜，不能参与逗号拼接
            let body = format!("[{si}:v]{}", parts[1..].join(","));
            if blur {
                chains.push(format!("{body}[preblur]"));
                chains.push(blur_background_chain("[preblur]", &label, w, h));
            } else { chains.push(format!("{body}{label}")); }
            seg_labels.push(label);
        }
        if seg_labels.len() == 1 {
            cur_v = seg_labels[0].clone();
        } else if plan.transition > 0.0 && seg_durations.iter().all(|x| *x > 0.0) {
            cur_v = seg_labels[0].clone();
            let mut elapsed = seg_durations[0];
            for j in 1..seg_labels.len() {
                let off = 0.0_f64.max(elapsed - plan.transition);
                let nxt = format!("[vx{j}]");
                chains.push(format!("{cur_v}{}xfade=transition=fade:duration={}:offset={}{nxt}",
                    seg_labels[j], num(plan.transition), num(off)));
                elapsed += seg_durations[j] - plan.transition;
                cur_v = nxt;
            }
            warnings.push("xfade 转场已启用；音轨仍是硬切 concat，过渡可能略有偏差".into());
        } else {
            if plan.transition > 0.0 {
                warnings.push("部分片段时长未知，转场退化为直接拼接 concat".into());
            }
            cur_v = "[vcat]".into();
            chains.push(format!("{}concat=n={}:v=1:a=0{}",
                seg_labels.join(""), seg_labels.len(), cur_v));
        }
    }
    if cur_v.is_empty() { return Err("无法构建主视频链".into()); }

    // ---------------- 叠加层 / 文字 / 淡入淡出 / 倒放 / 自定义滤镜
    for (j, ov) in plan.overlays.iter().enumerate() {
        let ov_label = format!("[ov{j}]");
        let sc = ov.scale.clone().unwrap_or_else(|| "iw:ih".into());
        if !sc.chars().all(|c| c.is_ascii_digit() || "x:-".contains(c)) {
            return Err(format!("overlays[{j}].scale 不合法：{sc}"));
        }
        let mut ov_parts = vec![format!("scale={sc}"), "format=rgba".into()];
        if let Some(op) = ov.opacity { ov_parts.push(format!("colorchannelmixer=aa={}", num(op))); }
        chains.push(format!("[{}:v]{}{}", ov.source, ov_parts.join(","), ov_label));
        let (x, y) = if !ov.keyframes.is_empty() {
            (keyframe_expr(&ov.keyframes, "x", ov.x)?, keyframe_expr(&ov.keyframes, "y", ov.y)?)
        } else if let Some(p) = &ov.position { position_xy(p) }
        else { (num(ov.x), num(ov.y)) };
        let mut opts = format!("overlay=x='{x}':y='{y}'");
        if ov.start.is_some() || ov.end.is_some() {
            opts.push_str(&format!(":enable='between(t,{},{})'",
                num(ov.start.unwrap_or(0.0)), num(ov.end.unwrap_or(999999.0))));
        }
        let nxt = format!("[vm{j}]");
        chains.push(format!("{cur_v}{ov_label}{opts}{nxt}"));
        cur_v = nxt;
    }

    let mut tail_filters: Vec<String> = vec![];
    for (j, tx) in out.texts.iter().enumerate() { tail_filters.push(text_filter(tx, &root, j)?); }
    tail_filters.extend(video_fade_filters(&out, final_t));
    if out.reverse { tail_filters.push("reverse".into()); }
    if !plan.custom_filtergraph.is_empty() {
        let checked = check_custom_filtergraph(&plan.custom_filtergraph, &root)?;
        tail_filters.push(checked);
        warnings.push("已启用受白名单校验的 custom_filtergraph".into());
    }
    if !tail_filters.is_empty() {
        let nxt = "[vtail]";
        chains.push(format!("{cur_v}{}{nxt}", tail_filters.join(",")));
        cur_v = nxt.into();
    }
    let vout = "[vout]";
    chains.push(format!("{cur_v}format=yuv420p{vout}"));
    cur_v = vout.into();

    // ---------------- 音频链
    let tracks = plan.audio_tracks.clone();
    if (audio_idx.is_some() || !tracks.is_empty()) && !out.mute && !acodec.is_empty() {
        cur_a = "[aout]".into();
        let a_entries: Vec<Entry> = entries.iter().filter(|e| has_audio(e.0)).cloned().collect();
        if audio_idx.is_none() {
            chains.push(audio_chain(plan, &out, &cur_a, &[], None, final_t, &tracks)?);
        } else if plan.main_audio.is_some() || a_entries.is_empty() {
            let ai = audio_idx.unwrap();
            let single = (ai, plan.sources[ai as usize].start, src_duration(ai));
            chains.push(audio_chain(plan, &out, &cur_a, &[], Some(single), final_t, &tracks)?);
        } else {
            chains.push(audio_chain(plan, &out, &cur_a, &a_entries, None, final_t, &tracks)?);
            if a_entries.len() > 1 && plan.transition > 0.0 {
                warnings.push("画面用了 xfade 转场，音轨仍是硬切 concat，过渡可能略有偏差".into());
            }
        }
        if !tracks.is_empty() {
            warnings.push(format!("已混入 {} 条附加音轨（amix 会做归一化，请用各轨 volume 调平衡）", tracks.len()));
        }
        if let Some(l) = out.loudnorm {
            warnings.push(format!("响度归一化到 {} LUFS（单趟 loudnorm，精度有限）", num(l)));
        }
    }

    // ---------------- 多输出：视频 split + 音频 asplit
    let mut vlabels: Vec<String> = vec![];
    let mut alabels: Vec<String> = vec![];
    if outs.len() > 1 {
        let raw: String = (0..outs.len()).map(|j| format!("[vo{j}]")).collect();
        chains.push(format!("{cur_v}split={}{raw}", outs.len()));
        for (j, o) in outs.iter().enumerate() {
            let mut lab = format!("[vo{j}]");
            let (tw, th) = (o.width.unwrap_or(w), o.height.unwrap_or(h));
            if (tw, th) != (w, h) || o.fps.map(|f| f != fps).unwrap_or(false) {
                let nxt = format!("[vo{j}s]");
                let mut bits = vec![format!("scale={}:{},setsar=1", even(tw), even(th))];
                if let Some(f) = o.fps { if f != fps { bits.push(format!("fps={f}")); } }
                chains.push(format!("{lab}{}{nxt}", bits.join(",")));
                lab = nxt;
            }
            vlabels.push(lab);
        }
        if !cur_a.is_empty() {
            let araw: String = (0..outs.len()).map(|j| format!("[ao{j}]")).collect();
            chains.push(format!("{cur_a}asplit={}{araw}", outs.len()));
            alabels = (0..outs.len()).map(|j| format!("[ao{j}]")).collect();
        } else { alabels = vec![String::new(); outs.len()]; }
    } else {
        vlabels = vec![cur_v.clone()];
        alabels = vec![cur_a.clone()];
    }

    argv.extend(["-filter_complex".into(), chains.join(";")]);

    // ---------------- 图片序列 / HLS 路径整理
    let mut out_paths: Vec<String> = vec![];
    for o in outs.iter_mut() {
        let mut p = safe_path(&root, &o.path)?;
        let f = o.format.clone().unwrap_or_else(|| {
            p.extension().and_then(|x| x.to_str()).unwrap_or("mp4").to_lowercase()
        }).to_lowercase();
        if o.image_sequence && IMAGE_FORMATS.contains(&f.as_str()) && !p.to_string_lossy().contains('%') {
            p = p.with_file_name(format!("{}_%04d.{}", p.file_stem().unwrap().to_string_lossy(), f));
        }
        if let Some(hls) = &o.hls {
            if hls.enabled { p = p.with_file_name(format!("{}.m3u8", p.file_stem().unwrap().to_string_lossy())); }
        }
        o.path = p.file_name().unwrap().to_string_lossy().to_string();
        out_paths.push(p.to_string_lossy().to_string());
    }
    if out.image_sequence || out.frame_step > 0.0 {
        warnings.push("图片序列输出为多个文件；产物路径是模板，校验按目录内匹配文件数进行".into());
    }

    // ---------------- 拼装输出组
    let mut base_cmd = argv.clone();
    for (j, o) in outs.iter().enumerate() {
        let path = &out_paths[j];
        let f = o.format.clone().unwrap_or_else(|| {
            Path::new(path).extension().and_then(|x| x.to_str()).unwrap_or("mp4").to_lowercase()
        }).to_lowercase();
        let (vd, ad, _) = container_defaults(&f).unwrap_or(("libx264", "aac", true));
        let vj = o.vcodec.clone().unwrap_or_else(|| vd.into());
        let aj = o.acodec.clone().unwrap_or_else(|| ad.into());
        let a_j = alabels.get(j).cloned().unwrap_or_default();
        let has_map = !a_j.is_empty() && f != "gif";
        base_cmd.extend(["-map".into(), vlabels[j].clone()]);
        if has_map { base_cmd.extend(["-map".into(), a_j.clone()]); }
        if j == 0 {
            if let Some(si) = sub_input_idx {
                base_cmd.extend(["-map".into(), format!("{si}:s:0?"), "-c:s".into(),
                    soft_sub_codec(&f).unwrap_or("srt").into()]);
            }
            if let Some(ci) = chapters_idx {
                base_cmd.extend(["-map_chapters".into(), ci.to_string()]);
            }
        }
        // 软字幕流通常比视频短，开 -shortest 会截断，所以这时去掉
        let mut oargs = output_args(o, &f, &vj, &aj, has_map, o.fps.unwrap_or(fps), final_t, &mut warnings);
        if j == 0 && sub_input_idx.is_some() {
            if let Some(pos) = oargs.iter().position(|x| x == "-shortest") { oargs.remove(pos); }
        }
        base_cmd.extend(oargs);
        if let Some(ci) = cover_idx {
            if j == 0 {
                base_cmd.extend(["-map".into(), format!("{ci}:v:0"), "-c:v:1".into(),
                    "mjpeg".into(), "-disposition:v:1".into(), "attached_pic".into()]);
                warnings.push("封面图以 attached_pic 附加（mp4 支持有限，mkv 更稳）".into());
            }
        }
        if let Some(hls) = &o.hls {
            if hls.enabled {
                let seg = if hls.segment_filename.is_empty() {
                    format!("{}_%03d.ts", Path::new(path).file_stem().unwrap().to_string_lossy())
                } else { hls.segment_filename.clone() };
                let segp = safe_path(&root, &seg)?;
                base_cmd.extend(["-f".into(), "hls".into(), "-hls_time".into(), num(hls.time),
                    "-hls_playlist_type".into(), hls.playlist_type.clone(),
                    "-hls_segment_filename".into(), segp.to_string_lossy().to_string()]);
                warnings.push(format!("HLS 切片 {}s/片，切片文件：{seg}", num(hls.time)));
            }
        }
        if o.image_sequence {
            base_cmd.extend(["-f".into(), "image2".into(), "-start_number".into(), "0".into()]);
        }
        base_cmd.push(path.clone());
    }

    // ---------------- 2-pass
    if out.two_pass && outs.len() > 1 {
        return Err("2-pass 只支持单输出；多码率请分别执行".into());
    }
    let commands = if out.two_pass {
        let passlog = root.join("_2pass").to_string_lossy().to_string();
        let mut p1 = base_cmd.clone(); p1.pop();
        p1.extend(["-pass".into(), "1".into(), "-passlogfile".into(), passlog.clone(),
                   "-an".into(), "-f".into(), "null".into(), "-".into()]);
        let mut p2 = base_cmd.clone();
        let last = p2.pop().unwrap_or_default();
        p2.extend(["-pass".into(), "2".into(), "-passlogfile".into(), passlog]);
        p2.push(last);
        warnings.push("2-pass 编码：先分析再编码，总耗时约为单遍的两倍".into());
        vec![p1, p2]
    } else { vec![base_cmd] };

    let wh_known = out.resize_mode != "none"
        && !(out.scale_percent.is_some() && out.width.is_none() && out.height.is_none());
    let expected = Expected {
        duration: Some(final_t),
        width: if wh_known { Some(w) } else { None },
        height: if wh_known { Some(h) } else { None },
        fps: if out.frame_step > 0.0 { None } else { Some(fps as f64) },
        has_audio: if !cur_a.is_empty() && !out.mute { Some(true) }
                   else if out.mute { Some(false) } else { None },
    };
    Ok(CompileResult { commands, filtergraph: chains.join(";"),
        output_paths: out_paths, expected, warnings })
}
