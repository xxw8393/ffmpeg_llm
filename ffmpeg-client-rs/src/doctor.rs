//! 一键环境体检（借鉴 yt-dlp）：检查 ffmpeg / ffprobe、关键编码器、关键滤镜与本地 ASR 二进制。

use std::process::Command;

use crate::json::{jarr, jbool, jobj, jstr, Json};
use crate::runner::{ffmpeg_bin, ffprobe_bin};

const KEY_ENCODERS: &[&str] = &["libx264", "libx265", "libvpx-vp9", "libopus", "libmp3lame"];
const KEY_FILTERS: &[&str] = &[
    "subtitles", "drawtext", "afftdn", "arnndn", "delogo", "loudnorm", "palettegen", "boxblur",
];

fn first_line(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    s.lines().next().map(|l| l.trim().to_string())
}

fn check_list(bin: &str, flag: &str, names: &[&str]) -> Vec<(String, bool)> {
    let out = Command::new(bin).args(["-hide_banner", flag]).output();
    let text = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => String::new(),
    };
    names
        .iter()
        .map(|&name| {
            let found = text.lines().any(|l| {
                l.split_whitespace().nth(1).map(|tok| tok == name).unwrap_or(false)
            });
            (name.to_string(), found)
        })
        .collect()
}

pub fn run_doctor(as_json: bool) {
    let ff = ffmpeg_bin();
    let fp = ffprobe_bin();
    let ff_ver = first_line(&ff, &["-version"]);
    let fp_ver = first_line(&fp, &["-version"]);
    let encs = if ff_ver.is_some() {
        check_list(&ff, "-encoders", KEY_ENCODERS)
    } else {
        KEY_ENCODERS.iter().map(|&n| (n.to_string(), false)).collect()
    };
    let filters = if ff_ver.is_some() {
        check_list(&ff, "-filters", KEY_FILTERS)
    } else {
        KEY_FILTERS.iter().map(|&n| (n.to_string(), false)).collect()
    };
    let has_funasr = Command::new("funasr-mnn").arg("--help").output().is_ok();

    if as_json {
        let enc_json = jobj(encs.iter().map(|(k, v)| (k.as_str(), jbool(*v))).collect());
        let flt_json = jobj(filters.iter().map(|(k, v)| (k.as_str(), jbool(*v))).collect());
        let out = jobj(vec![
            ("ffmpeg", ff_ver.as_deref().map(jstr).unwrap_or(Json::Null)),
            ("ffprobe", fp_ver.as_deref().map(jstr).unwrap_or(Json::Null)),
            ("encoders", enc_json),
            ("filters", flt_json),
            ("funasr_mnn", jbool(has_funasr)),
            ("ok", jbool(ff_ver.is_some() && fp_ver.is_some())),
        ]);
        println!("{}", out.pretty());
        return;
    }

    println!("ffmpeg-client 环境体检：");
    println!("  ffmpeg:      {}", ff_ver.as_deref().unwrap_or("❌ 未找到（请安装完整版 FFmpeg 或设置 FFMPEG_BIN）"));
    println!("  ffprobe:     {}", fp_ver.as_deref().unwrap_or("❌ 未找到（请安装完整版 FFmpeg 或设置 FFPROBE_BIN）"));
    println!("  funasr-mnn:  {}", if has_funasr { "✅ 可用" } else { "⚠ 未在 PATH 中找到（可选，本地 ASR 用）" });
    let miss_enc: Vec<&str> = encs.iter().filter(|(_, ok)| !*ok).map(|(k, _)| k.as_str()).collect();
    let miss_flt: Vec<&str> = filters.iter().filter(|(_, ok)| !*ok).map(|(k, _)| k.as_str()).collect();
    println!(
        "  关键编码器:  {}",
        if miss_enc.is_empty() {
            "✅ 全部就绪".to_string()
        } else {
            format!("⚠ 缺失：{}", miss_enc.join(", "))
        }
    );
    println!(
        "  关键滤镜:    {}",
        if miss_flt.is_empty() {
            "✅ 全部就绪".to_string()
        } else {
            format!("⚠ 缺失：{}", miss_flt.join(", "))
        }
    );
    let _ = jarr; // keep import clean if unused
}
