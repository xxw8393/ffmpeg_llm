//! 语音口令：SRT 拼文本、录音 argv、假 ASR 转写、CLI --voice-file。
use ffmpeg_client::asr::LocalAsrConfig;
use ffmpeg_client::runner::ffmpeg_bin;
use ffmpeg_client::voice::{
    normalize_voice_prompt, record_argv_for, resolve_asr_bin, srt_to_prompt,
    transcribe_wav_to_prompt, wav_is_too_short,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tmp(tag: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("_test_voice_{tag}"));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn write_wav(path: &Path, data_bytes: usize) {
    let mut buf = vec![0u8; 44 + data_bytes];
    buf[0..4].copy_from_slice(b"RIFF");
    let riff_size = (36 + data_bytes) as u32;
    buf[4..8].copy_from_slice(&riff_size.to_le_bytes());
    buf[8..12].copy_from_slice(b"WAVE");
    buf[12..16].copy_from_slice(b"fmt ");
    buf[16..20].copy_from_slice(&16u32.to_le_bytes());
    buf[20..22].copy_from_slice(&1u16.to_le_bytes());
    buf[22..24].copy_from_slice(&1u16.to_le_bytes());
    buf[24..28].copy_from_slice(&16000u32.to_le_bytes());
    buf[28..32].copy_from_slice(&32000u32.to_le_bytes());
    buf[32..34].copy_from_slice(&2u16.to_le_bytes());
    buf[34..36].copy_from_slice(&16u16.to_le_bytes());
    buf[36..40].copy_from_slice(b"data");
    buf[40..44].copy_from_slice(&(data_bytes as u32).to_le_bytes());
    fs::write(path, buf).unwrap();
}

fn write_fake_asr(dir: &Path, spoken: &str) -> PathBuf {
    let py = dir.join("fake_asr.py");
    fs::write(
        &py,
        format!(
            "import argparse\n\
             p = argparse.ArgumentParser()\n\
             p.add_argument('--input')\n\
             p.add_argument('--output')\n\
             p.add_argument('--model')\n\
             p.add_argument('--language')\n\
             a = p.parse_args()\n\
             print('The device supports: noisy-asr-log')\n\
             import sys; sys.stdout.buffer.write({spoken:?}.encode('utf-8'))\n\
             open(a.output, 'w', encoding='utf-8').write({srt:?})\n",
            srt = format!("1\n00:00:00,000 --> 00:00:02,000\n{spoken}\n")
        ),
    )
    .unwrap();

    #[cfg(windows)]
    {
        let cmd = dir.join("fake_asr.cmd");
        fs::write(
            &cmd,
            format!("@echo off\r\npython \"{}\" %*\r\n", py.display()),
        )
        .unwrap();
        cmd
    }
    #[cfg(not(windows))]
    {
        let sh = dir.join("fake_asr.sh");
        fs::write(
            &sh,
            format!("#!/bin/sh\nexec python3 \"{}\" \"$@\"\n", py.display()),
        )
        .unwrap();
        let mut perm = fs::metadata(&sh).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perm.set_mode(0o755);
        }
        fs::set_permissions(&sh, perm).unwrap();
        sh
    }
}

fn write_empty_asr(dir: &Path) -> PathBuf {
    write_fake_asr(dir, "")
}

#[test]
fn srt_to_prompt_joins_cues() {
    let one = "1\n00:00:00,000 --> 00:00:02,000\n画面旋转 90 度\n";
    assert_eq!(srt_to_prompt(one).unwrap(), "画面旋转 90 度");

    let two = "1\n00:00:00,000 --> 00:00:01,000\n画面旋转 90 度\n\n\
               2\n00:00:01,000 --> 00:00:02,000\n裁剪前 10 秒\n";
    assert_eq!(srt_to_prompt(two).unwrap(), "画面旋转 90 度 裁剪前 10 秒");
}

#[test]
fn normalize_fixes_rotate_homophone_and_cn_degrees() {
    assert_eq!(normalize_voice_prompt("画面旋装九十度"), "画面旋转90度");
    assert_eq!(normalize_voice_prompt("画面选转 90 度"), "画面旋转 90 度");
}

#[test]
fn normalize_rewrites_cn_numbers_before_command_units() {
    assert_eq!(normalize_voice_prompt("裁剪前十秒"), "裁剪前10秒");
    assert_eq!(normalize_voice_prompt("快进三倍"), "快进3倍");
    assert_eq!(normalize_voice_prompt("透明度百分之五十"), "透明度50%");
}

#[test]
fn normalize_fixes_reverse_only_in_command_context() {
    assert_eq!(normalize_voice_prompt("到放这个视频"), "倒放这个视频");
    assert_eq!(normalize_voice_prompt("今天到放假"), "今天到放假");
}

#[test]
fn normalize_leaves_unrelated_speech_alone() {
    assert_eq!(normalize_voice_prompt("今天天气怎么样"), "今天天气怎么样");
    assert_eq!(normalize_voice_prompt("画面旋转 90 度"), "画面旋转 90 度");
}

#[test]
fn transcribe_applies_command_correction() {
    let dir = tmp("asrfix");
    let wav = dir.join("cmd.wav");
    write_wav(&wav, 3200);
    let bin = write_fake_asr(&dir, "画面旋装九十度");
    let cfg = LocalAsrConfig::new(bin.to_string_lossy().to_string());
    let text = transcribe_wav_to_prompt(&cfg, &wav, &dir).unwrap();
    assert_eq!(text, "画面旋转90度");
}

#[test]
fn cli_voice_file_corrects_misheard_rotate() {
    let dir = tmp("clifix");
    let wav = dir.join("cmd.wav");
    write_wav(&wav, 3200);
    let media = dir.join("in.mp4");
    fs::write(&media, b"").unwrap();
    let bin = write_fake_asr(&dir, "画面旋装九十度");
    fs::write(
        dir.join("config.json"),
        format!(
            "{{\"asr_bin\":{}}}",
            ffmpeg_client::json::Json::Str(bin.to_string_lossy().to_string()).dump()
        ),
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ffmpeg-client");
    let out = Command::new(exe)
        .args([
            "--voice-file",
            wav.to_str().unwrap(),
            "--media",
            media.to_str().unwrap(),
            "--workspace",
            dir.to_str().unwrap(),
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "stdout={stdout}\nstderr={stderr}"
    );
    let parsed = ffmpeg_client::parse(&stdout).expect(&stdout);
    assert_eq!(
        parsed.get("voice_text").and_then(|v| v.as_str()),
        Some("画面旋转90度")
    );
    assert!(stderr.contains("画面旋装九十度"), "{stderr}");
    assert!(stderr.contains("画面旋转90度"), "{stderr}");
    let cmd = parsed.get("command").and_then(|v| v.as_str()).unwrap_or("");
    assert!(cmd.contains("transpose") || stdout.contains("transpose"), "{stdout}");
}

#[test]
fn srt_to_prompt_rejects_empty_speech() {
    let blank = "1\n00:00:00,000 --> 00:00:01,000\n\n";
    let err = srt_to_prompt(blank).unwrap_err();
    assert!(err.contains("空"), "{err}");
}

#[test]
fn record_argv_macos_linux_windows() {
    let dst = Path::new("cmd.wav");
    let mac = record_argv_for("macos", dst, None).unwrap();
    assert_eq!(mac[0], ffmpeg_bin());
    assert_eq!(
        &mac[1..],
        &[
            "-hide_banner", "-y", "-f", "avfoundation", "-i", ":0", "-ac", "1", "-ar", "16000",
            "-c:a", "pcm_s16le", "cmd.wav"
        ]
    );

    let linux = record_argv_for("linux", dst, None).unwrap();
    assert_eq!(
        &linux[1..],
        &[
            "-hide_banner", "-y", "-f", "pulse", "-i", "default", "-ac", "1", "-ar", "16000",
            "-c:a", "pcm_s16le", "cmd.wav"
        ]
    );

    let win = record_argv_for("windows", dst, None).unwrap();
    assert_eq!(
        &win[1..],
        &[
            "-hide_banner",
            "-y",
            "-f",
            "dshow",
            "-i",
            "audio=Microphone",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
            "cmd.wav"
        ]
    );
}

#[test]
fn record_argv_device_override() {
    let argv = record_argv_for("macos", Path::new("cmd.wav"), Some(":1")).unwrap();
    assert!(argv.windows(2).any(|w| w[0] == "-i" && w[1] == ":1"));
}

#[test]
fn wav_too_short_detects_header_only() {
    let dir = tmp("short");
    let empty = dir.join("empty.wav");
    write_wav(&empty, 0);
    assert!(wav_is_too_short(&empty));

    let ok = dir.join("ok.wav");
    write_wav(&ok, 3200);
    assert!(!wav_is_too_short(&ok));
}

#[test]
fn resolve_asr_bin_prefers_config_then_default() {
    assert_eq!(resolve_asr_bin(""), "funasr-mnn");
    assert_eq!(resolve_asr_bin("  "), "funasr-mnn");
    assert_eq!(resolve_asr_bin("/opt/my-asr"), "/opt/my-asr");
}

#[test]
fn packaged_runtime_resolves_relative_asr_paths() {
    let pkg = tmp("packaged");
    let ws = pkg.join("workspace");
    let bindir = pkg.join("bin");
    let models = pkg.join("asr").join("models");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&bindir).unwrap();
    fs::create_dir_all(&models).unwrap();
    let asr_name = if cfg!(windows) { "funasr-mnn.exe" } else { "funasr-mnn" };
    let ff_name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let fp_name = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
    fs::write(bindir.join(asr_name), b"asr").unwrap();
    fs::write(bindir.join(ff_name), b"ff").unwrap();
    fs::write(bindir.join(fp_name), b"fp").unwrap();
    fs::write(models.join("model.mnn"), b"mnn").unwrap();
    fs::write(
        ws.join("config.json"),
        format!(
            r#"{{"asr_bin":"bin/{asr_name}","asr_model_dir":"asr/models","ffmpeg_bin":"bin/{ff_name}","ffprobe_bin":"bin/{fp_name}"}}"#
        ),
    )
    .unwrap();
    let cfg = ffmpeg_client::voice::asr_config_from_workspace(&ws);
    assert!(cfg.bin.ends_with(asr_name), "{}", cfg.bin);
    assert!(cfg.model_dir.as_ref().unwrap().ends_with("models"));
    let resolved = ffmpeg_client::config::resolve_workspace_path(&ws, &format!("bin/{ff_name}"), false);
    assert!(resolved.ends_with(ff_name), "{resolved}");
}

#[test]
fn transcribe_wav_with_fake_asr() {
    let dir = tmp("asr");
    let wav = dir.join("cmd.wav");
    write_wav(&wav, 3200);
    let bin = write_fake_asr(&dir, "画面旋转 90 度");
    let cfg = LocalAsrConfig::new(bin.to_string_lossy().to_string());
    let text = transcribe_wav_to_prompt(&cfg, &wav, &dir).unwrap();
    assert_eq!(text, "画面旋转 90 度");
}

#[test]
fn transcribe_wav_missing_bin_fails() {
    let dir = tmp("missing");
    let wav = dir.join("cmd.wav");
    write_wav(&wav, 3200);
    let cfg = LocalAsrConfig::new("definitely-missing-asr-bin-xyz");
    let err = transcribe_wav_to_prompt(&cfg, &wav, &dir).unwrap_err();
    assert!(
        err.contains("ASR") || err.contains("启动"),
        "{err}"
    );
}

#[test]
fn transcribe_wav_empty_result_fails() {
    let dir = tmp("emptyasr");
    let wav = dir.join("cmd.wav");
    write_wav(&wav, 3200);
    let bin = write_empty_asr(&dir);
    let cfg = LocalAsrConfig::new(bin.to_string_lossy().to_string());
    let err = transcribe_wav_to_prompt(&cfg, &wav, &dir).unwrap_err();
    assert!(err.contains("空"), "{err}");
}

#[test]
fn cli_voice_file_dry_run_json() {
    let dir = tmp("cli");
    let wav = dir.join("cmd.wav");
    write_wav(&wav, 3200);
    let media = dir.join("in.mp4");
    fs::write(&media, b"").unwrap();
    let bin = write_fake_asr(&dir, "画面旋转 90 度");
    fs::write(
        dir.join("config.json"),
        format!(
            "{{\"asr_bin\":{}}}",
            ffmpeg_client::json::Json::Str(bin.to_string_lossy().to_string()).dump()
        ),
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ffmpeg-client");
    let out = Command::new(exe)
        .args([
            "--voice-file",
            wav.to_str().unwrap(),
            "--media",
            media.to_str().unwrap(),
            "--workspace",
            dir.to_str().unwrap(),
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "stdout={stdout}\nstderr={stderr}"
    );
    assert!(
        !stdout.contains("noisy-asr-log"),
        "ASR 日志不应污染 JSON stdout: {stdout}"
    );
    let parsed = ffmpeg_client::parse(&stdout).expect(&stdout);
    assert_eq!(
        parsed.get("voice_text").and_then(|v| v.as_str()),
        Some("画面旋转 90 度")
    );
    assert_eq!(parsed.get("ok").and_then(|v| v.as_str()).or_else(|| {
        parsed.get("ok").map(|v| if matches!(v, ffmpeg_client::Json::Bool(true)) { "true" } else { "false" })
    }), Some("true"));
    let cmd = parsed.get("command").and_then(|v| v.as_str()).unwrap_or("");
    assert!(cmd.contains("transpose") || stdout.contains("transpose"), "{stdout}");
}

#[test]
fn cli_voice_and_text_are_exclusive() {
    let exe = env!("CARGO_BIN_EXE_ffmpeg-client");
    let out = Command::new(exe)
        .args(["画面旋转 90 度", "--voice-file", "x.wav"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn cli_voice_requires_interactive_stdin() {
    let dir = tmp("nontty");
    let exe = env!("CARGO_BIN_EXE_ffmpeg-client");
    let out = Command::new(exe)
        .args(["--voice", "--workspace", dir.to_str().unwrap(), "--dry-run"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(err.contains("voice-file") || err.contains("交互"), "{err}");
}
