//! 零依赖 SRT 字幕解析、序列化与双语合并。

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SrtCue {
    pub index: usize,
    pub start: String,
    pub end: String,
    pub text: String,
}

fn is_timestamp_line(line: &str) -> Option<(String, String)> {
    let mut parts = line.split("-->");
    let start = parts.next()?.trim();
    let end_part = parts.next()?.trim();
    let end = end_part.split_whitespace().next()?;
    if start.contains(':') && end.contains(':') {
        Some((start.to_string(), end.to_string()))
    } else {
        None
    }
}

/// 解析 SRT 字幕文本，严格保留序号与时间轴。
pub fn parse_srt(content: &str) -> Vec<SrtCue> {
    let mut cues = Vec::new();
    let normalized = content.replace("\r\n", "\n");
    for block in normalized.trim().split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        if lines.len() < 2 {
            continue;
        }
        let mut pos = 0;
        let mut index = cues.len() + 1;
        if let Ok(n) = lines[0].trim().parse::<usize>() {
            index = n;
            pos = 1;
        }
        if pos >= lines.len() {
            continue;
        }
        if let Some((start, end)) = is_timestamp_line(lines[pos]) {
            let text = lines[pos + 1..].join("\n").trim().to_string();
            cues.push(SrtCue { index, start, end, text });
        }
    }
    cues
}

/// 将 SrtCue 列表序列化回标准 SRT 文本。
pub fn format_srt(cues: &[SrtCue]) -> String {
    if cues.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = cues
        .iter()
        .map(|c| format!("{}\n{} --> {}\n{}", c.index, c.start, c.end, c.text))
        .collect();
    format!("{}\n", parts.join("\n\n"))
}

/// 将原文 SRT 与译文 SRT 按序号/顺序合并为双语 SRT（原文在上、译文在下）。
pub fn format_bilingual_srt(src_srt: &str, translated_srt: &str) -> String {
    let src_cues = parse_srt(src_srt);
    let dst_cues = parse_srt(translated_srt);
    let merged: Vec<SrtCue> = src_cues
        .into_iter()
        .enumerate()
        .map(|(i, sc)| {
            let dt = dst_cues.get(i).map(|d| d.text.as_str()).unwrap_or("");
            let text = if !dt.is_empty() && dt != sc.text {
                format!("{}\n{}", sc.text, dt)
            } else {
                sc.text
            };
            SrtCue {
                index: sc.index,
                start: sc.start,
                end: sc.end,
                text,
            }
        })
        .collect();
    format_srt(&merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_roundtrip_and_bilingual() {
        let en = "1\n00:00:00,000 --> 00:00:02,000\nHello\n";
        let zh = "1\n00:00:00,000 --> 00:00:02,000\n你好\n";
        let cues = parse_srt(en);
        assert_eq!(cues.len(), 1);
        assert_eq!(format_srt(&cues), en);
        assert!(format_bilingual_srt(en, zh).contains("Hello\n你好"));

        assert_eq!(wrap_subtitle_text("一二三四五六七八", 4), "一二三四\n五六七八");
        let vtt = to_vtt(&cues);
        assert!(vtt.starts_with("WEBVTT\n"));
        assert!(vtt.contains("00:00:00.000 --> 00:00:02.000"));
        let ass = to_ass(&cues, "Demo", "Microsoft YaHei", 48);
        assert!(ass.contains("[Script Info]"));
        assert!(ass.contains("Dialogue: 0,0:00:00.00,0:00:02.00"));
    }
}

/// 借鉴 VideoLingo：按字符数自动折行，避免手机竖屏字幕挤成一团。
pub fn wrap_subtitle_text(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return text.to_string();
    }
    let mut lines = Vec::new();
    for raw_line in text.lines() {
        let chars: Vec<char> = raw_line.chars().collect();
        if chars.len() <= max_chars {
            lines.push(raw_line.to_string());
        } else {
            for chunk in chars.chunks(max_chars) {
                lines.push(chunk.iter().collect());
            }
        }
    }
    lines.join("\n")
}

/// 导出 WebVTT (`.vtt`) 字幕格式。
pub fn to_vtt(cues: &[SrtCue]) -> String {
    let mut out = vec!["WEBVTT".to_string(), String::new()];
    for c in cues {
        out.push(format!(
            "{} --> {}",
            c.start.replace(',', "."),
            c.end.replace(',', ".")
        ));
        out.push(c.text.clone());
        out.push(String::new());
    }
    out.join("\n")
}

fn srt_time_to_ass(ts: &str) -> String {
    let normalized = ts.replace(',', ".");
    let mut parts = normalized.split(':');
    let h: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    let m = parts.next().unwrap_or("00");
    let s_ms = parts.next().unwrap_or("00.000");
    let mut sm = s_ms.split('.');
    let s = sm.next().unwrap_or("00");
    let ms = sm.next().unwrap_or("000");
    let cs = ms.chars().take(2).collect::<String>();
    format!("{h}:{m}:{s}.{cs:0<2}")
}

/// 导出带描边/阴影样式预设的 ASS (`.ass`) 字幕格式。
pub fn to_ass(cues: &[SrtCue], title: &str, font_name: &str, font_size: u32) -> String {
    let mut lines = vec![
        "[Script Info]".to_string(),
        format!("Title: {title}"),
        "ScriptType: v4.00+".to_string(),
        "PlayResX: 1080".to_string(),
        "PlayResY: 1920".to_string(),
        String::new(),
        "[V4+ Styles]".to_string(),
        "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding".to_string(),
        format!("Style: Default,{font_name},{font_size},&H00FFFFFF,&H0000FFFF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,3,1,2,40,40,80,1"),
        String::new(),
        "[Events]".to_string(),
        "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text".to_string(),
    ];
    for c in cues {
        let text = c.text.replace('\n', r"\N");
        lines.push(format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}",
            srt_time_to_ass(&c.start),
            srt_time_to_ass(&c.end),
            text
        ));
    }
    format!("{}\n", lines.join("\n"))
}
