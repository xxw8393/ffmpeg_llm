//! 与 Python 版 tests/test_all.py 对等的集成测试。
//! 覆盖：JSON 往返、Plan 校验、注入/路径拒绝、滤镜逃生口、字幕平移、
//!       P0 能力清单与显式拒绝、编译期边界、真跑 FFmpeg 的关键帧回读。
use ffmpeg_client::*;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

fn ws(tag: &str) -> PathBuf {
    // 编译期绑定项目根目录，解压到任意路径后重新编译都能跑
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("_test_{tag}"));
    let _ = std::fs::remove_dir_all(&p);
    let _ = std::fs::create_dir_all(&p);
    p
}
fn touch(p: &Path, name: &str) -> PathBuf {
    let q = p.join(name);
    let _ = std::fs::write(&q, b"");
    q
}
fn base(tag: &str, kind: &str, name: &str) -> (PathBuf, Plan) {
    let root = ws(tag);
    touch(&root, name);
    let p = Plan {
        sources: vec![Source::new(name, kind)],
        output: Output { path: "out.mp4".into(), mute: true, ..Default::default() },
        main_video: if kind == "video" { Some(0) } else { None },
        ..Default::default()
    };
    (root, p)
}
fn compile(p: &Plan, root: &Path) -> Result<CompileResult, String> {
    compile_plan(p, root, &Default::default())
}
fn argv_str(c: &CompileResult) -> String { pretty_argv(c.argv()) }

// ---------------------------------------------------------------- JSON

#[test]
fn json_roundtrip_and_unicode() {
    let j = jobj(vec![
        ("s", jstr("中文 \"引号\" \n")),
        ("b", jbool(true)), ("n", jnum(3.5)), ("nil", jnull()),
        ("a", jarr(vec![jint(1), jobj(vec![("k", jbool(false))])])),
    ]);
    let back = parse(&j.pretty()).unwrap();
    assert_eq!(j, back);
    let v = parse(r#"{"s":"\u4e2d\u6587\ud83d\ude00"}"#).unwrap();
    assert!(v.get("s").unwrap().as_str().unwrap().starts_with("中文"));
}
#[test]
fn json_extract_fenced_and_trailing() {
    let v = extract_object("说明\n```json\n{\"a\":1}\n```\n尾部").unwrap();
    assert_eq!(v.get("a").unwrap().as_f64(), Some(1.0));
    let v = extract_object("前缀 {\"b\":2} 后缀").unwrap();
    assert_eq!(v.get("b").unwrap().as_f64(), Some(2.0));
}
#[test]
fn plan_json_roundtrip_is_lossy_tolerant() {
    let (_, p) = base("plan_json", "video", "a.mp4");
    let mut p = p;
    p.output.speed = Some(2.0);
    p.output.force_keyframes = vec![0.0, 1.0, 5.0];
    p.audio_tracks.push(AudioTrack { source: 0, volume: 0.25, ..Default::default() });
    let back = Plan::from_json(&parse(&p.to_json().dump()).unwrap());
    assert_eq!(back.output.speed, Some(2.0));
    assert_eq!(back.output.force_keyframes, vec![0.0, 1.0, 5.0]);
    assert_eq!(back.audio_tracks.len(), 1);
    // 多余字段被忽略，不会崩
    let extra = parse(r#"{"sources":[{"path":"a.mp4","kind":"video","bogus":1}],"output":{"path":"x.mp4","unknown":9},"whatever":true}"#).unwrap();
    let q = Plan::from_json(&extra);
    assert_eq!(q.output.path, "x.mp4");
}

// ---------------------------------------------------------------- schema 校验

#[test]
fn validate_rejects_bad_values() {
    let cases: Vec<(&str, Box<dyn Fn(&mut Output)>)> = vec![
        ("crf", Box::new(|o| o.crf = 99)),
        ("speed", Box::new(|o| o.speed = Some(10.0))),
        ("rotate", Box::new(|o| o.rotate = 45)),
        ("flip", Box::new(|o| o.flip = "z".into())),
        ("loudnorm", Box::new(|o| o.loudnorm = Some(20.0))),
        ("subtitle_mode", Box::new(|o| o.subtitle_mode = "bad".into())),
        ("crop", Box::new(|o| o.crop = Some("a:b:c".into()))),
        ("resize_mode", Box::new(|o| o.resize_mode = "bad".into())),
        ("quality", Box::new(|o| o.quality = Some("ultra".into()))),
        ("tune", Box::new(|o| o.tune = Some("bad".into()))),
        ("preset", Box::new(|o| o.preset = "bad".into())),
        ("scale_percent", Box::new(|o| o.scale_percent = Some(0.5))),
        ("opacity", Box::new(|_| {})),
        ("metadata", Box::new(|o| o.metadata.push(("bad key!".into(), "v".into())))),
        ("texts", Box::new(|o| o.texts.push(TextOverlay { text: String::new(), ..Default::default() }))),
        ("hwaccel", Box::new(|o| o.hwaccel = Some("bad".into()))),
    ];
    for (name, f) in cases {
        let (_, p) = base(&format!("val_{name}"), "video", "a.mp4");
        let mut p = p;
        f(&mut p.output);
        // opacity 单独用 overlays 测
        if name == "opacity" {
            p.overlays.push(Overlay { source: 0, opacity: Some(2.0), ..Default::default() });
        }
        assert!(validate(&p).is_err(), "本应拒绝：{name}");
    }
}
#[test]
fn validate_rejects_reverse_over_60s_and_two_pass_hw() {
    let (_, p) = base("val_rev", "video", "a.mp4");
    let mut p = p;
    p.output.reverse = true;
    p.output.duration = Some(120.0);
    assert!(validate(&p).is_err());
    let (_, p2) = base("val_2p", "video", "a.mp4");
    let mut p2 = p2;
    p2.output.two_pass = true;
    p2.output.hwaccel = Some("nvenc".into());
    assert!(validate(&p2).is_err());
}
#[test]
fn validate_rejects_index_and_count_limits() {
    let (_, p) = base("val_idx", "video", "a.mp4");
    let mut p = p;
    p.segments.push(Segment { source: 9, ..Default::default() });
    assert!(validate(&p).is_err());
    let (_, p2) = base("val_multi", "video", "a.mp4");
    let mut p2 = p2;
    p2.outputs = (0..9).map(|i| Output { path: format!("o{i}.mp4"), ..Default::default() }).collect();
    assert!(validate(&p2).is_err());
}
#[test]
fn validate_rejects_unsupported_plan() {
    let mut p = Plan::default();
    p.unsupported.push("实时推流".into());
    assert!(validate(&p).is_err());
}

// ---------------------------------------------------------------- 安全边界

#[test]
fn custom_filtergraph_whitelist() {
    let root = ws("fg");
    assert!(check_custom_filtergraph("eq=brightness=0.1,unsharp=5:5:0.8", &root).is_ok());
    let bad = [
        "eq=brightness=0.1;volume=2",      // 分号：另起链
        "[0:v]eq=brightness=0.1",          // 标签
        "system=ls",                        // 不在白名单
        "eq=brightness=0.1$HOME",           // shell 字符
        "drawtext=textfile=`whoami`",       // 反引号
        "eq=brightness=0.1|cat",            // 管道
        "eq=brightness=0.1 && rm -rf /",   // & 与空格组合
    ];
    for g in bad { assert!(check_custom_filtergraph(g, &root).is_err(), "本应拒绝：{g}"); }
    // file= 只能引用工作区内已存在文件
    assert!(check_custom_filtergraph("subtitles=file=missing.srt", &root).is_err());
    touch(&root, "ok.srt");
    assert!(check_custom_filtergraph("subtitles=file=ok.srt", &root).is_ok());
    // 超过 24 段
    let long = vec!["eq=brightness=0.1"; 25].join(",");
    assert!(check_custom_filtergraph(&long, &root).is_err());
}
#[test]
fn compile_rejects_path_traversal_and_injection() {
    let (root, p) = base("sec_path", "video", "a.mp4");
    let mut p = p;
    p.sources[0].path = "../etc/passwd".into();
    assert!(compile(&p, &root).is_err());
    let (root2, p2) = base("sec_inject", "video", "a.mp4");
    let mut p2 = p2;
    p2.sources[0].path = "a.mp4; rm -rf /".into();
    assert!(compile(&p2, &root2).is_err());
    let (root3, p3) = base("sec_color", "video", "a.mp4");
    let mut p3 = p3;
    p3.sources[0].path = String::new();
    p3.sources[0].kind = "color".into();
    p3.sources[0].color = "black';cat".into();
    assert!(compile(&p3, &root3).is_err());
}
#[test]
fn compile_rejects_output_overwriting_input() {
    let (root, p) = base("sec_same", "video", "a.mp4");
    let mut p = p;
    p.output.path = "a.mp4".into();
    let e = compile(&p, &root).unwrap_err();
    assert!(e.contains("同名"), "{e}");
}
#[test]
fn compile_rejects_unknown_format_and_stream_copy_multi() {
    let (root, p) = base("sec_fmt", "video", "a.mp4");
    let mut p = p;
    p.output.format = Some("xyz".into());
    assert!(compile(&p, &root).is_err());
    let (root2, p2) = base("sec_sc", "video", "a.mp4");
    let mut p2 = p2;
    p2.stream_copy = true;
    p2.outputs.push(Output { path: "b.mp4".into(), ..Default::default() });
    p2.outputs.push(Output { path: "c.mp4".into(), ..Default::default() });
    assert!(compile(&p2, &root2).is_err());
}
#[test]
fn keyframe_expr_rejects_duplicate_t_and_bad_ids() {
    let kfs = vec![Keyframe { t: 1.0, x: Some(0.0), y: Some(0.0) },
                   Keyframe { t: 1.0, x: Some(100.0), y: Some(0.0) }];
    assert!(keyframe_expr(&kfs, "x", 0.0).is_err());
    let ok = vec![Keyframe { t: 0.0, x: Some(0.0), y: Some(0.0) },
                  Keyframe { t: 5.0, x: Some(800.0), y: Some(200.0) }];
    let e = keyframe_expr(&ok, "x", 0.0).unwrap();
    assert!(e.contains("if(lt(t,"), "{e}");
    assert!(check_expr("if(lt(t,5),system('ls'),0)").is_err());
}
#[test]
fn shift_subtitle_keeps_utf8_and_moves_timestamps() {
    let root = ws("sub");
    let src = root.join("z.srt");
    std::fs::write(&src, "1\n00:00:01,000 --> 00:00:02,500\n你好 世界\n\n2\n00:00:03.200 --> 00:00:04.000\nSecond\n").unwrap();
    let dst = root.join("shifted.srt");
    let n = shift_subtitle(&src, &dst, 2.0).unwrap();
    assert_eq!(n, 2);
    let t = std::fs::read_to_string(&dst).unwrap();
    assert!(t.contains("00:00:03,000"), "{t}");
    assert!(t.contains("00:00:04,500"), "{t}");
    assert!(t.contains("你好 世界"), "中文字幕被破坏：{t}");
}

// ---------------------------------------------------------------- 编译能力

#[test]
fn compile_builds_atempo_chain_and_force_keyframes() {
    let (root, p) = base("comp_speed", "audio", "a.mp3");
    let mut p = p;
    p.sources.push(Source::new("", "color"));
    p.main_video = Some(1);
    p.main_audio = Some(0);
    p.output.mute = false;
    p.output.speed = Some(4.0);
    p.output.force_keyframes = vec![0.0, 5.0, 12.0];
    let c = compile(&p, &root).unwrap();
    let s = argv_str(&c);
    assert!(s.matches("atempo=2").count() >= 2, "{s}");
    assert!(s.contains("-force_key_frames 0,5,12"), "{s}");
}
#[test]
fn compile_builds_audio_to_video_and_pure_audio() {
    let (root, p) = base("comp_a2v", "audio", "a.mp3");
    let mut p = p;
    p.sources.push(Source::new("", "color"));
    p.main_video = Some(1);
    p.main_audio = Some(0);
    let c = compile(&p, &root).unwrap();
    assert!(argv_str(&c).contains("color=c=black"));

    let (root2, p2) = base("comp_pure", "audio", "a.mp3");
    let mut p2 = p2;
    p2.output.path = "out.wav".into();
    p2.output.mute = false;
    let c2 = compile(&p2, &root2).unwrap();
    assert!(argv_str(&c2).contains("-c:a pcm_s16le"), "{}", argv_str(&c2));
}
#[test]
fn compile_resize_modes_and_blur_background() {
    for (mode, expect) in [("fit", "force_original_aspect_ratio=decrease"),
                           ("fill", "force_original_aspect_ratio=increase"),
                           ("stretch", "scale=640:480"),
                           ("none", "setsar=1")] {
        let (root, p) = base(&format!("comp_rs_{mode}"), "video", "a.mp4");
        let mut p = p;
        p.output.width = Some(640); p.output.height = Some(480);
        p.output.resize_mode = mode.into();
        let c = compile(&p, &root).unwrap();
        assert!(c.filtergraph.contains(expect), "{mode}: {}", c.filtergraph);
    }
    let (root, p) = base("comp_blur", "video", "a.mp4");
    let mut p = p;
    p.output.width = Some(360); p.output.height = Some(640);
    p.output.blur_background = true;
    let c = compile(&p, &root).unwrap();
    assert!(c.filtergraph.contains("gblur=sigma=20"));
    assert!(c.filtergraph.contains("split=2"));
}
#[test]
fn compile_multi_output_uses_split_and_asplit() {
    let (root, p) = base("comp_multi", "video", "a.mp4");
    let mut p = p;
    p.output.mute = false;
    p.outputs = vec![
        Output { path: "hi.mp4".into(), width: Some(640), height: Some(360), ..Default::default() },
        Output { path: "lo.mp4".into(), width: Some(320), height: Some(180), ..Default::default() },
    ];
    // 真实执行时 probe_map 会告诉编译器素材自带音轨；这里模拟这一上下文
    let mut media = std::collections::HashMap::new();
    media.insert(0i64, MediaInfo { has_audio: true, duration: Some(3.0), ..Default::default() });
    let c = compile_plan(&p, &root, &media).unwrap();
    assert_eq!(c.output_paths.len(), 2);
    assert!(c.filtergraph.contains("split=2"));
    assert!(c.filtergraph.contains("asplit=2"), "{}", c.filtergraph);
}
#[test]
fn compile_hls_two_pass_and_frame_at() {
    let (root, p) = base("comp_hls", "video", "a.mp4");
    let mut p = p;
    p.output.hls = Some(HLSConfig { enabled: true, time: 6.0, ..Default::default() });
    let c = compile(&p, &root).unwrap();
    assert!(argv_str(&c).contains("-f hls"));
    assert!(c.output_paths[0].ends_with(".m3u8"));

    let (root2, p2) = base("comp_2p", "video", "a.mp4");
    let mut p2 = p2;
    p2.output.two_pass = true;
    let c2 = compile(&p2, &root2).unwrap();
    assert_eq!(c2.commands.len(), 2);
    assert!(pretty_argv(&c2.commands[0]).contains("-pass 1"));

    let (root3, p3) = base("comp_frame", "video", "a.mp4");
    let mut p3 = p3;
    p3.output.frame_at = Some(2.0);
    p3.output.path = "cover.png".into();
    let c3 = compile(&p3, &root3).unwrap();
    assert!(argv_str(&c3).contains("-frames:v 1"));
    assert!(c3.output_paths[0].ends_with(".png"));
}
#[test]
fn compile_writes_text_to_file_not_filter_expr() {
    let (root, p) = base("comp_text", "video", "a.mp4");
    let mut p = p;
    p.output.texts.push(TextOverlay { text: "标题 ' 注入 \" 测试".into(), ..Default::default() });
    let c = compile(&p, &root).unwrap();
    assert!(c.filtergraph.contains("drawtext=textfile="));
    assert!(!c.filtergraph.contains("标题"), "{}", c.filtergraph);
    assert!(root.join("_text_0.txt").is_file());
}
#[test]
fn compile_soft_subtitle_drops_shortest() {
    let (root, p) = base("comp_soft", "video", "a.mp4");
    touch(&root, "z.srt");
    let mut p = p;
    p.output.subtitles = "z.srt".into();
    p.output.subtitle_mode = "soft".into();
    let c = compile(&p, &root).unwrap();
    assert!(argv_str(&c).contains("-c:s mov_text"));
    assert!(!argv_str(&c).contains("-shortest"), "软字幕流不该加 -shortest");
}

// ---------------------------------------------------------------- P0 诚实性

#[test]
fn capabilities_and_unsupported_detection() {
    assert_eq!(capability_list().arr().len(), 25);
    assert!(detect_unsupported("给视频做个实时推流到 RTMP").iter().any(|x| x == "实时推流"));
    assert!(detect_unsupported("做个贝塞尔缓动曲线").iter().any(|x| x.contains("曲线")));
    assert!(detect_intents("加个背景音乐 bgm.mp3").contains(&"audio_mix".to_string()));
    assert!(detect_intents("画面旋转 90 度").contains(&"rotate".to_string()));
    assert!(plan_changed(&Plan::default()) == false);
}
#[test]
fn rule_planner_rejects_and_recognizes() {
    let root = ws("p0");
    touch(&root, "a.mp4");
    touch(&root, "bgm.mp3");
    let mut c = FFmpegClient::offline(&root);
    let _ = c.add_media(root.join("a.mp4"), None);
    let _ = c.add_media(root.join("bgm.mp3"), None);

    let r = c.chat("给视频做个实时推流到 RTMP", true, "");
    assert_eq!(r.status, "unsupported");
    assert!(!r.ok);
    assert!(r.outputs.is_empty());

    let r = c.chat("把 GOP 调成 30", true, "");
    assert_eq!(r.status, "unrecognized");
    assert!(!r.ok);

    let r = c.chat("画面旋转 90 度", true, "");
    assert_eq!(r.status, "ok");
    assert!(r.recognized.contains(&"rotate".to_string()));
    assert!(r.command.contains("transpose=1"), "{}", r.command);

    let r = c.chat("画面旋转九十度", true, "");
    assert_eq!(r.status, "ok", "{}", r.error);
    assert!(r.recognized.contains(&"rotate".to_string()), "{:?}", r.recognized);
    assert_eq!(r.plan.as_ref().unwrap().output.rotate, 90);
    assert!(r.command.contains("transpose=1"), "{}", r.command);

    let r = c.chat("画面旋转一百八十度", true, "");
    assert_eq!(r.status, "ok", "{}", r.error);
    assert_eq!(r.plan.as_ref().unwrap().output.rotate, 180);
    assert!(r.command.contains("transpose=1,transpose=1"), "{}", r.command);

    let r = c.chat("画面旋转二百七十度", true, "");
    assert_eq!(r.status, "ok", "{}", r.error);
    assert_eq!(r.plan.as_ref().unwrap().output.rotate, 270);
    assert!(r.command.contains("transpose=2"), "{}", r.command);

    let r = c.chat("画面旋转两百七十度", true, "");
    assert_eq!(r.status, "ok", "{}", r.error);
    assert_eq!(r.plan.as_ref().unwrap().output.rotate, 270);

    let r = c.chat("加个背景音乐 bgm.mp3，声音小一点", true, "");
    assert!(r.recognized.contains(&"audio_mix".to_string()), "{:?}", r.recognized);
    assert!(r.command.contains("amix"), "{}", r.command);
}
#[test]
fn dry_run_never_executes_and_json_has_status() {
    let _g = LOCK.lock().unwrap();
    let root = ws("dry");
    touch(&root, "a.mp4");
    let mut c = FFmpegClient::offline(&root);
    let _ = c.add_media(root.join("a.mp4"), None);
    let r = c.chat("转成 webm", true, "");
    assert!(r.ok, "status={} error={} warnings={:?}", r.status, r.error, r.warnings);
    assert!(r.outputs.is_empty(), "dry-run 不该有产物");
    assert!(!r.command.is_empty());
    let j = r.to_json();
    assert_eq!(j.get("status").unwrap().as_str(), Some("ok"));
    assert!(j.get("validation").unwrap().arr().is_empty());
}

// ---------------------------------------------------------------- 真跑 FFmpeg

#[test]
fn e2e_audio_to_video_and_keyframe_readback() {
    let _g = LOCK.lock().unwrap();
    let root = ws("e2e");
    let mp3 = root.join("t.mp3");
    let ok = std::process::Command::new(ffmpeg_bin())
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi",
               "-i", "sine=frequency=440:duration=2", "-c:a", "libmp3lame"])
        .arg(&mp3).status().map(|s| s.success()).unwrap_or(false);
    assert!(ok, "生成测试音频失败");
    let mut c = FFmpegClient::offline(&root);
    let _ = c.add_media(&mp3, None);
    let plan = Plan {
        sources: vec![Source::new("t.mp3", "audio"), Source::new("", "color")],
        main_video: Some(1), main_audio: Some(0),
        output: Output { path: "out.mp4".into(), width: Some(320), height: Some(240),
            force_keyframes: vec![0.0, 1.0], mute: false, ..Default::default() },
        ..Default::default()
    };
    let r = c.chat_with_plan(&plan, false);
    assert!(r.ok, "{} {:?}", r.error, r.warnings);
    assert!(r.keyframes.contains(&0.0) && r.keyframes.contains(&1.0), "{:?}", r.keyframes);
    assert!(r.validation.iter().all(|v| v.issues.is_empty()), "{:?}", r.validation);
    assert!(root.join("out.mp4").is_file());
}
