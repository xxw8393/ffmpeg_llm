//! v0.4 双模后端 + 异步任务层的集成测试（真跑本机 FFmpeg 链路桩）。
//! 与 ffmpeg-client-py/tests/test_cloud.py 逐用例对等。
use ffmpeg_client::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

fn ws(tag: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("_cloud_{tag}"));
    let _ = std::fs::remove_dir_all(&p);
    let _ = std::fs::create_dir_all(&p);
    p
}
fn make_clip(dst: &Path) {
    let ok = Command::new(ffmpeg_bin()).args([
        "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc=s=160x120:r=10:d=1",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "35",
        "-c:a", "aac", "-shortest"]).arg(dst)
        .status().map(|s| s.success()).unwrap_or(false);
    assert!(ok, "生成测试素材失败");
}
fn local(tag: &str) -> FFmpegClient {
    let root = ws(tag);
    make_clip(&root.join("clip.mp4"));
    let mut c = FFmpegClient::offline(&root);
    c.add_media(root.join("clip.mp4"), None).unwrap();
    c
}
fn cloud(tag: &str, delay: f64) -> FFmpegClient {
    let root = ws(tag);
    make_clip(&root.join("clip.mp4"));
    let mut c = FFmpegClient::mock_cloud(&root, delay);
    c.add_media(root.join("clip.mp4"), None).unwrap();
    c
}
fn cloud_plan(op: &str) -> Plan {
    Plan {
        sources: vec![Source::new("clip.mp4", "video")],
        backend: "cloud".into(), cloud_op: Some(op.into()),
        output: Output { path: "result.mp4".into(), ..Default::default() },
        ..Default::default()
    }
}

// ---------------------------------------------------------------- schema

#[test]
fn cloud_op_detection() {
    assert_eq!(detect_cloud_op("把这个视频超分到 1080p"), Some("super_resolution".into()));
    assert_eq!(detect_cloud_op("把视频里的硬字幕擦掉"), Some("erase_subtitle".into()));
    assert_eq!(detect_cloud_op("语音转字幕，生成 SRT"), Some("asr_subtitles".into()));
    assert_eq!(detect_cloud_op("人声和背景音分离"), Some("separate_voice".into()));
    assert_eq!(detect_cloud_op("做一段高光智剪"), Some("highlights".into()));
    assert_eq!(detect_cloud_op("把这张图抠图去背景"), Some("remove_background".into()));
    assert_eq!(detect_cloud_op("画面旋转 90 度"), None);
}

#[test]
fn routed_unsupported() {
    assert!(detect_unsupported("超分到 1080p").iter().any(|x| x == "AI 视频增强"));
    assert!(!detect_unsupported_routed("超分到 1080p", Some("super_resolution"))
        .iter().any(|x| x == "AI 视频增强"));
    assert!(detect_unsupported("自动语音识别生成字幕")
        .iter().any(|x| x == "语音识别生成字幕"));
    assert!(!detect_unsupported_routed("自动语音识别生成字幕", Some("asr_subtitles"))
        .iter().any(|x| x == "语音识别生成字幕"));
    // 连云端也不做的仍然硬拒绝
    assert!(detect_unsupported_routed("实时推流到 RTMP", None).iter().any(|x| x == "实时推流"));
    assert!(detect_unsupported_routed("给视频做个 AI 补帧", None)
        .iter().any(|x| x == "AI 视频增强"));
}

#[test]
fn cloud_capability_list_shape() {
    assert_eq!(cloud_capability_list().arr().len(), 6);
    assert_eq!(capability_list().arr().len(), 25);  // 本地清单不变
    assert_eq!(cloud_output_suffix("asr_subtitles"), Some("srt"));
    assert_eq!(cloud_output_suffix("separate_voice"), Some("mp3"));
    assert_eq!(cloud_output_suffix("nope"), None);
}

#[test]
fn validate_backend_consistency() {
    let base = || Plan { sources: vec![Source::new("a.mp4", "video")], ..Default::default() };
    let mut p = base(); p.backend = "local".into(); p.cloud_op = Some("super_resolution".into());
    assert!(validate(&p).is_err());
    let mut p = base(); p.backend = "cloud".into();
    assert!(validate(&p).is_err());
    let mut p = base(); p.backend = "cloud".into(); p.cloud_op = Some("not_an_op".into());
    assert!(validate(&p).is_err());
    let mut p = base(); p.backend = "weird".into();
    assert!(validate(&p).is_err());
    let mut p = base(); p.backend = "auto".into(); p.cloud_op = Some("super_resolution".into());
    assert!(validate(&p).is_ok());
}

#[test]
fn plan_json_roundtrip_keeps_cloud_fields() {
    let p = Plan {
        sources: vec![Source::new("a.mp4", "video")],
        backend: "cloud".into(), cloud_op: Some("erase_subtitle".into()),
        cloud_params: vec![("version".into(), jstr("pro")),
                           ("output".into(), jstr("clean.mp4"))],
        ..Default::default()
    };
    let back = Plan::from_json(&parse(&p.to_json().dump()).unwrap());
    assert_eq!(back.backend, "cloud");
    assert_eq!(back.cloud_op, Some("erase_subtitle".into()));
    assert_eq!(back.cloud_params.len(), 2);
    assert_eq!(params_obj(&back.cloud_params).get("version").unwrap().as_str(), Some("pro"));
}

#[test]
fn task_record_json_roundtrip() {
    let mut r = TaskRecord::default();
    r.task_id = "task_x".into(); r.op = "highlights".into();
    r.provider = "mock".into(); r.state = "succeeded".into();
    r.outputs = vec!["/tmp/a.mp4".into()]; r.poll_count = 3;
    let back = TaskRecord::from_json(&r.to_json());
    assert_eq!(back.task_id, r.task_id);
    assert_eq!(back.state, r.state);
    assert_eq!(back.poll_count, 3);
    assert!(back.done());
}

// ---------------------------------------------------------------- client

#[test]
fn no_provider_is_explicitly_unavailable() {
    let c = local("unavail");
    let r = c.chat("把这个视频超分增强到 1080p", false, "");
    assert_eq!(r.status, "cloud_unavailable", "{:?}", r.warnings);
    assert!(!r.ok);
    assert_eq!(r.backend, "cloud");
    assert!(r.outputs.is_empty());
    assert!(r.warnings.iter().any(|w| w.contains("未静默降级")), "{:?}", r.warnings);
    assert!(r.error.contains("CloudProvider"));
}

#[test]
fn hard_unsupported_still_hard() {
    let c = local("hard");
    let r = c.chat("给视频做个实时推流到 RTMP", false, "");
    assert_eq!(r.status, "unsupported");
    assert!(!r.ok);
}

#[test]
fn backend_override_local_clears_cloud() {
    let c = local("override");
    let r = c.chat_with_backend("把这个视频超分增强到 1080p", true, "", Some("local"));
    assert_eq!(r.status, "ok", "{} {:?}", r.error, r.warnings);
    assert_eq!(r.backend, "local");
    assert!(r.plan.as_ref().unwrap().cloud_op.is_none());
    assert!(r.command.contains("ffmpeg"), "{}", r.command);
}

#[test]
fn mock_provider_full_pipeline() {
    let _g = LOCK.lock().unwrap();
    let c = cloud("full", 0.15);
    let r = c.chat("把这个视频超分增强到 1080p", false, "");
    assert!(r.ok, "{} {} {:?}", r.status, r.error, r.warnings);
    assert_eq!(r.status, "ok");
    assert_eq!(r.backend, "cloud");
    let t = r.task.as_ref().unwrap();
    assert_eq!(t.get("state").unwrap().as_str(), Some("succeeded"));
    assert_eq!(t.get("op").unwrap().as_str(), Some("super_resolution"));
    assert!(t.get("poll_count").unwrap().i_or(0) >= 1);
    assert!(!r.outputs.is_empty());
    assert!(Path::new(&r.outputs[0]).is_file());
    assert!(r.warnings.iter().any(|w| w.contains("mock provider")), "{:?}", r.warnings);
}

#[test]
fn stepwise_submit_poll_fetch() {
    let _g = LOCK.lock().unwrap();
    let c = cloud("step", 0.25);
    let plan = cloud_plan("erase_subtitle");
    let rec = c.submit_task(&plan).unwrap();
    assert_eq!(rec.state, "pending");
    assert_eq!(rec.poll_count, 0);
    let mut r = c.poll_task(&rec.task_id).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !r.done() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        r = c.poll_task(&rec.task_id).unwrap();
    }
    assert_eq!(r.state, "succeeded", "{}", r.error);
    let r = c.fetch_task(&rec.task_id, Some("clean.mp4")).unwrap();
    assert!(c.workspace.join("clean.mp4").is_file());
    assert!(r.warnings.iter().any(|w| w.contains("mock provider")));
}

#[test]
fn dry_run_does_not_submit() {
    let c = cloud("dry", 0.1);
    let r = c.chat("语音转字幕，生成 SRT", true, "");
    assert!(r.ok, "{} {:?}", r.error, r.warnings);
    assert_eq!(r.backend, "cloud");
    assert_eq!(r.task.as_ref().unwrap().get("task_id").unwrap().as_str(), Some("task_dry_run"));
    assert!(r.outputs.is_empty());
    assert!(!c.workspace.join("_tasks/task_dry_run").exists());
}

#[test]
fn task_timeout_marks_failed() {
    let _g = LOCK.lock().unwrap();
    let root = ws("timeout");
    make_clip(&root.join("clip.mp4"));
    let provider = Box::new(MockCloudProvider::new(&root, 5.0));
    let runner = TaskRunner::new(provider, 0.02, 0.1);
    let rec = runner.run("highlights", &jobj(vec![]),
        &[root.join("clip.mp4").to_string_lossy().to_string()], "hl.mp4");
    assert_eq!(rec.state, "failed");
    assert!(rec.error.contains("超时"), "{}", rec.error);
}

#[test]
fn cloud_output_and_inputs() {
    let mut p = cloud_plan("asr_subtitles");
    p.cloud_params = vec![("output".into(), jstr("subs.txt"))];
    assert_eq!(task_output(&p), "subs.srt");
    let root = ws("io");
    make_clip(&root.join("clip.mp4"));
    assert_eq!(task_inputs(&p, &root).len(), 1);
}

#[test]
fn local_capabilities_unchanged() {
    let c = local("local_cap");
    let r = c.chat("画面旋转 90 度", true, "");
    assert_eq!(r.status, "ok");
    assert_eq!(r.backend, "local");
    assert!(r.task.is_none());
    assert!(r.command.contains("transpose=1"), "{}", r.command);
}

#[test]
fn json_output_has_backend_and_task() {
    let _g = LOCK.lock().unwrap();
    let c = cloud("json", 0.1);
    let r = c.chat("做一段高光智剪", false, "");
    let j = r.to_json();
    assert_eq!(j.get("backend").unwrap().as_str(), Some("cloud"));
    assert!(j.get("task").is_some());
    assert_eq!(r.to_json().get("status").unwrap().as_str(), Some("ok"));
}

// ---------------------------------------------------------------- v0.4.1 云端语义透传

fn ctx_params(text: &str, notes: &str, op: Option<&str>) -> Json {
    params_obj(&capture_cloud_context(text, notes, op))
}

#[test]
fn context_capture_prompt_and_notes() {
    let j = ctx_params("语音转字幕，生成 SRT", "云端语音转写 SRT", None);
    assert_eq!(j.get("prompt").unwrap().as_str(), Some("语音转字幕，生成 SRT"));
    assert_eq!(j.get("notes").unwrap().as_str(), Some("云端语音转写 SRT"));
}

#[test]
fn context_capture_highlight_details() {
    let j = ctx_params("剪 3 个 15 秒高光，偏燃向，做成竖屏", "高光智剪", Some("highlights"));
    assert_eq!(j.get("clip_count").unwrap().i_or(0), 3);
    assert_eq!(j.get("clip_duration_s").unwrap().f_or(0.0), 15.0);
    assert_eq!(j.get("style").unwrap().as_str(), Some("energetic"));
    assert_eq!(j.get("style_raw").unwrap().as_str(), Some("燃向"));
    assert_eq!(j.get("aspect_ratio").unwrap().as_str(), Some("9:16"));
}

#[test]
fn context_capture_cn_numeral_and_minutes() {
    let j = ctx_params("剪三段高光，每段 2 分钟", "", Some("highlights"));
    assert_eq!(j.get("clip_count").unwrap().i_or(0), 3);
    assert_eq!(j.get("clip_duration_s").unwrap().f_or(0.0), 120.0);
}

#[test]
fn context_resolution_is_not_clip_count() {
    let j = ctx_params("把这个视频增强到 1080p", "", Some("super_resolution"));
    assert_eq!(j.get("resolution").unwrap().as_str(), Some("1080p"));
    assert!(j.get("clip_count").is_none());
    assert!(j.get("clip_duration_s").is_none());
}

#[test]
fn context_duration_needs_context() {
    let j = ctx_params("在第 5 秒打关键帧", "", Some("super_resolution"));
    assert!(j.get("clip_duration_s").is_none());
}

#[test]
fn context_op_specific_stem() {
    assert_eq!(ctx_params("扒伴奏", "", Some("separate_voice"))
        .get("stem").unwrap().as_str(), Some("bgm"));
    assert_eq!(ctx_params("把人声提出来", "", Some("separate_voice"))
        .get("stem").unwrap().as_str(), Some("vocals"));
    assert_eq!(ctx_params("人声和伴奏都要", "", Some("separate_voice"))
        .get("stem").unwrap().as_str(), Some("both"));
}

#[test]
fn context_op_specific_language_and_target() {
    assert_eq!(ctx_params("语音转日文字幕", "", Some("asr_subtitles"))
        .get("language").unwrap().as_str(), Some("ja"));
    assert_eq!(ctx_params("擦掉水印", "", Some("erase_subtitle"))
        .get("target").unwrap().as_str(), Some("watermark"));
}

#[test]
fn context_merge_explicit_wins() {
    let auto = capture_cloud_context("剪 3 个 15 秒高光", "说明", Some("highlights"));
    let explicit = vec![("clip_count".to_string(), jnum(7.0)),
                        ("prompt".to_string(), jstr("覆盖后的原文"))];
    let j = params_obj(&merge_cloud_params(&auto, &explicit));
    assert_eq!(j.get("clip_count").unwrap().i_or(0), 7);
    assert_eq!(j.get("clip_duration_s").unwrap().f_or(0.0), 15.0);
    assert_eq!(j.get("prompt").unwrap().as_str(), Some("覆盖后的原文"));
    assert_eq!(j.get("notes").unwrap().as_str(), Some("说明"));
}

#[test]
fn context_chat_passes_full_context() {
    let _g = LOCK.lock().unwrap();
    let c = cloud("ctx_full", 0.1);
    let text = "剪 3 个 15 秒高光，偏燃向";
    let r = c.chat(text, false, "");
    assert!(r.ok, "{} {} {:?}", r.status, r.error, r.warnings);
    let pj = params_obj(&r.plan.as_ref().unwrap().cloud_params);
    let tj = r.task.as_ref().unwrap().get("params").unwrap();
    for j in [&pj, tj] {
        assert_eq!(j.get("prompt").unwrap().as_str(), Some(text));
        assert!(j.get("notes").is_some());
        assert_eq!(j.get("clip_count").unwrap().i_or(0), 3);
        assert_eq!(j.get("clip_duration_s").unwrap().f_or(0.0), 15.0);
        assert_eq!(j.get("style").unwrap().as_str(), Some("energetic"));
    }
}

#[test]
fn context_dry_run_contract_keeps_prompt() {
    let c = cloud("ctx_dry", 0.1);
    let r = c.chat("把这个视频超分增强到 1080p", true, "");
    let t = r.task.as_ref().unwrap();
    assert_eq!(t.get("task_id").unwrap().as_str(), Some("task_dry_run"));
    let p = t.get("params").unwrap();
    assert!(p.get("prompt").is_some());
    assert_eq!(p.get("resolution").unwrap().as_str(), Some("1080p"));
}

#[test]
fn context_handwritten_plan_has_notes() {
    let _g = LOCK.lock().unwrap();
    let c = cloud("ctx_plan", 0.1);
    let mut plan = cloud_plan("highlights");
    plan.cloud_params = vec![("clip_count".into(), jnum(2.0))];
    plan.notes = "手写计划说明".into();
    let rec = c.submit_task(&plan).unwrap();
    let p = &rec.params;
    assert_eq!(p.get("clip_count").unwrap().i_or(0), 2);
    assert_eq!(p.get("notes").unwrap().as_str(), Some("手写计划说明"));
    assert!(p.get("prompt").is_none(), "没原文就不编造");
}

#[test]
fn context_local_plan_is_untouched() {
    let c = local("ctx_local");
    let r = c.chat("画面旋转 90 度", true, "");
    assert_eq!(r.backend, "local");
    assert!(r.plan.as_ref().unwrap().cloud_params.is_empty());
}
