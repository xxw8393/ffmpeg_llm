//! 端到端演示：无需 API Key，真调系统 FFmpeg 跑通二十余项能力。
//!     cargo run --example demo
//! 产物落在 demo_output_rs/。与 Python 版 examples/demo.py 对等。
use ffmpeg_client::*;
use std::path::{Path, PathBuf};
use std::process::Command;

fn ffmpeg() -> String { std::env::var("FFMPEG_BIN").unwrap_or_else(|_| "ffmpeg".into()) }
fn sh(args: &[&str]) -> bool {
    Command::new(ffmpeg()).args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args).status().map(|s| s.success()).unwrap_or(false)
}
fn make_media(ws: &Path) -> bool {
    let c = |n: &str| ws.join(n).to_string_lossy().to_string();
    let ok = sh(&["-f", "lavfi", "-i", "testsrc=s=320x240:r=25:d=3",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "28",
        "-c:a", "aac", "-shortest", &c("clip.mp4")])
        && sh(&["-f", "lavfi", "-i", "sine=frequency=220:duration=3",
                "-c:a", "libmp3lame", &c("bgm.mp3")])
        && sh(&["-f", "lavfi", "-i", "color=c=green:s=48x48",
                "-frames:v", "1", &c("logo.png")])
        && sh(&["-f", "lavfi", "-i", "color=c=red:s=120x120",
                "-frames:v", "1", &c("cover.jpg")])
        && sh(&["-i", &c("clip.mp4"), "-c", "copy",
                "-metadata:s:v:0", "rotate=90", &c("rotated.mp4")]);
    let _ = std::fs::write(ws.join("sub.srt"),
        "1\n00:00:00,500 --> 00:00:02,000\nHello 世界\n");
    let _ = std::fs::write(ws.join("chapters.txt"),
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1500\ntitle=Intro\n");
    ok
}

fn v() -> Source { Source::new("clip.mp4", "video") }
fn o(path: &str) -> Output {
    Output { path: path.into(), mute: true, preset: "veryfast".into(), ..Default::default() }
}

fn main() {
    let ws = PathBuf::from("demo_output_rs");
    let _ = std::fs::remove_dir_all(&ws);
    let _ = std::fs::create_dir_all(&ws);
    if !make_media(&ws) { eprintln!("生成素材失败，请先安装 ffmpeg"); std::process::exit(1); }

    let client = FFmpegClient::offline(&ws);
    let mut passed = 0; let mut total = 0;

    // ---------------- A. 手写 Plan 真跑 17 项能力 ----------------
    let mut cases: Vec<(&str, Plan)> = vec![];
    cases.push(("01 BGM混音 + 响度归一化", Plan {
        sources: vec![v(), Source::new("bgm.mp3", "audio")],
        audio_tracks: vec![AudioTrack { source: 1, volume: 0.25,
            fade_in: 0.5, fade_out: 0.5, ..Default::default() }],
        output: Output { mute: false, loudnorm: Some(-16.0), ..o("mix.mp4") },
        ..Default::default() }));
    cases.push(("02 旋转 90 + 翻转", Plan {
        sources: vec![v()],
        output: Output { rotate: 90, flip: "h".into(), width: Some(240), height: Some(320), ..o("rot.mp4") },
        ..Default::default() }));
    cases.push(("03 黑场淡入淡出", Plan {
        sources: vec![v()],
        output: Output { fade_in: 0.5, fade_out: 0.5, ..o("fade.mp4") }, ..Default::default() }));
    cases.push(("04 文字 + 调色", Plan {
        sources: vec![v()],
        output: Output {
            texts: vec![TextOverlay { text: "Hello 世界".into(), position: "center".into(),
                fontsize: 28, ..Default::default() }],
            eq: Some(EqSettings { brightness: 0.08, contrast: 1.1, ..Default::default() }),
            ..o("title.mp4") }, ..Default::default() }));
    cases.push(("05 倒放", Plan {
        sources: vec![v()], segments: vec![Segment { source: 0, start: 0.0, duration: Some(2.0) }],
        output: Output { reverse: true, duration: Some(2.0), ..o("rev.mp4") }, ..Default::default() }));
    cases.push(("06 提取封面帧", Plan {
        sources: vec![v()],
        output: Output { frame_at: Some(1.0), ..o("cover.png") }, ..Default::default() }));
    cases.push(("07 图片序列", Plan {
        sources: vec![v()],
        output: Output { image_sequence: true, frame_step: 1.0, ..o("seq_%04d.png") },
        ..Default::default() }));
    cases.push(("08 竖屏模糊背景", Plan {
        sources: vec![v()],
        output: Output { width: Some(360), height: Some(640), resize_mode: "blur".into(),
            ..o("blur.mp4") }, ..Default::default() }));
    cases.push(("09 多输出 / 多码率", Plan {
        sources: vec![v()],
        outputs: vec![
            Output { width: Some(640), height: Some(360), ..o("hi.mp4") },
            Output { width: Some(320), height: Some(180), ..o("lo.mp4") }],
        ..Default::default() }));
    cases.push(("10 HLS 切片", Plan {
        sources: vec![v()],
        output: Output { hls: Some(HLSConfig { enabled: true, time: 1.0,
            ..Default::default() }), ..o("index.m3u8") }, ..Default::default() }));
    cases.push(("11 2-pass 编码", Plan {
        sources: vec![v()], output: Output { two_pass: true, ..o("2p.mp4") }, ..Default::default() }));
    cases.push(("12 硬件编码自动回退", Plan {
        sources: vec![v()], output: Output { hwaccel: Some("nvenc".into()), ..o("hw.mp4") },
        ..Default::default() }));
    cases.push(("13 元数据 / 章节 / 封面", Plan {
        sources: vec![v()],
        output: Output { metadata: vec![("title".into(), "Demo".into())],
            chapters: "chapters.txt".into(), cover: "cover.jpg".into(), ..o("meta.mp4") },
        ..Default::default() }));
    cases.push(("14 自定义滤镜逃生口", Plan {
        sources: vec![v()], custom_filtergraph: "eq=brightness=0.05:contrast=1.1,unsharp=5:5:0.5".into(),
        output: o("custom.mp4"), ..Default::default() }));
    cases.push(("15 自动校正 rotation", Plan {
        sources: vec![Source::new("rotated.mp4", "video")],
        output: o("autorot.mp4"), ..Default::default() }));
    cases.push(("16 响度归一化单独", Plan {
        sources: vec![v()],
        output: Output { mute: false, loudnorm: Some(-16.0), ..o("loud.mp4") }, ..Default::default() }));
    cases.push(("17 降噪逃生口", Plan {
        sources: vec![v()], custom_filtergraph: "hqdn3d".into(),
        output: o("denoise.mp4"), ..Default::default() }));
    cases.push(("18 字幕平移 + 烧录", Plan {
        sources: vec![v()],
        output: Output { subtitles: "sub.srt".into(), subtitle_offset: 1.0, ..o("sub.mp4") },
        ..Default::default() }));
    cases.push(("19 快进 2 倍 + 缩放", Plan {
        sources: vec![v()],
        output: Output { speed: Some(2.0), width: Some(640), height: Some(480), ..o("fast.mp4") },
        ..Default::default() }));
    cases.push(("20 强制 I 帧", Plan {
        sources: vec![v()],
        output: Output { force_keyframes: vec![0.0, 1.0, 2.0], ..o("kf.mp4") }, ..Default::default() }));

    println!("========== A. 手写 Plan 真跑 {} 项能力 ==========", cases.len());
    for (name, plan) in cases {
        total += 1;
        let r = client.execute(&plan, false);
        let detail = if r.ok {
            let p = r.outputs.first().cloned().unwrap_or_default();
            let m = probe(&p);
            format!("{} ({}s, {}x{})", Path::new(&p).file_name().unwrap_or_default().to_string_lossy(),
                m.duration.map(|x| format!("{x:.2}")).unwrap_or_else(|| "?".into()),
                m.width.unwrap_or(0), m.height.unwrap_or(0))
        } else { format!("FAILED: {} {}", r.error,
            r.stderr_tail.lines().last().unwrap_or("")) };
        println!("  {} {:<26} {}", if r.ok { "OK  " } else { "FAIL" }, name, detail);
        if r.ok { passed += 1; }
    }

    // ---------------- B. 自然语言驱动 ----------------
    let mut c2 = FFmpegClient::offline(&ws);
    for n in ["clip.mp4", "bgm.mp3", "logo.png", "sub.srt"] {
        let _ = c2.add_media(ws.join(n), None);
    }
    let nl = [
        "加个背景音乐 bgm.mp3，声音小一点",
        "画面旋转 90 度",
        "画面调亮一点，加点对比度",
        "倒放这个视频",
        "开头淡入，结尾淡出黑场",
        "提取第 1 秒的封面图",
        "做成 9:16 竖屏，两边加模糊背景",
        "切成 HLS 切片用于网页播放",
        "给视频降噪",
        "快进 2 倍，保存为 fast2.mp4",
    ];
    println!("\n========== B. 自然语言驱动 {} 句 ==========", nl.len());
    for text in nl {
        total += 1;
        let r = c2.chat(text, false, "");
        println!("  {} {:<32} status={:<12} recognized={:?}{}",
            if r.ok { "OK  " } else { "FAIL" }, text, r.status, r.recognized,
            if r.ok { "".into() } else { format!(" err={}", r.error) });
        if r.ok { passed += 1; }
    }

    // ---------------- C. P0 诚实性 ----------------
    println!("\n========== C. P0 不会就说不会 ==========");
    for (text, want) in [("给视频做个实时推流到 RTMP", "unsupported"),
                         ("把 GOP 调成 30", "unrecognized")] {
        total += 1;
        let r = c2.chat(text, true, "");
        let good = r.status == want && !r.ok;
        println!("  {} {:<32} status={} ok={} → {}", if good { "OK  " } else { "FAIL" },
            text, r.status, r.ok, if good { "正确拒绝" } else { "不该通过" });
        if good { passed += 1; }
    }

    // ---------------- D. v0.4 双模后端 ----------------
    println!("\n========== D. 双模后端（本地链路桩，不联网 / 不要 Key） ==========");
    let cws = ws.join("cloud_demo");
    let _ = std::fs::create_dir_all(&cws);
    let _ = std::fs::copy(ws.join("clip.mp4"), cws.join("clip.mp4"));
    let mut cc = FFmpegClient::mock_cloud(&cws, 0.15);
    let _ = cc.add_media(cws.join("clip.mp4"), None);
    for (name, text) in [
        ("云端超分", "把这个视频超分增强到 1080p"),
        ("云端语音转字幕", "语音转字幕，生成 SRT"),
        ("云端人声分离", "把人声和背景音分离"),
    ] {
        total += 1;
        let r = cc.chat(text, false, "");
        let detail = r.task.as_ref().map(|t| format!(
            "state={} polls={} op={}",
            t.get("state").unwrap().as_str().unwrap_or(""),
            t.get("poll_count").unwrap().i_or(0),
            t.get("op").unwrap().as_str().unwrap_or(""))).unwrap_or_default();
        println!("  {} {:<18} backend={} {} outputs={}{}",
            if r.ok { "OK  " } else { "FAIL" }, name, r.backend, detail, r.outputs.len(),
            if r.ok { "".into() } else { format!(" err={}", r.error) });
        if r.ok { passed += 1; }
    }
    // 没配 provider：明确拒绝，绝不静默降级
    total += 1;
    let r = c2.chat("把这个视频超分增强到 1080p", false, "");
    let good = r.status == "cloud_unavailable" && !r.ok;
    println!("  {} {:<18} status={} ok={} → {}", if good { "OK  " } else { "FAIL" },
        "无 provider 显式拒绝", r.status, r.ok,
        if good { "正确拒绝" } else { "不该通过" });
    if good { passed += 1; }
    // backend 覆盖回本地
    total += 1;
    let r = c2.chat_with_backend("把这个视频超分增强到 1080p", true, "", Some("local"));
    let good = r.ok && r.backend == "local" && r.command.contains("ffmpeg");
    println!("  {} {:<18} backend={} → {}", if good { "OK  " } else { "FAIL" },
        "backend 强制本地", r.backend, if good { "退回本机 FFmpeg" } else { "失败" });
    if good { passed += 1; }
    // dry-run 不提交
    total += 1;
    let r = cc.chat("做一段高光智剪", true, "");
    let good = r.ok && r.task.as_ref()
        .and_then(|t| t.get("task_id")).and_then(|v| v.as_str()) == Some("task_dry_run");
    println!("  {} {:<18} task={} → {}", if good { "OK  " } else { "FAIL" },
        "云端 dry-run", r.task.as_ref().and_then(|t| t.get("task_id"))
            .and_then(|v| v.as_str()).unwrap_or("无"),
        if good { "未提交" } else { "失败" });
    if good { passed += 1; }

    // ---------------- E. v0.4.1 云端语义透传 ----------------
    println!("\n========== E. 云端语义透传（原话 / 条数 / 时长 / 风格） ==========");
    let text = "剪 3 个 15 秒高光，偏燃向，做成竖屏";
    let r = cc.chat(text, false, "");
    let p = r.task.as_ref().and_then(|t| t.get("params")).cloned().unwrap_or(jobj(vec![]));
    let good = r.ok
        && p.get("prompt").and_then(|v| v.as_str()) == Some(text)
        && p.get("clip_count").map(|v| v.i_or(0)) == Some(3)
        && p.get("clip_duration_s").map(|v| v.f_or(0.0)) == Some(15.0)
        && p.get("style").and_then(|v| v.as_str()) == Some("energetic")
        && p.get("aspect_ratio").and_then(|v| v.as_str()) == Some("9:16")
        && p.get("notes").is_some();
    total += 1;
    println!("  {} {:<18} 透传参数：{}", if good { "OK  " } else { "FAIL" }, "语义完整送达",
        ["prompt", "notes", "clip_count", "clip_duration_s", "style", "aspect_ratio"]
            .iter().map(|k| format!("{k}={}", p.get(k).map(|v| v.dump()).unwrap_or_default()))
            .collect::<Vec<_>>().join(" "));
    if good { passed += 1; }

    // 手写 Plan 没原文时至少带 notes，不编造 prompt
    let mut plan = cloud_plan_for("highlights");
    plan.cloud_params = vec![("clip_count".into(), jnum(2.0))];
    plan.notes = "手写计划说明".into();
    let rec = cc.submit_task(&plan).unwrap();
    let rp = &rec.params;
    let good = rp.get("clip_count").map(|v| v.i_or(0)) == Some(2)
        && rp.get("notes").and_then(|v| v.as_str()) == Some("手写计划说明")
        && rp.get("prompt").is_none();
    total += 1;
    println!("  {} {:<18} clip_count={} notes={} prompt={}", if good { "OK  " } else { "FAIL" },
        "不编造原文", rp.get("clip_count").map(|v| v.i_or(0)).unwrap_or(0),
        rp.get("notes").and_then(|v| v.as_str()).unwrap_or("无"),
        if rp.get("prompt").is_some() { "有" } else { "无" });
    if good { passed += 1; }

    println!("\n结果：{passed}/{total} 个用例通过；产物目录 {}、{}", ws.display(), cws.display());
    if passed != total { std::process::exit(1); }
}

/// 供 E 段用的最小云端 Plan（与 tests 里的 cloud_plan 等价）。
fn cloud_plan_for(op: &str) -> ffmpeg_client::Plan {
    ffmpeg_client::Plan {
        sources: vec![ffmpeg_client::Source::new("clip.mp4", "video")],
        backend: "cloud".into(), cloud_op: Some(op.into()),
        output: ffmpeg_client::Output { path: "result.mp4".into(), ..Default::default() },
        ..Default::default()
    }
}
