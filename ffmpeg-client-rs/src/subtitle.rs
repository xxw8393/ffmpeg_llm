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
    }
}
