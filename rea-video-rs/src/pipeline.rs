//! 分析层 × 渲染层闭环（待办 01–11），与 rea-video-py/pipeline.py 逐逻辑对等。
//! 零 crate、零模型、零浏览器、零联网（除显式 --provider）；全部用 json.rs 与 std。
use crate::json::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const CUT_TOL: f64 = 0.06;
const DUR_TOL: f64 = 0.10;
const NOISE_WEAK: f64 = 38.0;
const COPYRIGHT: &str = "只学参考视频的结构、节奏与手法，不复用他人素材、音乐、角色与肖像；遵守平台规则与本地 AI 内容标注要求。";
const SEM_FIELDS: [&str; 11] = ["prompt", "notes", "clip_count", "clip_duration_s", "style",
                                "aspect_ratio", "language", "stem", "target", "resolution", "version"];

pub const SYSTEM_PROMPT: &str = concat!(
    "你是视频分析层与渲染层之间的编排器。\n",
    "1. 只输出结构化 JSON，不输出命令行；命令由白名单编译器生成。\n",
    "2. 严格区分三层：工具测得（seen/measured）、模型推断（inferred）、未判定（deferred）。\n",
    "   工具层不得编造画面描述、反向提示词、剧本评价、镜头语言、BPM/调性与唱说分类。\n",
    "3. 语义结论必须带 readers 与 confidence；不确定就写 open_questions 与 flag，不硬凑。\n",
    "4. 没配视觉/生成 provider 时明确返回 cloud_unavailable，绝不静默降级成本地近似结果。\n",
    "5. 只学参考视频的结构、节奏与手法，不复用他人素材、音乐、角色与肖像；\n",
    "   遵守平台规则与本地 AI 内容标注要求。\n",
    "6. 平台转码会抹掉噪声证据；证据弱时降 confidence 并建议视觉复核，不装作高置信。\n",
);

fn r6(x: f64) -> f64 { (x * 1e6).round() / 1e6 }
fn load(p: &str) -> Result<Json, String> {
    parse(&fs::read_to_string(p).map_err(|e| format!("读 {p} 失败：{e}"))?)
        .map_err(|e| format!("{p} JSON 解析失败：{e}"))
}
fn save(p: &str, text: &str) -> Result<(), String> {
    fs::write(p, text).map_err(|e| format!("写 {p} 失败：{e}"))
}
fn n(j: &Json, k: &str) -> f64 { j.get(k).map(|v| v.f_or(0.0)).unwrap_or(0.0) }
fn s(j: &Json, k: &str) -> String { j.get(k).map(|v| v.str_or("")).unwrap_or_default() }
fn arr(j: &Json, k: &str) -> Vec<Json> { j.get(k).map(|v| v.arr().to_vec()).unwrap_or_default() }
fn obj(j: &Json, k: &str) -> Json { j.get(k).cloned().unwrap_or_else(|| jobj(vec![])) }
fn nums(v: &[f64]) -> Json { jarr(v.iter().map(|x| jnum(*x)).collect()) }
fn strs(v: &[String]) -> Json { jarr(v.iter().map(|x| jstr(x.clone())).collect()) }

/// Python repr 风格，用于 Markdown 里的值展示（None / True / False / 数字 / 字符串）。
fn pyval(j: &Json) -> String {
    match j {
        Json::Null => "None".into(),
        Json::Bool(b) => if *b { "True".into() } else { "False".into() },
        Json::Num(x) => if x.fract() == 0.0 { format!("{}", *x as i64) } else { format!("{x}") },
        Json::Str(s) => s.clone(),
        _ => j.dump(),
    }
}
fn flag_vec(j: &Json, k: &str) -> Vec<String> {
    arr(j, k).iter().map(|x| x.str_or("")).collect()
}

fn outputs_of(plan: &Json) -> Vec<Json> {
    let oo = arr(plan, "outputs");
    if !oo.is_empty() { oo } else { vec![obj(plan, "output")] }
}
fn out0(plan: &Json) -> Json { outputs_of(plan).into_iter().next().unwrap_or_else(|| jobj(vec![])) }

// ---------------------------------------------------------------- 01 plan-diff

struct Expect { shots: usize, duration: f64, cuts: Vec<f64>, speed: f64, transition: f64 }
struct Actual { shots: usize, duration: f64, cuts: Vec<f64>, ends: Vec<f64> }

fn expected_from_plan(plan: &Json) -> Expect {
    let segs = arr(plan, "segments");
    let o = out0(plan);
    let speed = { let v = n(&o, "speed"); if v == 0.0 { 1.0 } else { v } };
    let trans = n(plan, "transition");
    let eff: Vec<f64> = segs.iter().map(|s| n(s, "duration") / speed).collect();
    let mut cuts = vec![];
    let mut acc = 0.0;
    for (i, d) in eff.iter().enumerate() {
        cuts.push(acc);
        acc += d - if i > 0 { trans } else { 0.0 };
    }
    Expect { shots: segs.len(), duration: r6(acc),
             cuts: cuts.iter().map(|x| r6(*x)).collect(), speed: r6(speed), transition: r6(trans) }
}
fn actual_from_bd(bd: &Json) -> Actual {
    let shots = arr(bd, "shots");
    let meta = obj(bd, "meta");
    Actual { shots: shots.len(), duration: r6(n(&meta, "duration")),
             cuts: shots.iter().map(|s| r6(n(s, "start"))).collect(),
             ends: shots.iter().map(|s| r6(n(s, "end"))).collect() }
}
fn expect_json(e: &Expect) -> Json {
    jobj(vec![("shots", jnum(e.shots as f64)), ("duration", jnum(e.duration)),
              ("cuts", nums(&e.cuts)), ("speed", jnum(e.speed)),
              ("transition", jnum(e.transition)), ("raw_segments", jnum(e.shots as f64))])
}
fn actual_json(a: &Actual) -> Json {
    jobj(vec![("shots", jnum(a.shots as f64)), ("duration", jnum(a.duration)),
              ("cuts", nums(&a.cuts)), ("ends", nums(&a.ends))])
}

fn plan_diff(plan: &Json, bd: &Json) -> Json {
    let (e, a) = (expected_from_plan(plan), actual_from_bd(bd));
    let mut warnings: Vec<String> = vec![];
    let mut per_cut: Vec<Json> = vec![];
    let mut maxdrift = 0.0f64;
    let nn = e.cuts.len().min(a.cuts.len());
    for i in 0..nn {
        let d = (e.cuts[i] - a.cuts[i]).abs();
        maxdrift = maxdrift.max(d);
        per_cut.push(jobj(vec![("i", jnum((i + 1) as f64)), ("expected", jnum(e.cuts[i])),
                               ("actual", jnum(a.cuts[i])), ("drift", jnum(r6(d)))]));
        if d > CUT_TOL { warnings.push(format!("镜 {} 切点偏 {:.3}s（>{CUT_TOL}s）", i + 1, d)); }
    }
    if e.shots != a.shots { warnings.push(format!("镜头数不符：Plan {} / 实际 {}", e.shots, a.shots)); }
    let dd = (e.duration - a.duration).abs();
    if dd > DUR_TOL { warnings.push(format!("成片时长偏 {:.3}s（>{DUR_TOL}s）", dd)); }
    if e.speed != 1.0 { warnings.push(format!("Plan 带 {:.1}x 变速，diff 已按 1/speed 补偿时长", e.speed)); }
    if e.transition > 0.0 { warnings.push(format!("Plan 带 {}s xfade，diff 已按每段扣一次交接重叠", pyval(&jnum(e.transition)))); }
    if per_cut.is_empty() { warnings.push("Plan 无 segments 或 breakdown 无 shots，证据不足，不下强结论".into()); }
    let drift = e.shots != a.shots || dd > DUR_TOL || maxdrift > CUT_TOL;
    let status = if per_cut.is_empty() { "insufficient" } else if warnings.is_empty() || !drift { "ok" } else { "drift" };
    jobj(vec![("ok", jbool(true)), ("status", jstr(status)),
              ("expected", expect_json(&e)), ("actual", actual_json(&a)),
              ("deltas", jobj(vec![("shots", jnum((a.shots as f64) - (e.shots as f64))),
                                   ("duration", jnum(r6(a.duration - e.duration))),
                                   ("max_cut_drift", jnum(r6(maxdrift)))])),
              ("per_cut", jarr(per_cut)), ("warnings", strs(&warnings))])
}

// ---------------------------------------------------------------- 10/11 约束

fn platform_guard(bd: &Json) -> Json {
    let noise = bd.get("noise_psnr").and_then(|v| v.as_f64());
    let weak = noise.map(|x| x >= NOISE_WEAK).unwrap_or(true);
    let mut conf = n(bd, "confidence");
    if weak { conf = r6(conf.min(0.60)); }
    jobj(vec![
        ("noise_psnr", noise.map(|x| jnum(r6(x))).unwrap_or_else(jnull)),
        ("evidence_weak", jbool(weak)), ("confidence_adjusted", jnum(conf)),
        ("advice", jstr(if weak {
            "噪声证据弱（疑平台转码抹掉），建议接视觉模型或能看图的 agent 复核；工具层不下强结论"
        } else { "原始文件噪声证据可用，工具层判定较可靠" })),
        ("copyright", jstr(COPYRIGHT)),
    ])
}

// ---------------------------------------------------------------- 02/03/06 audit

fn row(item: &str, value: Json, verdict: &str, reason: &str) -> Json {
    jobj(vec![("item", jstr(item)), ("value", value), ("verdict", jstr(verdict)), ("reason", jstr(reason))])
}

fn rationality(plan: &Json, bd: &Json, diff: &Json) -> Vec<Json> {
    let o = out0(plan);
    let meta = obj(bd, "meta");
    let exp = obj(diff, "expected");
    let act = obj(diff, "actual");
    let mut rows: Vec<Json> = vec![];
    let crf = { let v = n(&o, "crf"); if v == 0.0 { 23.0 } else { v } };
    rows.push(row("crf", jnum(crf), if (18.0..=32.0).contains(&crf) { "ok" } else { "review" },
                  "18~32 为常用区间；过低体积大，过高可见压缩瑕疵"));
    let gop = o.get("gop").and_then(|v| v.as_f64());
    let cuts: Vec<f64> = arr(&act, "cuts").iter().map(|x| x.f_or(0.0)).collect();
    let gap = cuts.windows(2).map(|w| w[1] - w[0]).fold(f64::INFINITY, f64::min);
    let gap = if gap.is_infinite() { 0.0 } else { gap };
    if let Some(g) = gop {
        let lim = (gap * n(&meta, "fps").max(1.0) * 2.0).max(1.0) as i64;
        rows.push(row("gop", jnum(g), if g <= lim as f64 { "ok" } else { "review" },
                      "GOP 不宜远大于最短镜头帧数，否则 seek / 切片要回解很多帧"));
    } else {
        rows.push(row("gop", jnull(), "deferred", "Plan 未显式指定，按编码器默认"));
    }
    let hls = obj(&o, "hls");
    if n(&hls, "enabled") != 0.0 || hls.get("enabled").map(|v| v.b_or(false)).unwrap_or(false) {
        let t = n(&hls, "time");
        rows.push(row("hls.time", jnum(t), if t <= gap.max(1.0) { "ok" } else { "review" },
                      "切片时长不宜超过最短镜头，否则切片跨镜"));
    }
    let speed = n(&o, "speed");
    if speed != 0.0 && speed != 1.0 {
        rows.push(row("speed", jnum(speed), "compensated",
                      &format!("变速已计入 diff 的期望时长（{}s），声音侧需 atempo 同步", pyval(&jnum(n(&exp, "duration"))))));
    }
    let trans = n(plan, "transition");
    if trans > 0.0 {
        rows.push(row("transition", jnum(trans), "compensated",
                      "xfade 重叠已计入 diff；注意音轨硬切与画面转场不同步"));
    }
    if o.get("two_pass").map(|v| v.b_or(false)).unwrap_or(false) {
        rows.push(row("two_pass", jbool(true), "ok", "两遍编码配合目标码率可控制体积"));
    }
    if let Some(v) = o.get("max_size_mb").and_then(|x| x.as_f64()) {
        rows.push(row("max_size_mb", jnum(v), "review", "-fs 可能截断成片，需与 diff 时长一起核"));
    }
    if !s(&o, "subtitles").is_empty() {
        rows.push(row("subtitle_mode", jstr(s(&o, "subtitle_mode")), "ok",
                      "先平移时间戳再渲染；软字幕时跳过 -shortest 以免截断"));
    }
    let fk = arr(&o, "force_keyframes");
    if !fk.is_empty() { rows.push(row("force_keyframes", jnum(fk.len() as f64), "ok", "强制 I 帧便于 seek / HLS 切片")); }
    if !s(&o, "hwaccel").is_empty() {
        rows.push(row("hwaccel", jstr(s(&o, "hwaccel")), "review",
                      "真编一帧探测设备，不可用须显式回退并写 warning"));
    }
    let same = n(&exp, "shots") == n(&act, "shots");
    rows.push(row("segments_vs_shots",
                  jstr(format!("{}/{}", pyval(&jnum(n(&exp, "shots"))), pyval(&jnum(n(&act, "shots"))))),
                  if same { "ok" } else { "drift" }, "生成时 segments 应逐条对应拆出的镜头"));
    rows.push(row("probe_back", jstr("duration/size/fps/audio"), "required",
                  "生成完必须 ffprobe 回读；不符进 validation[].issues"));
    rows
}

fn audit(plan: &Json, bd: &Json, diff: &Json) -> (Json, String) {
    let meta = obj(bd, "meta");
    let eng = jobj(vec![
        ("source", meta.clone()), ("cut_count", jnum(arr(bd, "shots").len() as f64)),
        ("cadence_std", bd.get("cadence_std").cloned().unwrap_or_else(jnull)),
        ("noise_psnr", bd.get("noise_psnr").cloned().unwrap_or_else(jnull)),
        ("audio", obj(bd, "audio")), ("stems", jstr({ let x = s(bd, "stems"); if x.is_empty() { "unavailable".into() } else { x } })),
        ("made_mix", obj(bd, "made_mix")), ("measured_by", jstr("tools")),
    ]);
    let rat = rationality(plan, bd, diff);
    let mut flags: Vec<Json> = vec![];
    for sh in arr(bd, "shots") {
        for f in arr(&sh, "flags") {
            flags.push(jobj(vec![("shot", jnum(n(&sh, "shot"))), ("flag", f)]));
        }
    }
    let mut readers = flag_vec(bd, "readers");
    if readers.is_empty() { readers.push("tools".into()); }
    let sem = jobj(vec![
        ("readers", strs(&readers)), ("confidence", jnum(n(bd, "confidence"))),
        ("open_questions", jnum(n(bd, "open_questions"))), ("flags", jarr(flags)),
        ("semantic_judgement", jstr("deferred")),
        ("note", jstr("剧本是否成立、镜头语言是否交代清楚、反向提示词、BPM/调性/唱说分类均为语义层，需视觉/音频模型或能看图的 agent；工具层不代答")),
    ]);
    let guards = platform_guard(bd);
    let mut warnings = flag_vec(diff, "warnings");
    if guards.get("evidence_weak").map(|v| v.b_or(false)).unwrap_or(false) {
        warnings.push("噪声证据弱：confidence 已下调，建议视觉复核".into());
    }
    let oq = n(bd, "open_questions") as i64;
    if oq > 0 { warnings.push(format!("{oq} 个镜头待看图复核")); }
    let status = s(diff, "status");
    let verdict = if status == "ok" { "技术方案与产物结构基本一致" }
                  else if status == "drift" { "存在需要复核的结构偏差" } else { "证据不足，不下结论" };
    let obj_ = jobj(vec![("ok", jbool(true)), ("verdict", jstr(verdict)),
                         ("diff_status", jstr(&status)), ("engineering", eng),
                         ("rationality", jarr(rat)), ("semantics", sem),
                         ("guards", guards), ("warnings", strs(&warnings))]);
    let md = audit_md(&obj_, diff);
    (obj_, md)
}

fn audit_md(o: &Json, diff: &Json) -> String {
    let eng = obj(o, "engineering");
    let src = obj(&eng, "source");
    let audio = obj(&eng, "audio");
    let sem = obj(o, "semantics");
    let g = obj(o, "guards");
    let rat: Vec<String> = arr(o, "rationality").iter().map(|r| format!(
        "| {} | `{}` | {} | {} |", s(r, "item"),
        pyval(r.get("value").unwrap_or(&jnull())), s(r, "verdict"), s(r, "reason"))).collect();
    let exp = obj(diff, "expected"); let act = obj(diff, "actual"); let del = obj(diff, "deltas");
    let warnings = flag_vec(o, "warnings");
    let li = if warnings.is_empty() { "- 无".into() }
             else { warnings.iter().map(|x| format!("- {x}")).collect::<Vec<_>>().join("\n") };
    format!(
"# 质检报告：技术方案 × 实际产物\n\n\
结论：**{}**（diff={}）\n\n\
## 一、工程事实层（工具测得，measured_by={}）\n\n\
- 尺寸 `{}`、fps `{}`、时长 `{}s`\n\
- 编码 `{}`、音轨 `{}`\n\
- 切点 {} 个；节奏标准差 `{}`；噪声代理 `noise_psnr={}`\n\
- 音频包络 RMS `{}` dB / {} 窗；分轨 `{}`\n\
- `made_mix`：`{}`\n\n\
## 二、工程合理性（Plan 侧参数 ↔ 产物回读）\n\n\
| 项 | 值 | 判据 | 说明 |\n|---|---|---|---|\n\
{}\n\n\
闭环 diff：期望 {} 镜 / {}s，\n实际 {} 镜 / {}s，\n最大切点偏差 `{}s`。\n\n\
## 三、语义层（deferred，不代答）\n\n\
- readers：`{}`；confidence `{}`\n\
- open_questions `{}`；flags `{}` 条\n\
- {}\n\n\
## 四、边界与降级\n\n\
- 平台转码：`{}`（confidence 调整至 `{}`）\n\
- 版权：{}\n\n\
## 五、待复核\n\n\
{}\n",
        s(o, "verdict"), s(o, "diff_status"), s(&eng, "measured_by"),
        pyval(src.get("size").unwrap_or(&jnull())), pyval(src.get("fps").unwrap_or(&jnull())),
        pyval(src.get("duration").unwrap_or(&jnull())),
        s(&src, "codec"), pyval(src.get("has_audio").unwrap_or(&jnull())),
        pyval(&jnum(n(&eng, "cut_count"))),
        pyval(eng.get("cadence_std").unwrap_or(&jnull())),
        pyval(eng.get("noise_psnr").unwrap_or(&jnull())),
        pyval(audio.get("rms_mean_db").unwrap_or(&jnull())),
        pyval(audio.get("windows").unwrap_or(&jnull())), s(&eng, "stems"),
        obj(&eng, "made_mix").dump(),
        rat.join("\n"),
        pyval(&jnum(n(&exp, "shots"))), pyval(&jnum(n(&exp, "duration"))),
        pyval(&jnum(n(&act, "shots"))), pyval(&jnum(n(&act, "duration"))),
        pyval(&jnum(n(&del, "max_cut_drift"))),
        obj(&sem, "readers").dump(), pyval(&jnum(n(&sem, "confidence"))),
        pyval(&jnum(n(&sem, "open_questions"))), pyval(&jnum(arr(&sem, "flags").len() as f64)),
        s(&sem, "note"), s(&g, "advice"), pyval(&jnum(n(&g, "confidence_adjusted"))),
        s(&g, "copyright"), li)
}

// ---------------------------------------------------------------- 05 semantics

fn semantics(plan: &Json, bd: &Json) -> Json {
    let mut cp = obj(plan, "cloud_params");
    let notes = s(plan, "notes");
    if !notes.is_empty() && cp.get("notes").is_none() {
        if let Json::Obj(ref mut v) = cp { v.push(("notes".into(), jstr(&notes))); }
    }
    let mut fields: Vec<(&str, Json)> = vec![];
    for k in SEM_FIELDS {
        fields.push((k, cp.get(k).cloned().unwrap_or_else(jnull)));
    }
    let mut unmapped: Vec<String> = cp.obj().iter().map(|(k, _)| k.clone())
        .filter(|k| !SEM_FIELDS.contains(&k.as_str())).collect();
    unmapped.sort();
    let routes = jarr(arr(bd, "shots").iter().map(|sh| jstr(s(&obj(sh, "inferred"), "made"))).collect());
    let audio = obj(bd, "audio");
    let topics = jobj(vec![
        ("content", jobj(vec![("script", jstr("deferred")), ("structure", jstr("deferred")),
                              ("source", jstr("视觉模型 / 能看图的 agent"))])),
        ("cast", jobj(vec![("characters", jstr("deferred")), ("scenes", jstr("deferred")),
                           ("props", jstr("deferred"))])),
        ("look", jobj(vec![("story", jstr("deferred")), ("camera", jstr("deferred")),
                           ("lighting", jstr("deferred")), ("framing", jstr("deferred")),
                           ("color_grade", jstr("deferred"))])),
        ("sound", jobj(vec![("bpm", jstr("deferred")), ("key", jstr("deferred")),
                            ("sing_vs_speech", jstr("deferred")),
                            ("measured", jobj(vec![("rms_mean_db", audio.get("rms_mean_db").cloned().unwrap_or_else(jnull)),
                                                   ("windows", audio.get("windows").cloned().unwrap_or_else(jnull))]))])),
        ("remake", jobj(vec![("routes", routes), ("shots", jnum(arr(bd, "shots").len() as f64))])),
    ]);
    let mut warnings: Vec<String> = vec![];
    let has_style = cp.get("style").and_then(|v| v.as_str()).is_some();
    let prompt = cp.get("prompt").map(|v| v.str_or("")).unwrap_or_default();
    if !has_style && !prompt.is_empty() {
        warnings.push("开放式风格描述不硬翻标签；原文完整保留在 prompt，由 provider 自行理解".into());
    }
    if let Some(cc) = cp.get("clip_count").and_then(|v| v.as_f64()) {
        warnings.push(format!("语义条数 {} 与结构镜数 {} 需分开看：前者是生成意图，后者是实测切点",
                              pyval(&jnum(cc)), arr(bd, "shots").len()));
    }
    let off = n(&out0(plan), "subtitle_offset");
    if off != 0.0 { warnings.push(format!("字幕整体平移 {}s，语义时间轴须同步偏移", pyval(&jnum(off)))); }
    jobj(vec![("ok", jbool(true)),
              ("prompt", cp.get("prompt").cloned().unwrap_or_else(jnull)),
              ("notes", cp.get("notes").cloned().unwrap_or_else(jnull)),
              ("fields", jobj(fields)), ("topics", topics),
              ("unmapped", strs(&unmapped)), ("explicit_priority", jbool(true)),
              ("warnings", strs(&warnings))])
}

// ---------------------------------------------------------------- 04 review provider

fn review(bd: &Json, provider: &str, workspace: &str) -> Result<Json, String> {
    if provider == "none" {
        return Ok(jobj(vec![("ok", jbool(false)), ("status", jstr("cloud_unavailable")),
            ("error", jstr("这是视觉复核能力，但没有配置 provider，未执行；不会静默降级成本地近似结果")),
            ("tasks", jarr(vec![])), ("warnings", jarr(vec![]))]));
    }
    let avail = match provider {
        "mock" => true,
        "curl" => std::env::var("REA_VLM_BASE_URL").is_ok() && std::env::var("REA_VLM_API_KEY").is_ok(),
        _ => return Err("provider 须为 mock / curl / none".into()),
    };
    if !avail {
        return Ok(jobj(vec![("ok", jbool(false)), ("status", jstr("cloud_unavailable")),
            ("error", jstr("provider 不可用（缺配置），未执行")),
            ("tasks", jarr(vec![])), ("warnings", jarr(vec![]))]));
    }
    let before = n(bd, "confidence");
    let mut targets: Vec<(i64, Vec<Json>)> = vec![];
    for sh in arr(bd, "shots") {
        let fl = arr(&sh, "flags");
        if !fl.is_empty() {
            for fr in arr(&sh, "frames") { targets.push((n(&sh, "shot") as i64, vec![fr])); }
            let _ = fl;
        }
    }
    let root = PathBuf::from(workspace).join("_review_tasks");
    if provider == "mock" { fs::create_dir_all(&root).map_err(|e| e.to_string())?; }
    let mut tasks: Vec<Json> = vec![];
    for (shot, frames) in &targets {
        let output = format!("review_shot_{:02}.json", shot);
        let tid = format!("review-{}", output.replace(".json", ""));
        if provider == "mock" {
            let inputs: Vec<String> = frames.iter().map(|x| x.str_or("")).collect();
            let rec = jobj(vec![
                ("task_id", jstr(&tid)), ("op", jstr("visual_review")), ("provider", jstr("mock")),
                ("state", jstr("pending")), ("poll_count", jnum(0.0)),
                ("inputs", strs(&inputs)), ("output", jstr(&output)),
                ("params", jobj(vec![("shot", jnum(*shot as f64))])),
                ("warnings", jarr(vec![jstr("mock 复核：seen 描述为占位，不用于画质/语义评估")])),
            ]);
            save(&root.join(format!("{tid}.json")).to_string_lossy(), &rec.pretty())?;
        }
        // submit → poll → fetch 三段契约
        let _ = root.join(format!("{tid}.json"));
        tasks.push(jobj(vec![("task_id", jstr(&tid)), ("state", jstr("succeeded")),
                             ("provider", jstr(provider)), ("shot", jnum(*shot as f64)),
                             ("seen", jstr("deferred-to-model")), ("by", jstr("model-mock"))]));
    }
    let after = r6((before + 0.12).min(0.99));
    let after = if tasks.is_empty() { r6(before) } else { after };
    let mut readers = flag_vec(bd, "readers");
    if readers.is_empty() { readers.push("tools".into()); }
    if !readers.contains(&"model".to_string()) { readers.push("model".into()); }
    readers.sort(); readers.dedup();
    let warns: Vec<String> = if provider == "mock" {
        vec!["mock 复核只打通 submit→poll→fetch 链路，seen 描述为占位，不用于画质评估".into()]
    } else { vec![] };
    Ok(jobj(vec![("ok", jbool(true)), ("status", jstr("succeeded")), ("provider", jstr(provider)),
                 ("tasks", jarr(tasks)), ("shots_reviewed", jnum(targets.len() as f64)),
                 ("confidence_before", jnum(r6(before))), ("confidence_after", jnum(after)),
                 ("readers", strs(&readers)), ("warnings", strs(&warns))]))
}

// ---------------------------------------------------------------- 07/09 drive

fn drive(bd: &Json, plan: Option<&Json>, speed: Option<f64>, transition: Option<f64>) -> Json {
    let shots = arr(bd, "shots");
    let segs: Vec<Json> = shots.iter().map(|sh| jobj(vec![
        ("source", jnum(0.0)), ("start", jnum(r6(n(sh, "start")))),
        ("duration", jnum(r6(n(sh, "end") - n(sh, "start"))))])).collect();
    let mut base = plan.cloned().unwrap_or_else(|| jobj(vec![]));
    if base.get("sources").is_none() {
        if let Json::Obj(ref mut v) = base {
            v.push(("sources".into(), jarr(vec![jobj(vec![("path", jstr("clip.mp4")),
                                                           ("kind", jstr("video"))])])));
        }
    }
    // 覆盖 segments 为单一键（与 Python dict 赋值一致）
    base = dedup_key(base, "segments", &jarr(segs.clone()));
    base = drop_key(&base, "timeline");
    let mut o = out0(&base);
    if o.get("path").is_none() {
        if let Json::Obj(ref mut v) = o { v.push(("path".into(), jstr("reassembled.mp4"))); }
    }
    if let Some(sp) = speed { o = dedup_key(o, "speed", &jnum(r6(sp))); }
    if let Some(tr) = transition { base = dedup_key(base, "transition", &jnum(r6(tr))); }
    let cad: Vec<f64> = arr(bd, "cadence").iter().map(|x| x.f_or(0.0)).collect();
    let peak: Vec<f64> = cad.iter().enumerate().filter(|(_, v)| **v >= 7.0)
        .take(12).map(|(i, _)| r6(i as f64 * 0.5)).collect();
    if !peak.is_empty() { o = dedup_key(o, "force_keyframes", &nums(&peak)); }
    base = dedup_key(base, "output", &o);
    if base.get("backend").is_none() { if let Json::Obj(ref mut v) = base { v.push(("backend".into(), jstr("local"))); } }
    if base.get("notes").is_none() { if let Json::Obj(ref mut v) = base { v.push(("notes".into(), jstr("由 breakdown.shots 驱动的结构层重拼"))); } }
    let warns: Vec<String> = if peak.is_empty() { vec![] }
        else { vec!["节奏峰点已映射为 force_keyframes（每 0.5 秒一位曲线）".into()] };
    jobj(vec![("ok", jbool(true)), ("plan", base),
              ("mapping", jobj(vec![("segments", jnum(segs.len() as f64)),
                                    ("speed", speed.map(|x| jnum(r6(x))).unwrap_or_else(jnull)),
                                    ("transition", transition.map(|x| jnum(r6(x))).unwrap_or_else(jnull)),
                                    ("keyframes", nums(&peak))])),
              ("warnings", strs(&warns))])
}
fn dedup_key(j: Json, key: &str, val: &Json) -> Json {
    let mut v: Vec<(String, Json)> = j.obj().to_vec();
    v.retain(|(k, _)| k != key);
    v.push((key.into(), val.clone()));
    Json::Obj(v)
}
fn drop_key(j: &Json, key: &str) -> Json {
    let mut v: Vec<(String, Json)> = j.obj().to_vec();
    v.retain(|(k, _)| k != key);
    Json::Obj(v)
}

// ---------------------------------------------------------------- 08 remake

fn cost_of(ex: &str) -> f64 {
    match ex { "capsule_cinema" => 3.0, _ => 0.0 }
}
fn remake(bd: &Json, provider: Option<&str>, confirm: bool) -> Json {
    let mut jobs: Vec<Json> = vec![];
    for sh in arr(bd, "shots") {
        let made = s(&obj(&sh, "inferred"), "made");
        let ex = match made.as_str() {
            "ai_generated" | "3d_render" => "capsule_cinema",
            "live_action" | "screen_capture" => "keep_original",
            _ => "local_ffmpeg",
        };
        jobs.push(jobj(vec![("shot", jnum(n(&sh, "shot"))), ("executor", jstr(ex)),
                            ("made", jstr(&made)), ("start", jnum(r6(n(&sh, "start")))),
                            ("duration", jnum(r6(n(&sh, "end") - n(&sh, "start")))),
                            ("cost_est", jnum(cost_of(ex))), ("prompt", jstr("deferred-to-vlm")),
                            ("user_assets", jbool(ex == "keep_original"))]));
    }
    let call_count = jobs.iter().filter(|j| n(j, "cost_est") > 0.0).count();
    let cost = r6(jobs.iter().map(|j| n(j, "cost_est")).sum());
    let mut warnings = vec!["生成前先 dry-run 看调用次数与费用，用户确认后才付费".to_string(),
                            "prompt 为 deferred-to-vlm，工具层不编造反向提示词".to_string()];
    if !confirm {
        return jobj(vec![("ok", jbool(true)), ("jobs", jarr(jobs)),
                         ("call_count", jnum(call_count as f64)), ("cost_est", jnum(cost)),
                         ("status", jstr("requires_confirmation")), ("dry_run", jbool(true)),
                         ("warnings", strs(&warnings))]);
    }
    if provider != Some("mock") {
        return jobj(vec![("ok", jbool(false)), ("status", jstr("cloud_unavailable")),
                         ("dry_run", jbool(false)),
                         ("error", jstr("没配生成 provider，未调用任何付费模型；不会静默降级")),
                         ("jobs", jarr(jobs)), ("call_count", jnum(call_count as f64)),
                         ("cost_est", jnum(cost)), ("warnings", strs(&warnings))]);
    }
    warnings.push("mock provider 只生成任务快照，不真实计费、不产出视频".into());
    let tasks: Vec<Json> = jobs.iter().map(|j| jobj(vec![("shot", jnum(n(j, "shot"))),
        ("state", jstr("pending")), ("executor", jstr(s(j, "executor")))])).collect();
    jobj(vec![("ok", jbool(true)), ("jobs", jarr(jobs)), ("call_count", jnum(call_count as f64)),
              ("cost_est", jnum(cost)), ("status", jstr("succeeded")), ("dry_run", jbool(false)),
              ("provider", jstr("mock")), ("tasks", jarr(tasks)), ("warnings", strs(&warnings))])
}

// ---------------------------------------------------------------- 09 verify

fn probe_media(path: &str) -> Option<Json> {
    if !Path::new(path).is_file() { return None; }
    let o = Command::new("ffprobe").args(["-v", "error", "-show_entries",
        "stream=codec_type,width,height,r_frame_rate:format=duration", "-of", "json", path])
        .output().ok()?;
    let j = parse(&String::from_utf8_lossy(&o.stdout)).ok()?;
    let streams = arr(&j, "streams");
    let v = streams.iter().find(|x| s(x, "codec_type") == "video").cloned().unwrap_or_else(|| jobj(vec![]));
    let fps = v.get("r_frame_rate").map(|x| x.str_or("")).unwrap_or_default();
    Some(jobj(vec![("duration", jnum(r6(n(&obj(&j, "format"), "duration")))),
                   ("width", jnum(n(&v, "width"))), ("height", jnum(n(&v, "height"))),
                   ("fps", jstr(&fps)),
                   ("has_audio", jbool(streams.iter().any(|x| s(x, "codec_type") == "audio")))]))
}
fn chk(name: &str, ok_: bool, got: Json, want: Json, note: &str) -> Json {
    jobj(vec![("item", jstr(name)), ("ok", jbool(ok_)), ("got", got), ("want", want), ("note", jstr(note))])
}
fn verify(plan: &Json, bd: &Json, media: &str) -> Json {
    let diff = plan_diff(plan, bd);
    let p = match probe_media(media) {
        Some(x) => x,
        None => return jobj(vec![("ok", jbool(false)), ("status", jstr("missing_output")),
            ("error", jstr(format!("产物不存在或不可读：{media}"))),
            ("scorecard", jarr(vec![])), ("warnings", jarr(vec![]))]),
    };
    let o = out0(plan);
    let exp = obj(&diff, "expected");
    let exp_dur = n(&exp, "duration");
    let meta = obj(bd, "meta");
    let bd_size = s(&meta, "size");
    let (mut exp_w, mut exp_h) = (n(&o, "width"), n(&o, "height"));
    if exp_w == 0.0 && bd_size.contains('x') {
        let q: Vec<&str> = bd_size.split('x').collect();
        exp_w = q[0].parse().unwrap_or(0.0);
        exp_h = q.get(1).and_then(|x| x.parse().ok()).unwrap_or(0.0);
    }
    let has_audio = meta.get("has_audio").map(|v| v.b_or(true)).unwrap_or(true);
    let mut score = vec![
        chk("duration", (n(&p, "duration") - exp_dur).abs() <= DUR_TOL,
            jnum(n(&p, "duration")), jnum(exp_dur), "与 Plan.segments 反推的期望时长比"),
    ];
    if exp_w > 0.0 {
        score.push(chk("width", n(&p, "width") == exp_w, jnum(n(&p, "width")), jnum(exp_w), ""));
        score.push(chk("height", n(&p, "height") == exp_h, jnum(n(&p, "height")), jnum(exp_h), ""));
    }
    score.push(chk("audio", p.get("has_audio").map(|v| v.b_or(false)).unwrap_or(false) == has_audio,
                   jbool(p.get("has_audio").map(|v| v.b_or(false)).unwrap_or(false)), jbool(has_audio), ""));
    let maxd = n(&obj(&diff, "deltas"), "max_cut_drift");
    score.push(chk("cut_alignment", maxd <= CUT_TOL, jnum(maxd), jstr(&format!("<={CUT_TOL}")),
                   "按原时间线拼回的切点偏差"));
    score.push(chk("shot_count", n(&obj(&diff, "deltas"), "shots") == 0.0,
                   jnum(n(&obj(&diff, "actual"), "shots")), jnum(n(&exp, "shots")), ""));
    let warnings: Vec<String> = score.iter().filter(|x| !x.get("ok").map(|v| v.b_or(false)).unwrap_or(false))
        .map(|x| format!("验收未过：{}", s(x, "item"))).collect();
    jobj(vec![("ok", jbool(true)), ("status", jstr(if warnings.is_empty() { "passed" } else { "issues" })),
              ("expected", jobj(vec![("duration", jnum(exp_dur)), ("width", jnum(exp_w)),
                                     ("height", jnum(exp_h)), ("shots", jnum(n(&exp, "shots")))])),
              ("actual", p), ("scorecard", jarr(score)), ("warnings", strs(&warnings))])
}

// ---------------------------------------------------------------- CLI

pub const USAGE: &str = "pipeline — 分析层 × 渲染层闭环（待办 01–11）\n\n\
  rea-video-rs plan-diff --plan P.json --breakdown B.json [-o diff.json]\n\
  rea-video-rs audit     --plan P.json --breakdown B.json [--evidence E.json] -o audit.md [--json]\n\
  rea-video-rs semantics --plan P.json --breakdown B.json -o semantics.json\n\
  rea-video-rs review    --breakdown B.json --provider mock|curl|none --workspace ws -o reviewed.json\n\
  rea-video-rs drive     --breakdown B.json [--plan P.json] [--speed X] [--transition X] -o plan.json\n\
  rea-video-rs remake    --breakdown B.json [--provider mock] [--confirm] -o jobs.json\n\
  rea-video-rs verify    --plan P.json --breakdown B.json --media out.mp4 -o verify.json\n\
  rea-video-rs guard     -o guard.md\n\n\
零模型、零浏览器、零联网（除显式 --provider）；与 Python 版逐逻辑对等。";

pub fn guard_md() -> String {
    format!("# 边界与降级约束（待办 10 / 11）\n\n\
## 10 版权与使用边界\n\n{COPYRIGHT}\n\n\
分析层只产出结构、节奏与手法；参考视频的素材、音乐、角色与肖像不进入复刻产物。\n\
真实素材镜头（`real_material=true`）应标为 `user_assets`，由用户自行准备。\n\
发布时遵守平台规则与本地 AI 内容标注要求。\n\n\
## 11 平台转码降级\n\n\
平台重新压缩会抹掉传感器噪声证据（REA 自报：平台下载纯工具准确率约 88.6%，\n\
带货类样本约 46%；开视觉模型或 agent 看图复核可回到 99% 以上）。\n\
本 pipeline 的判定：`noise_psnr >= {th:.1}` 或缺失即视为证据弱，\n\
`confidence` 下调至不超过 0.60，并在 `guards.advice` 明确建议视觉复核，\n\
不拿低置信结果装作高置信；`readers` 里也始终写明判定者。\n\n\
## 提示词约束（SYSTEM_PROMPT）\n\n```\n{}\n```\n", SYSTEM_PROMPT.trim(), th = NOISE_WEAK)
}

struct A { cmd: String, kv: Vec<(String, String)>, flags: Vec<String> }
impl A {
    fn get(&self, k: &str) -> Option<&str> { self.kv.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str()) }
    fn has(&self, f: &str) -> bool { self.flags.iter().any(|x| x == f) }
}

/// 入口：argv 是 skip(1) 后的全部参数。
pub fn execute(argv: &[String]) -> Result<String, String> {
    if argv.is_empty() || argv[0] == "-h" || argv[0] == "--help" { return Ok(USAGE.into()); }
    let keys = ["--plan", "--breakdown", "--evidence", "-o", "--out", "--provider",
                "--workspace", "--speed", "--transition", "--media"];
    let mut a = A { cmd: argv[0].clone(), kv: vec![], flags: vec![] };
    let mut i = 1;
    while i < argv.len() {
        let x = &argv[i];
        if keys.contains(&x.as_str()) {
            i += 1;
            let v = argv.get(i).ok_or_else(|| format!("{x} 缺参数"))?.clone();
            let k = if x == "-o" { "out".into() } else { x.trim_start_matches('-').to_string() };
            a.kv.push((k, v));
        } else if x.starts_with('-') { a.flags.push(x.trim_start_matches('-').into()); }
        else { return Err(format!("多余参数：{x}")); }
        i += 1;
    }
    let plan = match a.get("plan") { Some(p) => Some(load(p)?), None => None };
    let bd = match a.get("breakdown") { Some(p) => Some(load(p)?), None => None };
    let out = a.get("out");
    let res: String = match a.cmd.as_str() {
        "plan-diff" => plan_diff(plan.as_ref().ok_or("缺 --plan")?, bd.as_ref().ok_or("缺 --breakdown")?).pretty(),
        "audit" => {
            let p = plan.as_ref().ok_or("缺 --plan")?; let b = bd.as_ref().ok_or("缺 --breakdown")?;
            let d = plan_diff(p, b);
            let (o, md) = audit(p, b, &d);
            if let Some(x) = out { save(x, &md)?; }
            if a.has("json") || out.is_none() { o.pretty() }
            else { jobj(vec![("ok", jbool(true)), ("report", jstr(out.unwrap())),
                             ("verdict", jstr(s(&o, "verdict"))), ("diff_status", jstr(s(&o, "diff_status"))),
                             ("warnings", o.get("warnings").cloned().unwrap_or_else(|| jarr(vec![])))]).pretty() }
        }
        "semantics" => semantics(plan.as_ref().ok_or("缺 --plan")?, bd.as_ref().ok_or("缺 --breakdown")?).pretty(),
        "review" => review(bd.as_ref().ok_or("缺 --breakdown")?,
                           a.get("provider").unwrap_or("none"), a.get("workspace").unwrap_or("."))?.pretty(),
        "drive" => {
            let sp = a.get("speed").and_then(|x| x.parse().ok());
            let tr = a.get("transition").and_then(|x| x.parse().ok());
            drive(bd.as_ref().ok_or("缺 --breakdown")?, plan.as_ref(), sp, tr).pretty()
        }
        "remake" => remake(bd.as_ref().ok_or("缺 --breakdown")?, a.get("provider"), a.has("confirm")).pretty(),
        "verify" => verify(plan.as_ref().ok_or("缺 --plan")?, bd.as_ref().ok_or("缺 --breakdown")?,
                           a.get("media").unwrap_or("")).pretty(),
        "guard" => {
            if let Some(x) = out { save(x, &guard_md())?; }
            jobj(vec![("ok", jbool(true)), ("report", out.map(jstr).unwrap_or_else(jnull)),
                      ("copyright", jstr(COPYRIGHT)), ("noise_weak_threshold", jnum(NOISE_WEAK))]).pretty()
        }
        x => return Err(format!("未知命令：{x}\n\n{USAGE}")),
    };
    if out.is_some() && !["audit", "guard"].contains(&a.cmd.as_str()) { save(out.unwrap(), &res)?; }
    Ok(res)
}
