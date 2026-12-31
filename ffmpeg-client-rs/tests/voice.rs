//! 语音口令：SRT 拼文本、录音 argv、假 ASR 转写、CLI --voice-file。
use ffmpeg_client::asr::LocalAsrConfig;
use ffmpeg_client::runner::ffmpeg_bin;
use ffmpeg_client::voice::{
    audio_device_from, normalize_voice_prompt, parse_dshow_audio_devices, record_argv_for,
    record_with_argv, select_audio_device, resolve_asr_bin, srt_to_prompt,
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

#[test]
fn audio_device_env_overrides_config() {
    let dir = tmp("devcfg");
    let mut cfg = ffmpeg_client::config::UserConfig::load(&dir);
    cfg.apply_patch_str(r#"{"audio_device":"USB Mic"}"#).unwrap();
    cfg.save(&dir).unwrap();
    let saved = ffmpeg_client::config::UserConfig::load(&dir).audio_device;
    assert_eq!(audio_device_from("", &saved), "USB Mic");
    assert_eq!(audio_device_from("Other Mic", &saved), "Other Mic");
}

#[test]
fn config_with_bom_is_readable() {
    let dir = tmp("bom");
    fs::write(dir.join("config.json"), "\u{feff}{\"audio_device\":\"1\"}").unwrap();
    assert_eq!(ffmpeg_client::config::UserConfig::load(&dir).audio_device, "1");
}

#[test]
fn record_argv_fills_device_prefix() {
    let dev = |os: &str, d: &str| record_argv_for(os, Path::new("cmd.wav"), Some(d)).unwrap()[6].clone();
    assert_eq!(dev("windows", "麦克风 (Realtek Audio)"), "audio=麦克风 (Realtek Audio)");
    assert_eq!(dev("windows", "audio=USB Mic"), "audio=USB Mic");
    assert_eq!(dev("macos", "1"), ":1");
    assert_eq!(dev("linux", "alsa_input.usb"), "alsa_input.usb");
}

#[test]
fn parse_dshow_audio_devices_modern_and_legacy() {
    let modern = "[in#0 @ 000001] \"Integrated Camera\" (video)\n\
        [in#0 @ 000001]   Alternative name \"@device_pnp_cam\"\n\
        [in#0 @ 000001] \"Capture Card\" (video, audio)\n\
        [in#0 @ 000001] \"麦克风阵列 (Realtek(R) Audio)\" (audio)\n\
        [in#0 @ 000001]   Alternative name \"@device_cm_mic\"\n\
        [in#0 @ 000001] \"USB Mic\" (audio)\r\n";
    assert_eq!(parse_dshow_audio_devices(modern),
        vec!["麦克风阵列 (Realtek(R) Audio)", "USB Mic", "Capture Card"]);
    let legacy = "[dshow @ 01] DirectShow video devices (some may be both video and audio devices)\n\
        [dshow @ 01]  \"Integrated Camera\"\n\
        [dshow @ 01]     Alternative name \"@device_pnp_cam\"\n\
        [dshow @ 01] DirectShow audio devices\n\
        [dshow @ 01]  \"Old Mic\"\n\
        [dshow @ 01]     Alternative name \"@device_cm_mic\"\n";
    assert_eq!(parse_dshow_audio_devices(legacy), vec!["Old Mic"]);
}

#[test]
fn select_audio_device_picks_first_on_windows() {
    let listing = || "[in#0 @ 01] \"USB Mic\" (audio)\n".to_string();
    assert_eq!(select_audio_device("windows", "", listing).unwrap(), "USB Mic");
    assert_eq!(select_audio_device("windows", "Mine", listing).unwrap(), "Mine");
    assert_eq!(select_audio_device("macos", "", listing).unwrap(), "");
    let err = select_audio_device("windows", "", String::new).unwrap_err();
    assert!(err.contains("麦克风"), "{err}");
}

fn py_argv(code: &str, extra: &[&Path]) -> Vec<String> {
    let py = if cfg!(windows) { "python" } else { "python3" };
    let mut argv = vec![py.to_string(), "-c".into(), code.into()];
    argv.extend(extra.iter().map(|p| p.to_string_lossy().to_string()));
    argv
}

#[test]
fn failed_recording_does_not_reuse_previous_wav() {
    let dir = tmp("stalerec");
    let wav = dir.join("cmd.wav");
    write_wav(&wav, 3200);
    let argv = py_argv("import sys; sys.stderr.write('no device'); sys.exit(1)", &[]);
    let err = record_with_argv(&argv, &wav, || Ok(())).unwrap_err();
    assert!(err.contains("no device"), "{err}");
    assert!(!wav.exists());
}

#[test]
fn successful_recording_returns_new_wav() {
    let dir = tmp("okrec");
    let src = dir.join("src.wav");
    write_wav(&src, 3200);
    let wav = dir.join("cmd.wav");
    let argv = py_argv(
        "import shutil, sys; sys.stderr.write('x' * 300000); sys.stdin.readline(); shutil.copy(sys.argv[1], sys.argv[2])",
        &[&src, &wav],
    );
    assert_eq!(record_with_argv(&argv, &wav, || Ok(())).unwrap(), wav);
}
