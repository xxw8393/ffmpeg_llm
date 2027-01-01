//! rea-video-rs：VIDEO.md 工具层拆解的 Rust 零 crate 对等实现。
//!   decompose <video> -o <out> [--scene 0.35] [--json]
//!   probe     <video> --json
//!   videomd   <out> [--check] [--json]
mod json;
mod probe;
mod breakdown;
mod viewrec;
mod pipeline;

use crate::json::*;
use crate::breakdown::{decompose, render_package, check_package, VERSION};
use std::path::{Path, PathBuf};

fn usage() -> String {
    format!("rea-video-rs {VERSION} — 工具层视频拆解 → VIDEO.md 包（零 crate 依赖）\n\n\
用法：\n  \
  rea-video-rs decompose <video> -o <out> [--scene 0.35] [--json]\n  \
  rea-video-rs probe     <video> --json\n  \
  rea-video-rs videomd   <out> [--check] [--json]\n\n\
说明：只做可测的工具层证据（切镜/帧节奏/噪声代理/AIGC 元数据/音频包络）。\n\
     视觉判定、反向提示词、声音分离与视频生成走 CloudProvider / Python 侧，不编造。")
}

struct Args { cmd: String, pos: Vec<String>, out: Option<PathBuf>, scene: f64, json: bool, check: bool }

fn parse_args() -> Result<Args, String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.is_empty() || a[0] == "--help" || a[0] == "-h" { return Err(usage()); }
    let mut r = Args { cmd: a[0].clone(), pos: vec![], out: None, scene: 0.35, json: false, check: false };
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "-o" | "--out" => { i += 1; r.out = Some(PathBuf::from(a.get(i).ok_or("-o 缺参数")?)); }
            "--scene" => { i += 1; r.scene = a.get(i).ok_or("--scene 缺参数")?.parse().unwrap_or(0.35); }
            "--json" => r.json = true,
            "--check" => r.check = true,
            x if x.starts_with('-') => return Err(format!("未知选项：{x}")),
            x => r.pos.push(x.into()),
        }
        i += 1;
    }
    Ok(r)
}

fn execute(a: &Args) -> Result<String, String> {
    match a.cmd.as_str() {
        "probe" => {
            let p = Path::new(a.pos.first().ok_or("probe 需要视频路径")?);
            probe::evidence(p, a.scene).map(|e| e.pretty())
        }
        "decompose" => {
            let p = Path::new(a.pos.first().ok_or("decompose 需要视频路径")?);
            let out = a.out.clone().unwrap_or_else(|| PathBuf::from("out/ref"));
            let (bd, files) = decompose(p, &out, a.scene)?;
            Ok(if a.json {
                jobj(vec![("ok", jbool(true)), ("package", jstr(out.to_string_lossy())),
                          ("shots", jnum(bd.get("shots").map(|v| v.arr().len() as f64).unwrap_or(0.0))),
                          ("confidence", bd.get("confidence").cloned().unwrap_or_else(jnull)),
                          ("files", jarr(files.into_iter().map(jstr).collect()))]).pretty()
            } else {
                format!("拆解完成：{} 个镜头 → {}\n写出的文件：\n  {}",
                    bd.get("shots").map(|v| v.arr().len()).unwrap_or(0),
                    out.display(), files.join("\n  "))
            })
        }
        "videomd" => {
            let out = Path::new(a.pos.first().ok_or("videomd 需要包目录")?);
            if a.check {
                let issues = check_package(out);
                Ok(if a.json {
                    jobj(vec![("ok", jbool(issues.is_empty())),
                              ("issues", jarr(issues.into_iter().map(jstr).collect()))]).pretty()
                } else if issues.is_empty() { "✅ VIDEO.md 包校验通过".into() }
                else { format!("❌ {} 个问题：\n  {}", issues.len(), issues.join("\n  ")) })
            } else {
                let raw = std::fs::read_to_string(out.join("breakdown.json"))
                    .map_err(|e| format!("读 breakdown.json 失败：{e}"))?;
                let bd = parse(&raw).map_err(|e| format!("JSON 解析失败：{e}"))?;
                let files = render_package(&bd, out)?;
                Ok(if a.json {
                    jobj(vec![("ok", jbool(true)),
                              ("files", jarr(files.into_iter().map(jstr).collect()))]).pretty()
                } else { format!("已从 breakdown.json 重建 VIDEO.md 包（{} 个文件）", files.len()) })
            }
        }
        x => Err(format!("未知命令：{x}\n\n{}", usage())),
    }
}

fn main() {
    // viewrec 层用独立参数解析（--left/--right/--ir/--backend 等），不污染主 CLI schema
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let dispatch = |f: fn(&[String]) -> Result<String, String>| {
        match f(&argv) {
            Ok(s) => println!("{s}"),
            Err(e) => { eprintln!("错误：{e}"); std::process::exit(1); }
        }
    };
    if !argv.is_empty() && ["storyboard", "compare", "contact", "record", "ir-demo"]
        .contains(&argv[0].as_str()) { dispatch(viewrec::execute); return; }
    if !argv.is_empty() && ["plan-diff", "audit", "semantics", "review", "drive",
                           "remake", "verify", "guard"].contains(&argv[0].as_str()) {
        dispatch(pipeline::execute); return;
    }
    let a = match parse_args() { Ok(x) => x, Err(e) => { println!("{e}"); return; } };
    match execute(&a) {
        Ok(s) => println!("{s}"),
        Err(e) => { eprintln!("错误：{e}"); std::process::exit(1); }
    }
}
