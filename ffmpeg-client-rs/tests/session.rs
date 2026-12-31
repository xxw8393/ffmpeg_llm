//! 剪辑会话：连续指令、失败不挪 head、撤销、修复作用在上一产物。
use ffmpeg_client::runner::ffmpeg_bin;
use ffmpeg_client::session::Session;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tmp(tag: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("_test_session_{tag}"));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn make_clip(path: &Path) {
    let ok = Command::new(ffmpeg_bin())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=160x120:r=10:d=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "35",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok, "生成测试素材失败");
}

fn ready(tag: &str) -> (PathBuf, Session) {
    let dir = tmp(tag);
    let src = dir.join("in.mp4");
    make_clip(&src);
    // 模拟 Windows 默认连 Ollama：会话测试必须走离线规则规划，不依赖外部 LLM。
    std::fs::write(dir.join("config.json"), r#"{"llm_base_url":"http://127.0.0.1:9/v1"}"#).unwrap();
    let session = Session::open_offline(&dir).unwrap();
    (dir, session)
}

#[test]
fn add_original_sets_head() {
    let (_dir, mut session) = ready("add");
    let src = session.workspace().join("in.mp4");
    let info = session.add_original(&src).unwrap();
    let snap = session.snapshot();
    assert_eq!(
        snap.get("originals")
            .and_then(|v| match v {
                ffmpeg_client::Json::Arr(a) => Some(a),
                _ => None,
            })
            .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>()),
        Some(vec!["in.mp4"])
    );
    assert_eq!(snap.get("head").and_then(|v| v.as_str()), Some("in.mp4"));
    assert_eq!(info.get("ok").and_then(|v| match v {
        ffmpeg_client::Json::Bool(b) => Some(*b),
        _ => None,
    }), Some(true));
}

#[test]
fn two_rotate_turns_keep_original_and_advance_head() {
    let (dir, mut session) = ready("two");
    session.add_original(dir.join("in.mp4")).unwrap();
    let first = session.say("画面旋转 90 度", None).unwrap();
    assert_eq!(first.get("ok").and_then(|v| match v {
        ffmpeg_client::Json::Bool(b) => Some(*b),
        _ => None,
    }), Some(true), "{}", first.pretty());
    let first_out = first.get("output").and_then(|v| v.as_str()).unwrap().to_string();
    assert_ne!(first_out, "in.mp4");
    assert!(dir.join(&first_out).is_file());
    assert!(dir.join("in.mp4").is_file());
    assert!(!dir.join("out.mp4").exists());
    assert_eq!(session.snapshot().get("head").and_then(|v| v.as_str()), Some(first_out.as_str()));

    let second = session.say("画面旋转 90 度", None).unwrap();
    assert_eq!(second.get("ok").and_then(|v| match v {
        ffmpeg_client::Json::Bool(b) => Some(*b),
        _ => None,
    }), Some(true), "{}", second.pretty());
    let second_out = second.get("output").and_then(|v| v.as_str()).unwrap().to_string();
    assert_ne!(second_out, first_out);
    assert_eq!(second.get("input").and_then(|v| v.as_str()), Some(first_out.as_str()));
    assert!(dir.join("in.mp4").is_file());
    assert!(dir.join(&first_out).is_file());
    assert_eq!(session.snapshot().get("head").and_then(|v| v.as_str()), Some(second_out.as_str()));
}

#[test]
fn unrecognized_keeps_head() {
    let (dir, mut session) = ready("unrec");
    session.add_original(dir.join("in.mp4")).unwrap();
    let before = session.snapshot().get("head").and_then(|v| v.as_str()).unwrap().to_string();
    let result = session.say("今天天气怎么样", None).unwrap();
    assert_eq!(result.get("status").and_then(|v| v.as_str()), Some("unrecognized"), "{}", result.pretty());
    assert_eq!(session.snapshot().get("head").and_then(|v| v.as_str()), Some(before.as_str()));
}

#[test]
fn undo_restores_previous_head() {
    let (dir, mut session) = ready("undo");
    session.add_original(dir.join("in.mp4")).unwrap();
    let first = session.say("画面旋转 90 度", None).unwrap();
    assert_eq!(first.get("status").and_then(|v| v.as_str()), Some("ok"), "{}", first.pretty());
    let first_out = first.get("output").and_then(|v| v.as_str()).unwrap().to_string();
    let undone = session.undo().unwrap();
    assert_eq!(undone.get("head").and_then(|v| v.as_str()), Some("in.mp4"));
    assert!(dir.join(first_out).is_file());
}

#[test]
fn repair_phrase_acts_on_previous_output() {
    let (dir, mut session) = ready("repair");
    session.add_original(dir.join("in.mp4")).unwrap();
    let first = session.say("画面旋转 90 度", None).unwrap();
    assert_eq!(first.get("status").and_then(|v| v.as_str()), Some("ok"), "{}", first.pretty());
    let first_out = first.get("output").and_then(|v| v.as_str()).unwrap().to_string();
    let repair = session.say("再旋转 90 度", None).unwrap();
    assert_eq!(repair.get("kind").and_then(|v| v.as_str()), Some("repair"));
    assert_eq!(repair.get("input").and_then(|v| v.as_str()), Some(first_out.as_str()));
    assert!(dir.join("in.mp4").is_file());
}

#[test]
fn non_canonical_workspace_cleans_intermediate_output() {
    let (dir, _) = ready("canon");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let indirect = dir.join("sub").join("..");
    let mut session = Session::open_offline(&indirect).unwrap();
    session.add_original(indirect.join("in.mp4")).unwrap();
    let first = session.say("画面旋转 90 度", None).unwrap();
    assert_eq!(first.get("status").and_then(|v| v.as_str()), Some("ok"), "{}", first.pretty());
    assert!(!dir.join("out.mp4").exists());
}
