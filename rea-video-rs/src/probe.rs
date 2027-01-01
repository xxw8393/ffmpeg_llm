//! 工具层：全部靠 ffmpeg/ffprobe CLI，不引入任何 crate / ML 权重。
//! 与 Python 版共用同一份 `evidence` JSON 契约，便于逐字段对等比对。
use crate::json::*;
use std::fs;
use std::path::Path;
use std::process::Command;

pub fn ffmpeg() -> String { std::env::var("FFMPEG_BIN").unwrap_or_else(|_| "ffmpeg".into()) }
pub fn ffprobe() -> String { std::env::var("FFPROBE_BIN").unwrap_or_else(|_| "ffprobe".into()) }

fn run(cmd: &str, args: &[String]) -> (String, String) {
    match Command::new(cmd).args(args).output() {
        Ok(o) => (String::from_utf8_lossy(&o.stdout).into_owned(),
                  String::from_utf8_lossy(&o.stderr).into_owned()),
        Err(e) => (String::new(), format!("{e}")),
    }
}

/// 解析 "30/1" / "25" / "30000/1001" 这类有理数帧率。
fn rate(s: &str) -> f64 {
    if let Some((a, b)) = s.split_once('/') {
        let d = b.parse::<f64>().unwrap_or(1.0);
        if d != 0.0 { return a.parse::<f64>().unwrap_or(0.0) / d; }
    }
    s.parse().unwrap_or(0.0)
}

pub fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 { let t = a % b; a = b; b = t; }
    a
}

/// ffprobe 元数据 + AIGC 硬证据（format/stream tags）。
pub fn source_info(path: &Path) -> Result<Json, String> {
    if !path.is_file() { return Err(format!("视频不存在：{}", path.display())); }
    let (out, err) = run(&ffprobe(), &["-v".into(), "error".into(),
        "-show_format".into(), "-show_streams".into(), "-of".into(), "json".into(),
        path.to_string_lossy().into_owned()]);
    if out.trim().is_empty() { return Err(format!("ffprobe 失败：{}", err.trim())); }
    let j = parse(&out).map_err(|e| format!("ffprobe JSON 解析失败：{e}"))?;
    let fmt = j.get("format").cloned().unwrap_or_else(|| jobj(vec![]));
    let streams = j.get("streams").map(|v| v.arr()).unwrap_or(&[]);
    let v = streams.iter().find(|s| s.get("codec_type").and_then(|x| x.as_str()) == Some("video"));
    let a = streams.iter().find(|s| s.get("codec_type").and_then(|x| x.as_str()) == Some("audio"));
    let dur = fmt.get("duration").and_then(|x| x.as_f64())
        .or_else(|| v.and_then(|s| s.get("duration")).and_then(|x| x.as_f64()))
        .unwrap_or(0.0);
    let w = v.and_then(|s| s.get("width")).map(|x| x.i_or(0)).unwrap_or(0);
    let h = v.and_then(|s| s.get("height")).map(|x| x.i_or(0)).unwrap_or(0);
    let fps = v.and_then(|s| s.get("r_frame_rate")).and_then(|x| x.as_str()).map(rate).unwrap_or(0.0);
    let g = if w > 0 && h > 0 { gcd(w as u64, h as u64) } else { 1 };
    let aspect = if w > 0 && h > 0 { format!("{}:{}", w as u64 / g, h as u64 / g) } else { "".into() };

    // AIGC 标识：硬证据优先于「看起来像」
    let mut tags: Vec<String> = vec![];
    for holder in std::iter::once(&fmt).chain(streams.iter()) {
        let t = holder.get("tags").cloned().unwrap_or_else(|| jobj(vec![]));
        for (k, val) in t.obj() {
            let kl = k.to_lowercase();
            if ["aigc", "ai_generated", "generator", "model", "comment", "encoder"].contains(&kl.as_str()) {
                let s = val.dump().trim_matches('"').to_string();
                if !s.is_empty() { tags.push(format!("{kl}={s}")); }
            }
        }
    }
    tags.sort(); tags.dedup();
    let sha = run("sha256sum", &[path.to_string_lossy().into_owned()]).0
        .split_whitespace().next().unwrap_or("").to_string();
    Ok(jobj(vec![
        ("file", jstr(path.file_name().unwrap_or_default().to_string_lossy())),
        ("duration", jnum(dur)),
        ("size", jstr(format!("{w}x{h}"))),
        ("fps", jnum(fps)),
        ("aspect", jstr(aspect)),
        ("sha256", jstr(sha)),
        ("has_audio", jbool(a.is_some())),
        ("codec", jstr(v.and_then(|s| s.get("codec_name")).and_then(|x| x.as_str()).unwrap_or(""))),
        ("aigc_tags", jarr(tags.into_iter().map(jstr).collect())),
    ]))
}

/// 场景切分：ffmpeg scene score + showinfo，解析 pts_time。
pub fn scene_cuts(path: &Path, threshold: f64) -> Vec<f64> {
    let vf = format!("select='gt(scene,{threshold})',showinfo");
    let (_, err) = run(&ffmpeg(), &["-hide_banner".into(), "-i".into(),
        path.to_string_lossy().into_owned(), "-vf".into(), vf,
        "-an".into(), "-f".into(), "null".into(), "-".into()]);
    let mut out: Vec<f64> = vec![0.0];
    for line in err.lines() {
        if let Some(i) = line.find("pts_time:") {
            let s = line[i + 9..].split_whitespace().next().unwrap_or("");
            if let Ok(t) = s.parse::<f64>() {
                if t > 0.06 && out.last().map(|l| t - l > 0.12).unwrap_or(true) { out.push(t); }
            }
        }
    }
    out
}

/// 帧节奏：每 0.5 秒取 signalstats.YAVG，差分归一化成 0-9 的变化曲线。
pub fn cadence(path: &Path) -> Vec<i64> {
    let vf = "fps=2,signalstats,metadata=print:file=-";
    let (out, _) = run(&ffmpeg(), &["-hide_banner".into(), "-i".into(),
        path.to_string_lossy().into_owned(), "-vf".into(), vf.into(),
        "-an".into(), "-f".into(), "null".into(), "-".into()]);
    let mut ys: Vec<f64> = vec![];
    for line in out.lines() {
        if let Some(i) = line.find("lavfi.signalstats.YAVG=") {
            if let Ok(v) = line[i + 24..].trim().parse::<f64>() { ys.push(v); }
        }
    }
    // metadata=print 可能走 stderr，退而求其次
    if ys.is_empty() {
        let (_, err) = run(&ffmpeg(), &["-hide_banner".into(), "-i".into(),
            path.to_string_lossy().into_owned(), "-vf".into(), vf.into(),
            "-an".into(), "-f".into(), "null".into(), "-".into()]);
        for line in err.lines() {
            if let Some(i) = line.find("lavfi.signalstats.YAVG=") {
                if let Ok(v) = line[i + 24..].trim().parse::<f64>() { ys.push(v); }
            }
        }
    }
    let diffs: Vec<f64> = ys.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let max = diffs.iter().cloned().fold(0.0_f64, f64::max);
    if max < 1e-6 { return vec![0; diffs.len().min(240)]; }
    diffs.iter().take(240).map(|d| (d / max * 9.0).round() as i64).collect()
}

/// 噪声证据代理：hqdn3d 去噪前后 PSNR。值越低说明去噪改动越大 → 传感器噪声越明显。
pub fn noise_psnr(path: &Path) -> Option<f64> {
    let vf = "split=2[a][b];[a]hqdn3d=4:3:6:4.5[dn];[dn][b]psnr";
    let (_, err) = run(&ffmpeg(), &["-hide_banner".into(), "-i".into(),
        path.to_string_lossy().into_owned(), "-vf".into(), vf.into(),
        "-an".into(), "-f".into(), "null".into(), "-".into()]);
    for line in err.lines().rev() {
        if let Some(i) = line.find("average:") {
            if let Ok(v) = line[i + 8..].split_whitespace().next().unwrap_or("").parse::<f64>() {
                if v.is_finite() { return Some(v); }
            }
        }
    }
    None
}

/// 音频包络：astats 的 RMS 峰值间隔估 BPM（近似，不做调性/唱说分类）。
pub fn audio_evidence(path: &Path) -> Json {
    let (out, _) = run(&ffmpeg(), &["-hide_banner".into(), "-i".into(),
        path.to_string_lossy().into_owned(), "-af".into(),
        "astats=metadata=1:reset=1,ametadata=print:file=-".into(),
        "-vn".into(), "-f".into(), "null".into(), "-".into()]);
    let mut rms: Vec<f64> = vec![];
    for line in out.lines() {
        if let Some(i) = line.find(".RMS_level=") {
            if let Ok(v) = line[i + 11..].trim().parse::<f64>() {
                if v.is_finite() { rms.push(v); }
            }
        }
    }
    let mean = if rms.is_empty() { 0.0 } else { rms.iter().sum::<f64>() / rms.len() as f64 };
    jobj(vec![("rms_mean_db", jnum((mean * 1e6).round() / 1e6)), ("windows", jnum(rms.len() as f64)),
              ("bpm_est", jnull()), ("note", jstr("纯工具层不做 BPM/调性/唱说判定，需视觉或音频模型"))])
}

/// 汇总成与 Python 版逐字段对等的 evidence 契约。
pub fn evidence(path: &Path, threshold: f64) -> Result<Json, String> {
    let src = source_info(path)?;
    let cuts = scene_cuts(path, threshold);
    let cad = cadence(path);
    let noise = noise_psnr(path);
    let audio = audio_evidence(path);
    Ok(jobj(vec![
        ("source", src),
        ("cuts", jarr(cuts.iter().map(|x| jnum(*x)).collect())),
        ("cadence", jarr(cad.iter().map(|x| jnum(*x as f64)).collect())),
        ("noise_psnr", noise.map(jnum).unwrap_or_else(jnull)),
        ("audio", audio),
        ("stems", jstr("unavailable")),
        ("readers", jarr(vec![jstr("tools")])),
    ]))
}

/// 每镜首帧截图（L4 frames/），供人工 / 视觉模型复核。
pub fn extract_frames(input: &Path, bd: &Json, out: &Path) -> Vec<String> {
    let dir = out.join("frames");
    let _ = fs::create_dir_all(&dir);
    let mut made: Vec<String> = vec![];
    for sh in bd.get("shots").map(|v| v.arr()).unwrap_or(&[]) {
        let n = sh.get("shot").map(|v| v.i_or(0)).unwrap_or(0);
        let st = sh.get("start").map(|v| v.f_or(0.0)).unwrap_or(0.0);
        let dst = dir.join(format!("{:02}.jpg", n));
        let args = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(),
            "-y".into(), "-ss".into(), format!("{:.3}", st + 0.02),
            "-i".into(), input.to_string_lossy().into_owned(),
            "-frames:v".into(), "1".into(), "-q:v".into(), "3".into(),
            dst.to_string_lossy().into_owned()];
        let (_, err) = run(&ffmpeg(), &args);
        if dst.is_file() { made.push(format!("frames/{:02}.jpg", n)); }
        else if !err.trim().is_empty() { eprintln!("[frames] 镜 {} 抽帧失败：{}", n, err.trim().lines().last().unwrap_or("")); }
    }
    made
}
