//! 零依赖高级剪辑工作流（Rust 主力版）：
//! 1. 一键社媒适配导出预设（douyin / xiaohongshu / bilibili / youtube）
//! 2. 画面 + 音频联合去片头/片尾边界计算
//! 3. 自动生成 `;FFMETADATA1` 章节文件

use crate::schema::Plan;

/// 将社媒平台预设应用到 Plan 主输出。
pub fn apply_social_preset(plan: &mut Plan, platform: &str) -> Result<(), String> {
    let key = platform.trim().to_lowercase();
    let (w, h, fps, mode, blur, loudnorm, crf, fmt) = match key.as_str() {
        "douyin" => (1080, 1920, 30, "blur", true, -16.0, 23, "mp4"),
        "xiaohongshu" => (1080, 1440, 30, "blur", true, -16.0, 22, "mp4"),
        "bilibili" => (1920, 1080, 30, "fit", false, -16.0, 20, "mp4"),
        "youtube" => (1920, 1080, 30, "fit", false, -14.0, 20, "mp4"),
        _ => {
            return Err(format!(
                "不支持的社媒预设：{platform}（可选：douyin / xiaohongshu / bilibili / youtube）"
            ))
        }
    };
    plan.output.width = Some(w);
    plan.output.height = Some(h);
    plan.output.fps = Some(fps);
    plan.output.resize_mode = mode.to_string();
    plan.output.blur_background = blur;
    plan.output.loudnorm = Some(loudnorm);
    plan.output.crf = crf;
    plan.output.format = Some(fmt.to_string());
    Ok(())
}

/// 根据黑屏与静音区间计算建议裁剪的 `(start, end)` 边界。
pub fn compute_trim_bounds(
    duration: f64,
    black_intervals: &[(f64, f64)],
    silence_intervals: &[(f64, f64)],
    edge_tol: f64,
) -> (f64, f64) {
    let mut start = 0.0_f64;
    let mut end = duration.max(0.0);
    for intervals in [black_intervals, silence_intervals] {
        for &(s, e) in intervals {
            if s <= edge_tol && e > start && e < end {
                start = start.max(e);
            }
            if e >= end - edge_tol && s < end && s > start {
                end = end.min(s);
            }
        }
    }
    if end <= start {
        return (0.0, duration.max(0.0));
    }
    ((start * 1000.0).round() / 1000.0, (end * 1000.0).round() / 1000.0)
}

/// 生成 FFmpeg `;FFMETADATA1` 章节文件内容（毫秒精度）。
pub fn build_ffmetadata_chapters(chapters: &[(f64, f64, &str)], title: &str) -> String {
    let mut lines = vec![";FFMETADATA1".to_string()];
    if !title.is_empty() {
        lines.push(format!("title={title}"));
    }
    for &(start_s, end_s, ch_title) in chapters {
        let s_ms = (start_s * 1000.0).round().max(0.0) as u64;
        let e_ms = ((end_s * 1000.0).round().max(0.0) as u64).max(s_ms + 1);
        lines.push(String::new());
        lines.push("[CHAPTER]".into());
        lines.push("TIMEBASE=1/1000".into());
        lines.push(format!("START={s_ms}"));
        lines.push(format!("END={e_ms}"));
        lines.push(format!("title={ch_title}"));
    }
    format!("{}\n", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_trim_and_chapters() {
        let mut p = Plan::default();
        apply_social_preset(&mut p, "douyin").unwrap();
        assert_eq!(p.output.width, Some(1080));
        assert_eq!(p.output.height, Some(1920));
        assert!(p.output.blur_background);

        let (s, e) = compute_trim_bounds(30.0, &[(0.0, 1.5)], &[(28.0, 30.0)], 0.25);
        assert_eq!((s, e), (1.5, 28.0));

        let meta = build_ffmetadata_chapters(&[(0.0, 10.0, "开场"), (10.0, 30.0, "正文")], "Demo");
        assert!(meta.contains(";FFMETADATA1"));
        assert!(meta.contains("START=10000"));
        assert!(meta.contains("title=正文"));

        assert_eq!(resolve_asr_language("zh", 0.85, 0.7), "zh");
        assert_eq!(resolve_asr_language("en", 0.5, 0.7), "auto");
        assert_eq!(resolve_asr_language("unknown", 0.99, 0.7), "auto");
    }
}

/// 根据关键帧/封面识别的语言与置信度决定 ASR 语种；低置信度或 unknown 时回退 `"auto"`。
pub fn resolve_asr_language<'a>(lang: &'a str, confidence: f64, min_confidence: f64) -> &'a str {
    let trimmed = lang.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("none")
        || confidence < min_confidence
    {
        "auto"
    } else {
        trimmed
    }
}

/// 借鉴 auto-editor：将静音区间转为带前后 `margin` 缓冲的保留片段，并合并过短碎片段。
pub fn compute_keep_segments_with_margin(
    duration: f64,
    silence_intervals: &[(f64, f64)],
    margin: f64,
    min_segment: f64,
) -> Vec<(f64, f64)> {
    let total = duration.max(0.0);
    if total == 0.0 {
        return vec![];
    }
    let mut sil: Vec<(f64, f64)> = silence_intervals
        .iter()
        .filter_map(|&(s, e)| {
            let ns = (s + margin).max(0.0);
            let ne = (e - margin).min(total);
            if ne > ns { Some((ns, ne)) } else { None }
        })
        .collect();
    sil.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut keeps = Vec::new();
    let mut cur = 0.0_f64;
    for (s, e) in sil {
        if s > cur {
            keeps.push((cur, s));
        }
        cur = cur.max(e);
    }
    if cur < total {
        keeps.push((cur, total));
    }

    // 合并/过滤过短片段
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (s, e) in keeps {
        if e - s < min_segment {
            if let Some(last) = merged.last_mut() {
                last.1 = e;
            }
        } else {
            merged.push(((s * 1000.0).round() / 1000.0, (e * 1000.0).round() / 1000.0));
        }
    }
    merged
}

/// 借鉴 yt-dlp：渲染输出文件名模板，例如 `"{stem}_{preset}_{height}p.{ext}"`。
pub fn render_output_template(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for &(k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// 借鉴 Editly / Remotion：替换 JSON Pipeline 中的 `{{var}}` 模板变量。
pub fn render_pipeline_template(pipeline_json: &str, vars: &[(&str, &str)]) -> String {
    let mut out = pipeline_json.to_string();
    for &(k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

fn secs_to_tc(secs: f64, fps: u32) -> String {
    let f = fps.max(1) as f64;
    let total_frames = (secs.max(0.0) * f).round() as u64;
    let frames = total_frames % (fps.max(1) as u64);
    let total_s = total_frames / (fps.max(1) as u64);
    let s = total_s % 60;
    let m = (total_s / 60) % 60;
    let h = total_s / 3600;
    format!("{h:02}:{m:02}:{s:02}:{frames:02}")
}

/// 导出标准 CMX 3600 EDL 时间线，可直接导入 DaVinci Resolve / Premiere Pro 微调。
pub fn export_edl(segments: &[(f64, f64)], title: &str, fps: u32) -> String {
    let mut lines = vec![
        format!("TITLE: {}", if title.is_empty() { "ffmpeg_client" } else { title }),
        "FCM: NON-DROP FRAME".to_string(),
        String::new(),
    ];
    let mut rec_cur = 0.0_f64;
    for (i, &(s, e)) in segments.iter().enumerate() {
        let dur = (e - s).max(0.0);
        let rec_end = rec_cur + dur;
        lines.push(format!(
            "{:03}  AX       V     C        {} {} {} {}",
            i + 1,
            secs_to_tc(s, fps),
            secs_to_tc(e, fps),
            secs_to_tc(rec_cur, fps),
            secs_to_tc(rec_end, fps),
        ));
        rec_cur = rec_end;
    }
    format!("{}\n", lines.join("\n"))
}

#[cfg(test)]
mod extra_tests {
    use super::*;

    #[test]
    fn jump_cut_templates_and_edl() {
        let keeps = compute_keep_segments_with_margin(20.0, &[(5.0, 10.0)], 0.1, 0.5);
        assert_eq!(keeps, vec![(0.0, 5.1), (9.9, 20.0)]);

        let name = render_output_template("{stem}_{preset}_{height}p.{ext}", &[
            ("stem", "demo"), ("preset", "douyin"), ("height", "1920"), ("ext", "mp4"),
        ]);
        assert_eq!(name, "demo_douyin_1920p.mp4");

        let pipe = render_pipeline_template(r#"{"path":"{{input}}"}"#, &[("input", "a.mp4")]);
        assert_eq!(pipe, r#"{"path":"a.mp4"}"#);

        let edl = export_edl(&[(0.0, 5.0), (10.0, 15.0)], "Demo", 30);
        assert!(edl.contains("TITLE: Demo"));
        assert!(edl.contains("001  AX       V     C"));
        assert!(edl.contains("00:00:10:00"));
    }
}
