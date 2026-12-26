//! 零依赖 stdio JSON-RPC 2.0 MCP Server（Rust 主力版）。
//!
//! 用法：
//!     ffmpeg-client --mcp --workspace ./ws

use std::io::{self, BufRead, Write};

use crate::client::FFmpegClient;
use crate::json::{jarr, jbool, jint, jobj, jstr, Json};
use crate::runner::{detect_black, detect_silence, probe};
use crate::schema::{capability_list, cloud_capability_list};

fn tools_json() -> Json {
    jarr(vec![
        jobj(vec![
            ("name", jstr("ffmpeg_capabilities")),
            ("description", jstr("返回本机与云端能力清单（机器可读 JSON）")),
            ("inputSchema", jobj(vec![("type", jstr("object")), ("properties", jobj(vec![]))])),
        ]),
        jobj(vec![
            ("name", jstr("ffmpeg_probe")),
            ("description", jstr("使用 ffprobe 探测媒体文件信息")),
            ("inputSchema", jobj(vec![
                ("type", jstr("object")),
                ("properties", jobj(vec![("path", jobj(vec![("type", jstr("string"))]))])),
                ("required", jarr(vec![jstr("path")])),
            ])),
        ]),
        jobj(vec![
            ("name", jstr("ffmpeg_chat")),
            ("description", jstr("用自然语言生成并执行受控 FFmpeg 编辑计划")),
            ("inputSchema", jobj(vec![
                ("type", jstr("object")),
                ("properties", jobj(vec![
                    ("prompt", jobj(vec![("type", jstr("string"))])),
                    ("dry_run", jobj(vec![("type", jstr("boolean"))])),
                ])),
                ("required", jarr(vec![jstr("prompt")])),
            ])),
        ]),
        jobj(vec![
            ("name", jstr("ffmpeg_detect_silence")),
            ("description", jstr("使用 FFmpeg silencedetect 探测静音区间")),
            ("inputSchema", jobj(vec![
                ("type", jstr("object")),
                ("properties", jobj(vec![("path", jobj(vec![("type", jstr("string"))]))])),
                ("required", jarr(vec![jstr("path")])),
            ])),
        ]),
        jobj(vec![
            ("name", jstr("ffmpeg_detect_black")),
            ("description", jstr("使用 FFmpeg blackdetect 探测黑屏区间")),
            ("inputSchema", jobj(vec![
                ("type", jstr("object")),
                ("properties", jobj(vec![("path", jobj(vec![("type", jstr("string"))]))])),
                ("required", jarr(vec![jstr("path")])),
            ])),
        ]),
    ])
}

fn ok_resp(id: Json, result: Json) -> Json {
    jobj(vec![("jsonrpc", jstr("2.0")), ("id", id), ("result", result)])
}

fn err_resp(id: Json, code: i64, msg: &str) -> Json {
    jobj(vec![
        ("jsonrpc", jstr("2.0")),
        ("id", id),
        ("error", jobj(vec![("code", jint(code)), ("message", jstr(msg))])),
    ])
}

fn tool_text(payload: Json, is_error: bool) -> Json {
    jobj(vec![
        ("content", jarr(vec![jobj(vec![
            ("type", jstr("text")),
            ("text", jstr(payload.dump())),
        ])])),
        ("isError", jbool(is_error)),
    ])
}

pub fn handle_request(req: &Json, client: &mut FFmpegClient) -> Option<Json> {
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = req.get("id").cloned().unwrap_or(Json::Null);
    if method == "notifications/initialized" {
        return None;
    }
    if method == "initialize" {
        return Some(ok_resp(id, jobj(vec![
            ("protocolVersion", jstr("2024-11-05")),
            ("capabilities", jobj(vec![("tools", jobj(vec![]))])),
            ("serverInfo", jobj(vec![
                ("name", jstr("ffmpeg-client-rs")),
                ("version", jstr(crate::VERSION)),
            ])),
        ])));
    }
    if method == "tools/list" {
        return Some(ok_resp(id, jobj(vec![("tools", tools_json())])));
    }
    if method == "tools/call" {
        let params = req.get("params");
        let name = params.and_then(|p| p.get("name")).and_then(|v| v.as_str()).unwrap_or("");
        let args = params.and_then(|p| p.get("arguments"));
        let path = args.and_then(|a| a.get("path")).and_then(|v| v.as_str()).unwrap_or("");
        return Some(match name {
            "ffmpeg_capabilities" => ok_resp(id, tool_text(jobj(vec![
                ("local", capability_list()),
                ("cloud", cloud_capability_list()),
            ]), false)),
            "ffmpeg_probe" => ok_resp(id, tool_text(probe(path).summary(), false)),
            "ffmpeg_chat" => {
                let prompt = args.and_then(|a| a.get("prompt")).and_then(|v| v.as_str()).unwrap_or("");
                let dry_run = match args.and_then(|a| a.get("dry_run")) {
                    Some(Json::Bool(b)) => *b,
                    _ => true,
                };
                let res = client.chat(prompt, dry_run, "");
                ok_resp(id, tool_text(jobj(vec![
                    ("ok", jbool(res.ok)),
                    ("status", jstr(&res.status)),
                    ("backend", jstr(&res.backend)),
                    ("command", jstr(&res.command)),
                    ("error", jstr(&res.error)),
                ]), !res.ok))
            }
            "ffmpeg_detect_silence" => {
                let intervals = detect_silence(path, -35.0, 0.5);
                let arr: Vec<Json> = intervals.into_iter().map(|(s, e)| jarr(vec![Json::Num(s), Json::Num(e)])).collect();
                ok_resp(id, tool_text(jobj(vec![("intervals", jarr(arr))]), false))
            }
            "ffmpeg_detect_black" => {
                let intervals = detect_black(path, 0.5, 0.98);
                let arr: Vec<Json> = intervals.into_iter().map(|(s, e)| jarr(vec![Json::Num(s), Json::Num(e)])).collect();
                ok_resp(id, tool_text(jobj(vec![("intervals", jarr(arr))]), false))
            }
            _ => err_resp(id, -32601, &format!("未知工具：{name}")),
        });
    }
    Some(err_resp(id, -32601, &format!("未知方法：{method}")))
}

pub fn serve_stdio(workspace: &str) -> io::Result<()> {
    let mut client = FFmpegClient::new(workspace, Some(Box::new(crate::llm::RulePlanner)));
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req = match crate::json::parse(trimmed) {
            Ok(v) => v,
            Err(e) => {
                writeln!(stdout, "{}", err_resp(Json::Null, -32700, &format!("JSON 解析错误：{e}")).dump())?;
                stdout.flush()?;
                continue;
            }
        };
        if let Some(resp) = handle_request(&req, &mut client) {
            writeln!(stdout, "{}", resp.dump())?;
            stdout.flush()?;
        }
    }
    Ok(())
}
