//! 判定层（tools-only 启发式）+ VIDEO.md 拆片包生成 / 校验。
//! 严格分开「画面里看得到/工具测得」与「推断」，与 rea-video 的证据优先级一致：
//! 硬证据（AIGC 标识）压过「看起来像」，冲突标 flag 交 agent 看图复核。
use crate::json::*;
use crate::probe::{evidence, extract_frames};
use std::fs;
use std::path::{Path, PathBuf};

pub const GENERATOR: &str = "rea-video-rs";
pub const VERSION: &str = "0.1.0";

fn f(j: &Json, k: &str) -> f64 { j.get(k).map(|v| v.f_or(0.0)).unwrap_or(0.0) }
fn s(j: &Json, k: &str) -> String { j.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string() }

/// cadence 曲线的标准差，作为「画面变化强度」代理。
fn cadence_std(c: &Json) -> f64 {
    let v: Vec<f64> = c.arr().iter().map(|x| x.f_or(0.0)).collect();
    if v.is_empty() { return 0.0; }
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
}

/// 一镜的判定。返回 (made, p, runner_up, evidence[], flags[])
fn decide(aigc: &Json, noise: Option<f64>, cstd: f64) -> (String, f64, String, Vec<String>, Vec<String>) {
    let hard: Vec<String> = aigc.arr().iter().filter_map(|x| x.as_str().map(|v| v.to_string())).collect();
    let ai_tag = hard.iter().any(|t| {
        let l = t.to_lowercase();
        l.contains("aigc=true") || l.contains("aigc=1") || l.contains("ai_generated=true")
            || l.contains("ai_generated=1")
    });
    let mut ev: Vec<String> = vec![];
    let mut flags: Vec<String> = vec![];
    if !hard.is_empty() { ev.push(format!("metadata_tags={}", hard.join(","))); }
    if let Some(n) = noise { ev.push(format!("noise_psnr={n:.2}")); }
    ev.push(format!("cadence_std={cstd:.2}"));

    // 噪声证据方向：PSNR 低 → 去噪改动大 → 传感器噪声明显 → 更像实拍
    let noisy = noise.map(|n| n < 38.0);
    let flat = cstd < 1.0;

    if ai_tag {
        if noisy == Some(true) { flags.push("AIGC 标识与噪声证据冲突，需看图复核".into()); }
        return ("ai_generated".into(), 0.90, "live_action".into(), ev, flags);
    }
    match (noisy, flat) {
        (Some(true), false) => ("live_action".into(), 0.78, "ai_generated".into(), ev, flags),
        (Some(true), true) => {
            flags.push("噪声证据指向实拍，但画面几乎不变，需确认是否静态机位/代码动效".into());
            ("live_action".into(), 0.62, "code_render".into(), ev, flags)
        }
        (Some(false), true) => ("code_render".into(), 0.66, "ai_generated".into(), ev, flags),
        (Some(false), false) => ("ai_generated".into(), 0.60, "code_render".into(), ev, flags),
        (None, _) => {
            flags.push("缺少噪声证据（平台转码可能已抹掉），工具层不下强结论".into());
            ("unknown".into(), 0.40, "live_action".into(), ev, flags)
        }
    }
}

/// 从 evidence 契约生成 breakdown.json 的结构化数据。
pub fn breakdown(ev: &Json) -> Json {
    let src = ev.get("source").cloned().unwrap_or_else(|| jobj(vec![]));
    let dur = f(&src, "duration");
    let cuts: Vec<f64> = ev.get("cuts").map(|v| v.arr()).unwrap_or(&[])
        .iter().map(|x| x.f_or(0.0)).collect();
    let cad = ev.get("cadence").cloned().unwrap_or_else(|| jarr(vec![]));
    let cstd = cadence_std(&cad);
    let aigc = src.get("aigc_tags").cloned().unwrap_or_else(|| jarr(vec![]));
    let noise = ev.get("noise_psnr").and_then(|v| v.as_f64());

    let mut bounds: Vec<f64> = cuts.clone();
    if bounds.is_empty() { bounds.push(0.0); }
    bounds.push(dur);
    let mut shots: Vec<Json> = vec![];
    for i in 0..bounds.len().saturating_sub(1) {
        let st = bounds[i];
        let en = (bounds[i + 1]).max(st);
        let (made, p, runner, evs, flags) = decide(&aigc, noise, cstd);
        let n = (i + 1) as i64;
        let frame = format!("frames/{:02}.jpg", n);
        shots.push(jobj(vec![
            ("shot", jnum(n as f64)), ("start", jnum(st)), ("end", jnum(en)),
            ("duration", jnum(en - st)),
            ("inferred", jobj(vec![
                ("made", jstr(&made)), ("p", jnum(p)), ("runner_up", jstr(&runner)),
                ("by", jstr("tools")), ("real_material", jbool(made == "live_action")),
            ])),
            ("evidence", jarr(evs.into_iter().map(jstr).collect())),
            ("flags", jarr(flags.into_iter().map(jstr).collect())),
            ("keyframes", jarr(vec![jobj(vec![("t", jnum(st)), ("kind", jstr("first_frame"))])])),
            ("frames", jarr(vec![jstr(&frame)])),
        ]));
    }
    // made_mix 按时长占比
    let mut mix: Vec<(String, f64)> = vec![];
    for sh in &shots {
        let m = sh.get("inferred").map(|v| s(v, "made")).unwrap_or_default();
        let d = f(sh, "duration");
        if let Some(x) = mix.iter_mut().find(|(k, _)| *k == m) { x.1 += d; }
        else { mix.push((m, d)); }
    }
    let total: f64 = mix.iter().map(|(_, v)| *v).sum();
    let mix_j = jobj(mix.iter().map(|(k, v)| (k.as_str(), jnum(if total > 0.0 { v / total } else { 0.0 }))).collect());
    let conf = shots.iter().map(|s| s.get("inferred").map(|v| f(v, "p")).unwrap_or(0.0))
        .sum::<f64>() / shots.len().max(1) as f64;
    let oq = shots.iter().filter(|s| s.get("flags").map(|v| !v.arr().is_empty()).unwrap_or(false)).count();
    jobj(vec![
        ("meta", src), ("shots", jarr(shots)), ("made_mix", mix_j),
        ("confidence", jnum((conf * 100.0).round() / 100.0)),
        ("open_questions", jnum(oq as f64)),
        ("readers", jarr(vec![jstr("tools")])),
        ("cadence", cad), ("cadence_std", jnum((cstd * 100.0).round() / 100.0)),
        ("noise_psnr", noise.map(jnum).unwrap_or_else(jnull)),
        ("audio", ev.get("audio").cloned().unwrap_or_else(|| jobj(vec![]))),
        ("stems", jstr("unavailable")),
        ("generator", jobj(vec![("name", jstr(GENERATOR)), ("version", jstr(VERSION))])),
        ("lang", jstr("zh")),
    ])
}

// ---------------------------------------------------------------- VIDEO.md 包

/// 规范给的免 tokenizer 估算：ASCII÷4 + 其它字符×0.75。
pub fn tokens(body: &str) -> i64 {
    let mut v: f64 = 0.0;
    for ch in body.chars() { v += if ch.is_ascii() { 0.25 } else { 0.75 }; }
    (v.ceil() as i64).max(1)
}

fn fm(lines: Vec<(&str, String)>) -> String {
    let mut s = String::from("---\nvideomd: 1\n");
    for (k, v) in lines { s.push_str(&format!("{k}: {v}\n")); }
    s.push_str("---\n");
    s
}

fn write_md(p: &Path, front: String, body: &str) -> Result<(), String> {
    fs::write(p, format!("{front}\n{body}")).map_err(|e| format!("写 {} 失败：{e}", p.display()))
}

/// 从 breakdown.json 渲染完整 VIDEO.md 包（可重复生成，幂等）。
pub fn render_package(bd: &Json, out: &Path) -> Result<Vec<String>, String> {
    fs::create_dir_all(out.join("video/shots")).map_err(|e| e.to_string())?;
    fs::create_dir_all(out.join("frames")).map_err(|e| e.to_string())?;
    let shots: Vec<Json> = bd.get("shots").map(|v| v.arr().to_vec()).unwrap_or_default();
    let n = shots.len();
    let meta = bd.get("meta").cloned().unwrap_or_else(|| jobj(vec![]));
    let name = s(&meta, "file").trim_end_matches(".mp4").trim_end_matches(".mov").to_string();
    let dur = f(&meta, "duration");
    let mut written: Vec<String> = vec![];
    let mut map_lines: Vec<(String, i64, String)> = vec![];

    // ---- L2 时间线
    let mut tl = String::new();
    for sh in &shots {
        let id = f(sh, "shot") as i64;
        let st = f(sh, "start"); let en = f(sh, "end");
        let inf = sh.get("inferred").cloned().unwrap_or_else(|| jobj(vec![]));
        let made = s(&inf, "made");
        let flag = sh.get("flags").map(|v| v.arr()).unwrap_or(&[]);
        tl.push_str(&format!("#S{:02} {:.2}-{:.2} | story 镜头 {:02} | seen 抽帧见 frames/{:02}.jpg | made~ {} | material~ {} | remake {} | flag {}\n",
            id, st, en, id, id, made,
            if made == "live_action" { "real" } else { "generated" },
            remake_route(&made),
            if flag.is_empty() { "-" } else { "需复核" }));
    }
    let tl_path = out.join("video/timeline.md");
    let tl_fm = fm(vec![("part", "timeline".into()), ("tokens", tokens(&tl).to_string()),
                        ("shots", n.to_string())]);
    let tl_body = format!("每镜一行；键名带 `~` 的是工具推断，不带的是画面里看得到或测得的。\n\n```videomd-timeline\n{tl}```\n");
    write_md(&tl_path, tl_fm, &tl_body)?;
    written.push(tl_path.display().to_string());
    map_lines.push(("video/timeline.md".into(), tokens(&tl_body), "Timeline: 一行一镜 · 哪镜做什么、哪些要复核".into()));

    // ---- L2 主题文件
    let topics: Vec<(&str, String, &str)> = vec![
        ("sound", sound_body(bd), "Sound · 人声/音乐/音效与节拍（工具层只测包络）"),
        ("x-rhythm", rhythm_body(bd), "节奏与画面变化曲线 · 每 0.5 秒一位数字"),
        ("remake", remake_body(bd), "复刻路线 · 哪些要拍、哪些要生成、哪些要代码"),
    ];
    for (part, body, about) in topics {
        let p = out.join(format!("video/{part}.md"));
        let front = fm(vec![("part", part.into()), ("tokens", tokens(&body).to_string())]);
        write_md(&p, front, &body)?;
        written.push(p.display().to_string());
        map_lines.push((format!("video/{part}.md"), tokens(&body), about.to_string()));
    }

    // ---- L3 每镜一个文件
    let mut shot_tk: Vec<i64> = vec![];
    for sh in &shots {
        let id = f(sh, "shot") as i64;
        let st = f(sh, "start"); let en = f(sh, "end");
        let inf = sh.get("inferred").cloned().unwrap_or_else(|| jobj(vec![]));
        let ev: Vec<String> = sh.get("evidence").map(|v| v.arr()).unwrap_or(&[])
            .iter().map(|x| x.str_or("")).collect();
        let flags: Vec<String> = sh.get("flags").map(|v| v.arr()).unwrap_or(&[])
            .iter().map(|x| x.str_or("")).collect();
        let mut body = String::new();
        body.push_str("## 看得到的 / 测得的\n\n");
        body.push_str(&format!("- 时间 {:.2}–{:.2}s（{:.2}s）\n- 首帧 `frames/{:02}.jpg`\n", st, en, en - st, id));
        body.push_str("\n## 推断和依据\n\n");
        body.push_str(&format!("- `made~` {}（p={:.2}，次选 {}，由 tools 判定）\n",
            s(&inf, "made"), f(&inf, "p"), s(&inf, "runner_up")));
        for e in &ev { body.push_str(&format!("- 证据：{e}\n")); }
        if !flags.is_empty() { for x in &flags { body.push_str(&format!("- ⚠ {x}\n")); } }
        body.push_str("\n## 复刻\n\n");
        body.push_str(&format!("- {}\n", remake_route(&s(&inf, "made"))));
        body.push_str("- 反向提示词需要视觉模型（Gemini / 豆包）或能看图的 agent；工具层不编造画面描述。\n");
        let p = out.join(format!("video/shots/{:02}.md", id));
        let front = fm(vec![("part", "shot".into()), ("tokens", tokens(&body).to_string()),
                            ("shot", id.to_string()), ("start", format!("{st:.2}")),
                            ("end", format!("{en:.2}")), ("duration", format!("{:.2}", en - st))]);
        write_md(&p, front, &body)?;
        written.push(p.display().to_string());
        shot_tk.push(tokens(&body));
    }
    let avg = if shot_tk.is_empty() { 0 } else { shot_tk.iter().sum::<i64>() / shot_tk.len() as i64 };
    map_lines.push(("video/shots/*.md".into(), avg, "每镜详情，每文件 token 见 front matter · 核实某一镜才打开".into()));
    map_lines.push(("breakdown.json".into(), tokens(&bd.dump()), "完整原始数据 · 给程序读".into()));
    fs::write(out.join("breakdown.json"), bd.pretty()).map_err(|e| e.to_string())?;
    written.push(out.join("breakdown.json").display().to_string());
    map_lines.push(("frames/".into(), -1, "抽帧 · 人工看图复核".into()));

    // ---- L0 card + L1 overview/map
    let mix = bd.get("made_mix").cloned().unwrap_or_else(|| jobj(vec![]));
    let mix_s = format!("{{{}}}", mix.obj().iter()
        .map(|(k, v)| format!("{k}: {:.2}", v.f_or(0.0))).collect::<Vec<_>>().join(", "));
    let card = fm(vec![
        ("name", jstr(&name).dump()),
        ("description", format!(">-\n  {:.1} 秒、{} 个镜头的工具层拆解；制作方式判定来自可测证据，未接视觉模型。", dur, n)),
        ("source", format!("{{file: {}, duration: {:.2}, size: {}, fps: {:.2}, aspect: '{}', sha256: {}}}",
            s(&meta, "file"), dur, s(&meta, "size"), f(&meta, "fps"), s(&meta, "aspect"), s(&meta, "sha256"))),
        ("shots", n.to_string()), ("lang", "zh".into()),
        ("made_mix", mix_s), ("confidence", format!("{:.2}", f(bd, "confidence"))),
        ("readers", "[tools]".into()), ("open_questions", (f(bd, "open_questions") as i64).to_string()),
        ("generator", format!("{{name: {}, version: {}}}", GENERATOR, VERSION)),
    ]);
    let mut map = String::from("```videomd-map\n");
    for (p, t, a) in &map_lines {
        map.push_str(&format!("{} | {} | {}\n", p, if *t < 0 { "-".into() } else { t.to_string() }, a));
    }
    map.push_str("```\n");
    let body = format!(
        "## 结论\n\n工具层拆出 **{} 个镜头**，按时长的制作方式占比见卡片 `made_mix`。\
         噪声证据代理 `noise_psnr={}`，画面变化曲线标准差 {:.2}。\
         AIGC 标识等硬证据优先于「看起来像」；证据冲突的镜头已在时间线标 `flag`。\n\n\
         ## 开放问题\n\n{} 个镜头需要看图复核。工具层不接视觉模型，\
         不编造画面描述、反向提示词、BPM/调性与唱说分类。\n\n\
         ## 地图\n\n{}\n\
         从 L0 卡片读起，只在问题需要时打开下一层；`video/shots/*.md` 核实单镜才读。\n",
        n, bd.get("noise_psnr").and_then(|v| v.as_f64()).map(|x| format!("{x:.2}"))
             .unwrap_or_else(|| "n/a".into()),
        f(bd, "cadence_std"), f(bd, "open_questions") as i64, map);
    let p = out.join("VIDEO.md");
    write_md(&p, card, &body)?;
    written.insert(0, p.display().to_string());
    Ok(written)
}

fn remake_route(made: &str) -> &'static str {
    match made {
        "live_action" => "按拍摄方案实拍（机位/景别/布光清单需视觉模型补齐）",
        "ai_generated" => "用视频模型生成（反向提示词需视觉模型；按目标模型分批）",
        "code_render" => "写成 Remotion 工程重建文字/布局/动效",
        "3d_render" => "3D 渲染或视频模型二选一",
        "screen_capture" => "自己录屏准备真实素材",
        _ => "证据不足，先由 agent 看图复核再定路线",
    }
}

fn sound_body(bd: &Json) -> String {
    let a = bd.get("audio").cloned().unwrap_or_else(|| jobj(vec![]));
    format!("## 声音（工具层）\n\n- RMS 均值 {:.2} dB，采样窗口 {} 个\n\
             - 人声 / 音乐 / 音效分离：{}\n\
             - BPM、调性、唱 vs 说、曲库来源：需音频或视觉模型，工具层不判定\n",
        f(&a, "rms_mean_db"), f(&a, "windows") as i64, s(bd, "stems"))
}
fn rhythm_body(bd: &Json) -> String {
    let c: Vec<i64> = bd.get("cadence").map(|v| v.arr()).unwrap_or(&[])
        .iter().map(|x| x.i_or(0)).collect();
    let line: String = c.iter().map(|x| x.to_string()).collect();
    let cuts: Vec<String> = bd.get("shots").map(|v| v.arr()).unwrap_or(&[])
        .iter().map(|s| format!("{:.2}", f(s, "start"))).collect();
    format!("## 节奏\n\n每 0.5 秒一位数字（0=画面几乎不变，9=变化最大）：\n\n```\n{}\n```\n\n\
             标准差 {:.2}；切点：{}。\n", line, f(bd, "cadence_std"), cuts.join(" "))
}
fn remake_body(bd: &Json) -> String {
    let mut b = String::from("## 复刻路线\n\n| 镜 | 制作方式（推断） | 路线 |\n|---|---|---|\n");
    for sh in bd.get("shots").map(|v| v.arr()).unwrap_or(&[]) {
        let inf = sh.get("inferred").cloned().unwrap_or_else(|| jobj(vec![]));
        b.push_str(&format!("| {:02} | {} | {} |\n", f(sh, "shot") as i64,
            s(&inf, "made"), remake_route(&s(&inf, "made"))));
    }
    b.push_str("\n生成类任务走 `CloudProvider`（先 dry-run 看调用次数/费用，确认后才付费）；\
                 工具层不生成视频。\n");
    b
}

// ---------------------------------------------------------------- 校验（规范 conformance 子集）

/// 按 VIDEO.md 规范的主要不变量校验；返回问题列表，空即通过。
pub fn check_package(out: &Path) -> Vec<String> {
    let mut issues: Vec<String> = vec![];
    let root = out.join("VIDEO.md");
    if !root.is_file() { return vec!["缺少 VIDEO.md（L0 卡片 + L1 地图）".into()]; }
    let text = fs::read_to_string(&root).unwrap_or_default();
    if !text.starts_with("---\nvideomd: 1\n") { issues.push("VIDEO.md front matter 缺 videomd: 1".into()); }
    let n_card = text.lines().find(|l| l.starts_with("shots: "))
        .and_then(|l| l[7..].trim().parse::<usize>().ok()).unwrap_or(0);
    let map: Vec<String> = text.split("```videomd-map\n").nth(1)
        .and_then(|s| s.split("```").next())
        .map(|s| s.lines().filter(|l| l.contains(" | ")).map(|l| l.to_string()).collect())
        .unwrap_or_default();
    if map.is_empty() { issues.push("缺 videomd-map 块或块内无条目".into()); }
    let mut covered: Vec<String> = vec![];
    for line in &map {
        let parts: Vec<&str> = line.splitn(3, " | ").collect();
        if parts.len() != 3 { issues.push(format!("地图行格式错：{line}")); continue; }
        let p = parts[0].trim();
        if p.starts_with('/') || p.contains("..") { issues.push(format!("地图路径非相对：{p}")); }
        if parts[1] != "-" && parts[1].parse::<i64>().is_err() {
            issues.push(format!("地图 token 非整数或 -：{line}"));
        }
        covered.push(p.to_string());
        if !p.contains('*') && !p.contains('?') && !p.contains('[') && !out.join(p).exists() {
            issues.push(format!("地图路径不存在：{p}"));
        }
    }
    // video/ 下每个 .md 与每个分片时间线都要被地图覆盖
    if let Ok(rd) = fs::read_dir(out.join("video")) {
        for e in rd.flatten() {
            let p = e.path();
            let rel = format!("video/{}", p.file_name().unwrap_or_default().to_string_lossy());
            if p.extension().and_then(|x| x.to_str()) == Some("md") {
                if !covered.iter().any(|c| c == &rel || c.contains('*')) {
                    issues.push(format!("地图未覆盖 {rel}"));
                }
                let t = fs::read_to_string(&p).unwrap_or_default();
                if !t.starts_with("---\nvideomd: 1\n") { issues.push(format!("{rel} 缺 videomd: 1")); }
                if !t.contains("part: ") { issues.push(format!("{rel} 缺 part")); }
                if !t.contains("tokens: ") { issues.push(format!("{rel} 缺 tokens")); }
            }
        }
    }
    // 时间线：行数 == card.shots，编号递增，end >= start，与 shot 文件一致
    let tl = fs::read_to_string(out.join("video/timeline.md")).unwrap_or_default();
    let block = tl.split("```videomd-timeline\n").nth(1).and_then(|s| s.split("```").next()).unwrap_or("");
    let lines: Vec<&str> = block.lines().filter(|l| l.starts_with("#S")).collect();
    if lines.len() != n_card { issues.push(format!("时间线 {} 行 ≠ 卡片 shots {}", lines.len(), n_card)); }
    let mut prev = 0usize;
    for (i, l) in lines.iter().enumerate() {
        let head = l.split(" | ").next().unwrap_or("");
        let num = head.trim_start_matches("#S").split_whitespace().next()
            .and_then(|x| x.parse::<usize>().ok()).unwrap_or(0);
        if num <= prev { issues.push(format!("镜号未严格递增：{head}")); }
        prev = num;
        let range = head.split_whitespace().nth(1).unwrap_or("");
        if let Some((a, b)) = range.split_once('-') {
            let (st, en) = (a.parse::<f64>().unwrap_or(0.0), b.parse::<f64>().unwrap_or(0.0));
            if en < st { issues.push(format!("镜 {} 结束早于开始：{range}", i + 1)); }
            let sf = out.join(format!("video/shots/{:02}.md", num));
            if !sf.is_file() { issues.push(format!("镜 {} 缺 shot 文件", num)); }
            else {
                let t = fs::read_to_string(&sf).unwrap_or_default();
                let fs_ = t.lines().find(|x| x.starts_with("start: ")).and_then(|x| x[7..].parse::<f64>().ok());
                let fe = t.lines().find(|x| x.starts_with("end: ")).and_then(|x| x[5..].parse::<f64>().ok());
                if let (Some(a2), Some(b2)) = (fs_, fe) {
                    if (a2 - st).abs() > 0.06 || (b2 - en).abs() > 0.06 {
                        issues.push(format!("镜 {} 的 shot 文件与时间线时间不一致", num));
                    }
                }
                for fr in t.split('`').filter(|x| x.starts_with("frames/")) {
                    if !out.join(fr).exists() { issues.push(format!("镜 {} 引用了不存在的帧 {fr}", num)); }
                }
            }
        }
    }
    // 每个 shot 文件都要有时间线行
    if let Ok(rd) = fs::read_dir(out.join("video/shots")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("md") { continue; }
            let num = p.file_stem().and_then(|x| x.to_str()).and_then(|x| x.parse::<usize>().ok()).unwrap_or(0);
            if !lines.iter().any(|l| l.trim_start_matches("#S").starts_with(&format!("{:02}", num))) {
                issues.push(format!("shot {:02}.md 没有时间线行", num));
            }
        }
    }
    issues
}

/// 一步到位：evidence → breakdown → 包 → 校验
pub fn decompose(input: &Path, out: &Path, threshold: f64) -> Result<(Json, Vec<String>), String> {
    let ev = evidence(input, threshold)?;
    let bd = breakdown(&ev);
    let files = render_package(&bd, out)?;
    extract_frames(input, &bd, out);   // L4 抽帧，check 会核对每个引用存在
    let issues = check_package(out);
    if !issues.is_empty() { return Err(format!("生成的包未通过校验：{}", issues.join("；"))); }
    Ok((bd, files))
}

/// 给 CLI 用的包路径工具
pub fn pkg_of(p: &Path) -> PathBuf { p.to_path_buf() }
