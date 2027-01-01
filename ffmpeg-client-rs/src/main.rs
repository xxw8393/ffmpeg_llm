//! CLI：ffmpeg-client "画面旋转 90 度" --media a.mp4 --dry-run
use ffmpeg_client::json::{Json, jobj};
use ffmpeg_client::llm::{OpenAIPlanner, RulePlanner, Planner};
use ffmpeg_client::schema::{capability_list, cloud_capability_list};
use ffmpeg_client::client::FFmpegClient;
use ffmpeg_client::tasks::MockCloudProvider;

fn usage() {
    println!("ffmpeg-client {} — 用自然语言驱动 FFmpeg", ffmpeg_client::VERSION);
    println!();
    println!("用法：ffmpeg-client <自然语言需求> [选项]");
    println!();
    println!("选项：");
    println!("  --workspace <dir>    工作区目录（素材与产物都放这里，默认 ./workspace）");
    println!("  --media <file>       登记素材文件，可重复");
    println!("  --dry-run            只打印命令不执行");
    println!("  --llm                用真实 LLM（读 OPENAI_API_KEY / OPENAI_BASE_URL / OPENAI_MODEL）");
    println!("  --model <name>       模型名");
    println!("  --base-url <url>     OpenAI-compatible 端点");
    println!("  --api-key <key>      API Key");
    println!("  --json               以 JSON 输出结果");
    println!("  --capabilities       打印当前支持的能力清单并退出");
    println!("  --doctor             一键体检（ffmpeg/ffprobe、编码器、滤镜、funasr-mnn）");
    println!("  --config             查看当前持久化配置（<workspace>/config.json）");
    println!("  --set-config <json>  增量合并并持久化配置（一次设置持续生效）");
    println!("  --pipeline <file>    按 JSON 多步流程执行（支持 {{ \"steps\": [...] }} 或 [...]）");
    println!("  --voice              麦克风录一句口令（按回车结束），识别后执行");
    println!("  --voice-file <wav>   从音频文件识别口令后执行（无需麦克风）");
    println!("  --mcp                启动零依赖 stdio JSON-RPC MCP Server");
    println!("  --cloud-provider <x> 云端后端：none=纯本地（默认）/ mock=本地链路桩（不联网）");
    println!("  --backend <x>        覆盖 Plan 后端：local / cloud / auto（local 会清掉 cloud_op）");
    println!();
    println!("常用功能示例：");
    println!("  基础剪辑/转正:     ffmpeg-client \"画面旋转 90 度，裁剪前 10 秒\" --media in.mp4 --dry-run");
    println!("  音频降噪/增强:     ffmpeg-client \"降噪并归一化到 -16 LUFS\" --media in.mp4 --dry-run");
    println!("  高质量 GIF 导出:   ffmpeg-client \"导出为 gif\" --media in.mp4 --dry-run");
    println!("  静默/黑屏探测:     库 API 调用 detect_silence / detect_black");
    println!("  ASR 语音抽取:      库 API 调用 extract_speech_audio(\"in.mp4\", \"speech.wav\", 16000, 1, true)");
    println!("  字幕提取/双语/ASS: 库 API 调用 extract_subtitles / subtitle::{{format_bilingual_srt,to_vtt,to_ass}}");
    println!("  社媒预设/EDL/模板: 库 API 调用 workflows::{{apply_social_preset,export_edl,render_output_template}}");
    println!("  持久化配置:        ffmpeg-client --set-config '{{\"default_preset\":\"douyin\",\"default_loudnorm\":-16}}'");
    println!("  查看配置:          ffmpeg-client --config --workspace ./ws");
    println!("  环境体检:          ffmpeg-client --doctor --json");
    println!("  查看能力清单:      ffmpeg-client --capabilities --json");
    println!("  JSON Pipeline:     ffmpeg-client --pipeline flow.json --workspace ./ws --media in.mp4 --dry-run --json");
    println!("  语音口令:          ffmpeg-client --voice --media in.mp4 --workspace ./ws --dry-run");
    println!("  语音文件口令:      ffmpeg-client --voice-file cmd.wav --media in.mp4 --workspace ./ws --dry-run");
    println!("  stdio MCP Server:  ffmpeg-client --mcp --workspace ./ws");
    println!("  云端链路桩:        ffmpeg-client \"把这个视频超分增强到 1080p\" --media in.mp4 --cloud-provider mock --json");
    println!();
    println!("本地模型示例（无需 API Key，自动内嵌 SKILL.md）：");
    println!("  macOS (oMLX):      ffmpeg-client \"裁剪前 10 秒\" --media in.mp4 --base-url http://127.0.0.1:8000/v1 --model <模型名>");
    println!("  Windows (Ollama):  ffmpeg-client.exe \"裁剪前 10 秒\" --media in.mp4 --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b");
    println!();
    println!("环境变量：FFMPEG_LLM_BASE_URL / FFMPEG_LLM_MODEL / FFMPEG_LLM_API_KEY（兼容 OPENAI_*）");
}

struct Args {
    text: String, workspace: String, media: Vec<String>, dry_run: bool, auto_heal: bool,
    llm: bool, model: Option<String>, base_url: Option<String>, api_key: Option<String>,
    json: bool, capabilities: bool, doctor: bool, show_config: bool, set_config: Option<String>,
    mcp: bool, cloud_provider: String, backend: Option<String>,
    pipeline: Option<String>, voice: bool, voice_file: Option<String>,
    plan_diff: Option<(String, String)>,
    audit: Option<(String, String)>,
}
fn parse_args() -> Result<Args, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut a = Args { text: String::new(), workspace: "./workspace".into(), media: vec![],
        dry_run: false, auto_heal: false, llm: false, model: None, base_url: None, api_key: None,
        json: false, capabilities: false, doctor: false, show_config: false, set_config: None,
        mcp: false, cloud_provider: "none".into(), backend: None,
        pipeline: None, voice: false, voice_file: None, plan_diff: None, audit: None };
    let mut i = 0;
    while i < raw.len() {
        let x = &raw[i];
        match x.as_str() {
            "--workspace" => { i += 1; a.workspace = raw.get(i).ok_or("--workspace 缺参数")?.clone(); }
            "--media" => { i += 1; a.media.push(raw.get(i).ok_or("--media 缺参数")?.clone()); }
            "--model" => { i += 1; a.model = Some(raw.get(i).ok_or("--model 缺参数")?.clone()); }
            "--base-url" => { i += 1; a.base_url = Some(raw.get(i).ok_or("--base-url 缺参数")?.clone()); }
            "--api-key" => { i += 1; a.api_key = Some(raw.get(i).ok_or("--api-key 缺参数")?.clone()); }
            "--cloud-provider" => { i += 1; a.cloud_provider = raw.get(i).ok_or("--cloud-provider 缺参数")?.clone(); }
            "--backend" => { i += 1; a.backend = Some(raw.get(i).ok_or("--backend 缺参数")?.clone()); }
            "--pipeline" => { i += 1; a.pipeline = Some(raw.get(i).ok_or("--pipeline 缺参数")?.clone()); }
            "--voice-file" => { i += 1; a.voice_file = Some(raw.get(i).ok_or("--voice-file 缺参数")?.clone()); }
            "--set-config" => { i += 1; a.set_config = Some(raw.get(i).ok_or("--set-config 缺参数")?.clone()); }
            "--plan-diff" => {
                i += 1;
                let p = raw.get(i).ok_or("--plan-diff 需要 <plan.json> <breakdown.json>")?.clone();
                i += 1;
                let b = raw.get(i).ok_or("--plan-diff 需要 <plan.json> <breakdown.json>")?.clone();
                a.plan_diff = Some((p, b));
            }
            "--audit" => {
                i += 1;
                let p = raw.get(i).ok_or("--audit 需要 <plan.json> <breakdown.json>")?.clone();
                i += 1;
                let b = raw.get(i).ok_or("--audit 需要 <plan.json> <breakdown.json>")?.clone();
                a.audit = Some((p, b));
            }
            "--voice" => a.voice = true,
            "--dry-run" => a.dry_run = true,
            "--auto-heal" => a.auto_heal = true,
            "--llm" => a.llm = true,
            "--json" => a.json = true,
            "--capabilities" => a.capabilities = true,
            "--doctor" => a.doctor = true,
            "--config" => a.show_config = true,
            "--mcp" => a.mcp = true,
            "-h" | "--help" => { usage(); std::process::exit(0); }
            s if s.starts_with('-') => return Err(format!("未知选项：{s}")),
            _ => { if a.text.is_empty() { a.text = x.clone(); }
                   else { a.text.push(' '); a.text.push_str(x); } }
        }
        i += 1;
    }
    Ok(a)
}

fn print_caps(as_json: bool) {
    let caps = capability_list();
    let cloud = cloud_capability_list();
    if as_json {
        println!("{}", jobj(vec![("local", caps), ("cloud", cloud)]).pretty());
        return;
    }
    let arr = caps.arr();
    println!("本机能力 {} 类：", arr.len());
    for c in arr {
        println!("  {:<18} {}", c.get("name").unwrap().as_str().unwrap_or(""),
            c.get("description").unwrap().as_str().unwrap_or(""));
    }
    let carr = cloud.arr();
    println!("\n云端专属能力 {} 类（需 backend=auto/cloud + provider）：", carr.len());
    for c in carr {
        println!("  {:<20} {}", c.get("name").unwrap().as_str().unwrap_or(""),
            c.get("description").unwrap().as_str().unwrap_or(""));
    }
    println!();
    println!("{}", concat!("明确不支持：多轨时间线工程 / 实时推流 / 运动追踪 / 集群转码 / ",
                           "曲线动画 / AI 补帧插帧"));
}

fn main() {
    let args = match parse_args() { Ok(a) => a, Err(e) => { eprintln!("参数错误：{e}"); std::process::exit(2); } };
    if args.capabilities { print_caps(args.json); return; }
    ffmpeg_client::config::apply_packaged_runtime(&args.workspace);
    if args.doctor { ffmpeg_client::doctor::run_doctor(args.json); return; }
    if let Some(patch) = &args.set_config {
        let mut cfg = ffmpeg_client::config::UserConfig::load(&args.workspace);
        if let Err(e) = cfg.apply_patch_str(patch) {
            eprintln!("配置错误：{e}");
            std::process::exit(2);
        }
        if let Err(e) = cfg.save(&args.workspace) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        println!("{}", cfg.to_json().pretty());
        return;
    }
    if args.show_config {
        let cfg = ffmpeg_client::config::UserConfig::load(&args.workspace);
        println!("{}", cfg.to_json().pretty());
        return;
    }
    if let Some((plan_path, bd_path)) = &args.plan_diff {
        let plan_txt = std::fs::read_to_string(plan_path).unwrap_or_else(|e| {
            eprintln!("读取 Plan 失败：{e}");
            std::process::exit(2);
        });
        let bd_txt = std::fs::read_to_string(bd_path).unwrap_or_else(|e| {
            eprintln!("读取 breakdown.json 失败：{e}");
            std::process::exit(2);
        });
        let plan_json = ffmpeg_client::json::parse(&plan_txt).unwrap_or_else(|e| {
            eprintln!("解析 Plan JSON 失败：{e}");
            std::process::exit(2);
        });
        let bd_json = ffmpeg_client::json::parse(&bd_txt).unwrap_or_else(|e| {
            eprintln!("解析 breakdown.json 失败：{e}");
            std::process::exit(2);
        });
        let rep = ffmpeg_client::plan_diff::diff_plan_and_breakdown(&plan_json, &bd_json, 0.25);
        println!("{}", rep.to_json().pretty());
        if !rep.ok {
            std::process::exit(1);
        }
        return;
    }
    if let Some((plan_path, bd_path)) = &args.audit {
        let plan_txt = std::fs::read_to_string(plan_path).unwrap_or_else(|e| {
            eprintln!("读取 Plan 失败：{e}");
            std::process::exit(2);
        });
        let bd_txt = std::fs::read_to_string(bd_path).unwrap_or_else(|e| {
            eprintln!("读取 breakdown.json 失败：{e}");
            std::process::exit(2);
        });
        let plan_json = ffmpeg_client::json::parse(&plan_txt).unwrap_or_else(|e| {
            eprintln!("解析 Plan JSON 失败：{e}");
            std::process::exit(2);
        });
        let bd_json = ffmpeg_client::json::parse(&bd_txt).unwrap_or_else(|e| {
            eprintln!("解析 breakdown.json 失败：{e}");
            std::process::exit(2);
        });
        println!("{}", ffmpeg_client::plan_diff::render_audit_markdown(&plan_json, &bd_json, 0.25));
        return;
    }
    if args.mcp {
        if let Err(e) = ffmpeg_client::mcp::serve_stdio(&args.workspace) {
            eprintln!("MCP 服务失败：{e}");
            std::process::exit(1);
        }
        return;
    }
    if args.voice && args.voice_file.is_some() {
        eprintln!("参数错误：--voice 与 --voice-file 只能用一个");
        std::process::exit(2);
    }
    if (args.voice || args.voice_file.is_some()) && !args.text.is_empty() {
        eprintln!("参数错误：语音口令不能同时给文字需求");
        std::process::exit(2);
    }
    if args.text.is_empty() && args.pipeline.is_none() && !args.voice && args.voice_file.is_none() {
        usage();
        std::process::exit(2);
    }

    let user_cfg = ffmpeg_client::config::UserConfig::load(&args.workspace);
    let has_cfg_llm = !user_cfg.llm_base_url.is_empty() || !user_cfg.llm_model.is_empty();
    let planner: Box<dyn Planner> = if args.llm || args.api_key.is_some()
        || args.model.is_some() || args.base_url.is_some() || has_cfg_llm {
        let mut p = OpenAIPlanner::from_env();
        if !user_cfg.llm_model.is_empty() { p.model = user_cfg.llm_model.clone(); }
        if !user_cfg.llm_base_url.is_empty() { p.base_url = user_cfg.llm_base_url.clone(); }
        if !user_cfg.llm_api_key.is_empty() { p.api_key = user_cfg.llm_api_key.clone(); }
        if let Some(m) = args.model { p.model = m; }
        if let Some(u) = args.base_url { p.base_url = u; }
        if let Some(k) = args.api_key { p.api_key = k; }
        Box::new(p)
    } else { Box::new(RulePlanner) };

    let mut client = if args.cloud_provider == "mock" {
        let ws = std::path::PathBuf::from(&args.workspace);
        let _ = std::fs::create_dir_all(&ws);
        let provider = Box::new(MockCloudProvider::new(&ws, 0.3));
        FFmpegClient::with_cloud(&ws, Some(planner), provider, 0.1, 900.0)
    } else { FFmpegClient::new(&args.workspace, Some(planner)) };
    for m in &args.media {
        if let Err(e) = client.add_media(m, None) {
            eprintln!("登记素材失败：{e}"); std::process::exit(2);
        }
    }
    if let Some(ref pipeline_path) = args.pipeline {
        let content = match std::fs::read_to_string(pipeline_path) {
            Ok(c) => c,
            Err(e) => { eprintln!("读取 pipeline 文件失败：{e}"); std::process::exit(2); }
        };
        let pr = client.run_pipeline_json(&content, args.dry_run);
        if args.json {
            println!("{}", pr.to_json().pretty());
        } else {
            println!("{}", pr.summary());
            for (i, sr) in pr.step_results.iter().enumerate() {
                println!("  [步骤 {}] {}", i + 1, sr.summary());
            }
        }
        std::process::exit(if pr.ok { 0 } else { 1 });
    }
    let mut prompt = args.text.clone();
    let mut voice_text = None;
    if args.voice || args.voice_file.is_some() {
        match ffmpeg_client::voice::capture_voice_prompt(&args.workspace, args.voice_file.as_deref()) {
            Ok(text) => {
                prompt = text.clone();
                voice_text = Some(text);
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }
    let mut r = client.chat_with_backend(&prompt, args.dry_run, "", args.backend.as_deref());
    if !r.ok && args.auto_heal && !args.dry_run && r.status == "error" {
        let rev = format!(
            "上次 FFmpeg 执行失败，请修复参数后重新输出 Plan。\n错误：{}\n日志尾部：\n{}",
            r.error, r.stderr_tail
        );
        if !args.json {
            eprintln!("⚠ 触发 --auto-heal，正在根据报错日志自动重试 1 次…");
        }
        r = client.chat_with_backend(&prompt, args.dry_run, &rev, args.backend.as_deref());
    }

    if args.json {
        let mut payload = r.to_json();
        if let (Some(text), ffmpeg_client::Json::Obj(obj)) = (&voice_text, &mut payload) {
            obj.insert(0, ("voice_text".into(), ffmpeg_client::jstr(text)));
        }
        println!("{}", payload.pretty());
    } else {
        if let Some(text) = &voice_text {
            println!("口令：{text}");
        }
        println!("{}", r.summary());
        if !r.commands.is_empty() {
            println!("\n命令：");
            for (i, c) in r.commands.iter().enumerate() { println!("  [{}] {}", i + 1, c); }
        } else if !r.command.is_empty() {
            println!("\n命令：\n{}", r.command);
        }
        if !r.validation.is_empty() {
            println!("\n产物校验：");
            for v in &r.validation {
                let j: Json = v.to_json();
                println!("  {}: {:?}s {:?} issues={:?}",
                    j.get("path").unwrap().as_str().unwrap_or(""),
                    j.get("duration_s").unwrap().as_f64(),
                    j.get("resolution").unwrap().as_str(),
                    v.issues);
            }
        }
        if !r.stderr_tail.is_empty() && !r.ok {
            println!("\nFFmpeg 日志尾部：\n{}", r.stderr_tail);
        }
    }
    std::process::exit(if r.ok { 0 } else { 1 });
}
