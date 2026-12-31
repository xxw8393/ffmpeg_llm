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
    let chosen = device
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_dev);
    let input = if os == "windows" && !chosen.starts_with("audio=") && !chosen.starts_with("video=") {
        format!("audio={chosen}")
    } else if os == "macos" && !chosen.contains(':') {
        format!(":{chosen}")
    } else {
        chosen.to_string()
    };
    Ok(vec![
        ffmpeg_bin(),
        "-hide_banner".into(),
        "-y".into(),
        "-f".into(),
        fmt.into(),
        "-i".into(),
        input,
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

/// 环境变量 FFMPEG_AUDIO_DEVICE 优先于 config.json 的 audio_device。
pub fn audio_device_from(env: &str, configured: &str) -> String {
    let env = env.trim();
    if env.is_empty() { configured.trim().to_string() } else { env.to_string() }
}

/// 从 `ffmpeg -list_devices true -f dshow -i dummy` 的输出里取录音设备，纯音频设备在前。
pub fn parse_dshow_audio_devices(listing: &str) -> Vec<String> {
    let mut audio = Vec::new();
    let mut mixed = Vec::new();
    let mut legacy_audio = false;
    for raw in listing.lines() {
        let mut line = raw.trim();
        if line.starts_with('[') {
            line = line.split_once(']').map(|(_, r)| r.trim()).unwrap_or("");
        }
        if line.starts_with("DirectShow video devices") {
            legacy_audio = false;
        } else if line.starts_with("DirectShow audio devices") {
            legacy_audio = true;
        }
        if !line.starts_with('"') {
            continue;
        }
        let end = line.rfind('"').unwrap_or(0);
        if end <= 1 {
            continue;
        }
        let name = line[1..end].to_string();
        let rest = line[end + 1..].trim();
        if let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
            let kinds: Vec<&str> = inner.split(',').map(str::trim).collect();
            if kinds == ["audio"] {
                audio.push(name);
            } else if kinds.contains(&"audio") {
                mixed.push(name);
            }
        } else if rest.is_empty() && legacy_audio {
            audio.push(name);
        }
    }
    audio.extend(mixed);
    audio
}

fn list_dshow_devices() -> String {
    Command::new(ffmpeg_bin())
        .args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"])
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stderr).to_string())
        .unwrap_or_default()
}

/// 已配置则直接用；Windows 未配置时自动选第一个麦克风。
pub fn select_audio_device(
    os: &str,
    configured: &str,
    list_devices: impl FnOnce() -> String,
) -> Result<String, String> {
    let configured = configured.trim();
    if !configured.is_empty() || os != "windows" {
        return Ok(configured.to_string());
    }
    parse_dshow_audio_devices(&list_devices()).into_iter().next().ok_or_else(|| {
        "没有找到可用的麦克风。请检查麦克风是否已连接、Windows 隐私设置是否允许访问麦克风，\
         或在 config.json 的 audio_device 里填写设备名。"
            .to_string()
    })
}

/// 启动录音进程，`wait` 返回后停止，并确认拿到的是本次录音。
pub fn record_with_argv(
    argv: &[String],
    dst: &Path,
    wait: impl FnOnce() -> Result<(), String>,
) -> Result<PathBuf, String> {
    let program = argv.first().ok_or("录音命令为空")?;
    // 清掉上一次录音，避免本次失败时把旧口令再执行一遍。
    match std::fs::remove_file(dst) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("无法清理上一次录音：{e}")),
    }
    let mut child = Command::new(program)
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动录音失败：{e}"))?;

    // 后台持续读 stderr，防止管道写满后录音进程卡住。
    let mut pipe = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = pipe.as_mut() {
            let _ = io::Read::read_to_end(p, &mut buf);
        }
        buf
    });

    if let Err(e) = wait() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
    }
    child.wait().map_err(|e| format!("等待录音结束失败：{e}"))?;
    let stderr = reader.join().unwrap_or_default();
    if !dst.is_file() || wav_is_too_short(dst) {
        let tail = String::from_utf8_lossy(&stderr);
        let tail = tail.chars().rev().take(400).collect::<String>().chars().rev().collect::<String>();
        return Err(format!(
            "录音失败或音频过短。请检查麦克风权限，或在 config.json 的 audio_device\
             （也可用环境变量 FFMPEG_AUDIO_DEVICE）里指定麦克风。\n{tail}"
        ));
    }
    Ok(dst.to_path_buf())
}

/// 从麦克风录音，直到用户按回车。需要交互式 stdin。
pub fn record_until_enter(dst: impl AsRef<Path>) -> Result<PathBuf, String> {
    record_device_until_enter(dst.as_ref(), "")
}

fn record_device_until_enter(dst: &Path, configured: &str) -> Result<PathBuf, String> {
    if !io::stdin().is_terminal() {
        return Err("当前不是交互终端，无法录音。请改用 --voice-file <wav>。".into());
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建录音目录失败：{e}"))?;
    }
    let env = std::env::var("FFMPEG_AUDIO_DEVICE").unwrap_or_default();
    let os = current_os();
    let chosen = select_audio_device(os, &audio_device_from(&env, configured), list_dshow_devices)?;
    let argv = record_argv_for(os, dst, Some(&chosen))?;
    record_with_argv(&argv, dst, || {
        let shown = if chosen.is_empty() { String::new() } else { format!("（麦克风：{chosen}）") };
        eprintln!("正在录音{shown}，按回车结束…");
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .map(|_| ())
            .map_err(|e| format!("读取回车失败：{e}"))
    })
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
        record_device_until_enter(&voice_dir.join("cmd.wav"), &UserConfig::load(workspace).audio_device)?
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
