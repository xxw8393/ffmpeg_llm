//! 单次语音口令：录音 / 读 wav → 本地 ASR → 文本，再交给现有 chat()。

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::asr::LocalAsrConfig;
use crate::config::UserConfig;
use crate::runner::{extract_speech_audio, ffmpeg_bin};
use crate::subtitle::parse_srt;

const MIN_WAV_BYTES: u64 = 44 + 1600; // 头 + 约 50ms 的 16kHz/16bit 单声道

/// 配置里的 asr_bin 为空时，默认找 PATH 中的 `funasr-mnn`。
pub fn resolve_asr_bin(configured: &str) -> String {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        "funasr-mnn".into()
    } else {
        trimmed.to_string()
    }
}

pub fn asr_config_from_workspace(workspace: impl AsRef<Path>) -> LocalAsrConfig {
    let workspace = workspace.as_ref();
    let cfg = UserConfig::load(workspace);
    let mut asr_bin = resolve_asr_bin(&cfg.asr_bin);
    if asr_bin != "funasr-mnn" {
        asr_bin = crate::config::resolve_workspace_path(workspace, &asr_bin, false);
    } else {
        let packaged = workspace
            .parent()
            .unwrap_or(workspace)
            .join("bin")
            .join(if cfg!(windows) { "funasr-mnn.exe" } else { "funasr-mnn" });
        if packaged.is_file() {
            asr_bin = packaged.to_string_lossy().to_string();
        }
    }
    let mut asr = LocalAsrConfig::new(asr_bin);
    asr.enhance_audio = false;
    let model_dir = crate::config::resolve_workspace_path(workspace, &cfg.asr_model_dir, true);
    if !model_dir.trim().is_empty() {
        asr = asr.with_model_dir(model_dir);
    }
    if !cfg.asr_language.trim().is_empty() {
        asr = asr.with_language(cfg.asr_language);
    }
    asr
}

const ALWAYS_FIXES: &[(&str, &str)] = &[
    ("七二零皮", "720p"),
    ("一零八零皮", "1080p"),
    ("拉夫斯", "LUFS"),
    ("归一话", "归一化"),
    ("旋装", "旋转"),
    ("选转", "旋转"),
    ("玄转", "旋转"),
    ("渲转", "旋转"),
    ("专正", "转正"),
    ("翻装", "翻转"),
    ("镜象", "镜像"),
    ("税印", "水印"),
    ("水应", "水印"),
    ("自幕", "字幕"),
    ("字木", "字幕"),
    ("淡除", "淡出"),
    ("裁减", "裁剪"),
];
const CONTEXT_FIXES: &[(&str, &str)] = &[
    ("到放", "倒放"),
    ("道放", "倒放"),
    ("倒方", "倒放"),
    ("到带", "倒带"),
    ("淡音", "淡入"),
    ("但入", "淡入"),
    ("但出", "淡出"),
    ("想度", "响度"),
    ("快近", "快进"),
    ("满放", "慢放"),
    ("倍素", "倍速"),
];
const COMMAND_CONTEXT: &[&str] = &[
    "画面", "视频", "音频", "字幕", "水印", "旋转", "裁剪", "倒放",
    "淡入", "淡出", "响度", "这个", "这段", "把", "影片", "片子",
];

fn is_cn_numeral(c: char) -> bool {
    matches!(c, '零' | '〇' | '一' | '二' | '两' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千')
}

fn cn_digit(c: char) -> Option<i64> {
    Some(match c {
        '零' | '〇' => 0,
        '一' => 1,
        '二' | '两' => 2,
        '三' => 3,
        '四' => 4,
        '五' => 5,
        '六' => 6,
        '七' => 7,
        '八' => 8,
        '九' => 9,
        _ => return None,
    })
}

fn parse_cn_int(token: &str) -> Option<i64> {
    let s = token.trim();
    if s.is_empty() {
        return None;
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return s.parse().ok();
    }
    let mut total = 0i64;
    let mut num = 0i64;
    for c in s.chars() {
        if let Some(d) = cn_digit(c) {
            num = d;
        } else if c == '十' {
            total += if num == 0 { 1 } else { num } * 10;
            num = 0;
        } else if c == '百' {
            total += if num == 0 { 1 } else { num } * 100;
            num = 0;
        } else if c == '千' {
            total += if num == 0 { 1 } else { num } * 1000;
            num = 0;
        } else {
            return None;
        }
    }
    Some(total + num)
}

fn replace_pairs(text: &str, pairs: &[(&str, &str)]) -> String {
    let mut items: Vec<(&str, &str)> = pairs.to_vec();
    items.sort_by_key(|(src, _)| std::cmp::Reverse(src.chars().count()));
    let mut out = text.to_string();
    for (src, dst) in items {
        out = out.replace(src, dst);
    }
    out
}

fn rewrite_cn_numbers(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i..].starts_with(&['百', '分', '之']) {
            let start = i + 3;
            let mut j = start;
            while j < chars.len() && is_cn_numeral(chars[j]) {
                j += 1;
            }
            if j > start {
                let token: String = chars[start..j].iter().collect();
                if let Some(n) = parse_cn_int(&token) {
                    out.push_str(&n.to_string());
                    out.push('%');
                    i = j;
                    continue;
                }
            }
        }
        if is_cn_numeral(chars[i]) {
            let start = i;
            let mut j = i;
            while j < chars.len() && is_cn_numeral(chars[j]) {
                j += 1;
            }
            if j < chars.len() && matches!(chars[j], '度' | '秒' | '倍' | '%' | '％') {
                let token: String = chars[start..j].iter().collect();
                if let Some(n) = parse_cn_int(&token) {
                    out.push_str(&n.to_string());
                    out.push(chars[j]);
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 把识别文本里的项目口令近音和数字收成规划器能解析的写法。
pub fn normalize_voice_prompt(text: &str) -> String {
    let mut corrected = text.trim().to_string();
    if corrected.is_empty() {
        return corrected;
    }
    corrected = replace_pairs(&corrected, ALWAYS_FIXES);
    if COMMAND_CONTEXT.iter().any(|marker| corrected.contains(marker)) {
        corrected = replace_pairs(&corrected, CONTEXT_FIXES);
    }
    rewrite_cn_numbers(&corrected)
}

/// 把 SRT cue 文本拼成一句口令。空字幕视为识别失败。
pub fn srt_to_prompt(srt: &str) -> Result<String, String> {
    let parts: Vec<String> = parse_srt(srt)
        .into_iter()
        .map(|c| c.text.replace('\n', " "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if parts.is_empty() {
        Err("语音识别结果为空，未执行。".into())
    } else {
        Ok(parts.join(" "))
    }
}

pub fn wav_is_too_short(path: impl AsRef<Path>) -> bool {
    match std::fs::metadata(path.as_ref()) {
        Ok(m) => m.len() < MIN_WAV_BYTES,
        Err(_) => true,
    }
}

/// 构造麦克风录音 argv。`os` 取 `macos` / `linux` / `windows`。
pub fn record_argv_for(os: &str, dst: &Path, device: Option<&str>) -> Result<Vec<String>, String> {
    let (fmt, default_dev) = match os {
        "macos" => ("avfoundation", ":0"),
        "linux" => ("pulse", "default"),
        "windows" => ("dshow", "audio=Microphone"),
        other => return Err(format!("不支持的录音平台：{other}")),
    };
    let input = device
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_dev);
    Ok(vec![
        ffmpeg_bin(),
        "-hide_banner".into(),
        "-y".into(),
        "-f".into(),
        fmt.into(),
        "-i".into(),
        input.into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        "16000".into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        dst.to_string_lossy().to_string(),
    ])
}

fn current_os() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// 从麦克风录音，直到用户按回车。需要交互式 stdin。
pub fn record_until_enter(dst: impl AsRef<Path>) -> Result<PathBuf, String> {
    if !io::stdin().is_terminal() {
        return Err("当前不是交互终端，无法录音。请改用 --voice-file <wav>。".into());
    }
    let dst = dst.as_ref().to_path_buf();
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建录音目录失败：{e}"))?;
    }
    let device = std::env::var("FFMPEG_AUDIO_DEVICE").ok();
    let argv = record_argv_for(current_os(), &dst, device.as_deref())?;
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动录音失败：{e}"))?;

    eprintln!("正在录音，按回车结束…");
    let mut line = String::new();
    io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| format!("读取回车失败：{e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("等待录音结束失败：{e}"))?;
    if !dst.is_file() || wav_is_too_short(&dst) {
        let tail = String::from_utf8_lossy(&output.stderr);
        let tail = tail.chars().rev().take(400).collect::<String>().chars().rev().collect::<String>();
        return Err(format!(
            "录音失败或音频过短。请检查麦克风权限，或设置 FFMPEG_AUDIO_DEVICE。\n{tail}"
        ));
    }
    Ok(dst)
}

/// 把 wav 规范成 16kHz 单声道后调用本地 ASR，返回未纠错的识别原文。
pub fn transcribe_wav_raw(
    cfg: &LocalAsrConfig,
    wav: impl AsRef<Path>,
    work_dir: impl AsRef<Path>,
) -> Result<String, String> {
    let wav = wav.as_ref();
    if !wav.is_file() {
        return Err(format!("找不到语音文件：{}", wav.display()));
    }
    if wav_is_too_short(wav) {
        return Err("语音文件过短或为空，未执行。".into());
    }
    let work_dir = work_dir.as_ref();
    std::fs::create_dir_all(work_dir).map_err(|e| format!("创建工作目录失败：{e}"))?;
    let speech = work_dir.join("voice.speech.wav");
    let srt = work_dir.join("voice.srt");
    let ext = extract_speech_audio(wav, &speech, 16000, 1, cfg.enhance_audio);
    let asr_wav = if ext.ok { speech.as_path() } else { wav };
    cfg.transcribe_wav(asr_wav, &srt)?;
    let content = std::fs::read_to_string(&srt).map_err(|e| format!("读取识别字幕失败：{e}"))?;
    srt_to_prompt(&content)
}

/// 把 wav（或其它音频）规范成 16kHz 单声道后，调用本地 ASR，返回纠错后的口令文本。
pub fn transcribe_wav_to_prompt(
    cfg: &LocalAsrConfig,
    wav: impl AsRef<Path>,
    work_dir: impl AsRef<Path>,
) -> Result<String, String> {
    Ok(normalize_voice_prompt(&transcribe_wav_raw(cfg, wav, work_dir)?))
}

/// CLI 入口：`--voice` 录音，或 `--voice-file` 读文件，返回口令文本。
pub fn capture_voice_prompt(
    workspace: impl AsRef<Path>,
    voice_file: Option<&str>,
) -> Result<String, String> {
    let workspace = workspace.as_ref();
    std::fs::create_dir_all(workspace).map_err(|e| format!("创建工作区失败：{e}"))?;
    let voice_dir = workspace.join("_voice");
    std::fs::create_dir_all(&voice_dir).map_err(|e| format!("创建语音目录失败：{e}"))?;
    let wav = if let Some(path) = voice_file {
        PathBuf::from(path)
    } else {
        record_until_enter(voice_dir.join("cmd.wav"))?
    };
    let cfg = asr_config_from_workspace(workspace);
    let raw = transcribe_wav_raw(&cfg, &wav, &voice_dir)?;
    let text = normalize_voice_prompt(&raw);
    eprintln!("识别结果：{raw}");
    if text != raw {
        eprintln!("纠错后：{text}");
    }
    Ok(text)
}
