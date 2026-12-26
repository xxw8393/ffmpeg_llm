//! 统一门面：一句话进，产物出；不会就说不会。
use crate::compiler::{compile_plan, CompileResult};
use crate::json::*;
use crate::llm::{Planner, planner_from_env, RulePlanner};
use crate::runner::*;
use crate::schema::*;
use crate::tasks::{TaskRunner, TaskRecord, CloudProvider, MockCloudProvider,
                   task_inputs, task_output};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MEDIA_EXT: &[&str] = &[
    ".mp3", ".wav", ".m4a", ".flac", ".aac", ".ogg", ".opus", ".wma",
    ".png", ".jpg", ".jpeg", ".webp", ".bmp", ".gif",
    ".mp4", ".mov", ".mkv", ".webm", ".avi", ".flv", ".m4v", ".ts",
    ".srt", ".ass", ".vtt", ".txt", ".m3u8",
];
const NO_VERIFY_EXT: &[&str] = &[".m3u8", ".png", ".jpg", ".jpeg", ".gif", ".ts"];

#[derive(Clone, Debug, Default)]
pub struct ChatResult {
    pub ok: bool, pub status: String,
    pub backend: String,               // ""/local | cloud
    pub task: Option<Json>,            // 云端任务快照
    pub plan: Option<Plan>,
    pub argv: Vec<String>, pub command: String, pub commands: Vec<String>,
    pub output_path: String, pub outputs: Vec<String>, pub notes: String,
    pub warnings: Vec<String>, pub unsupported: Vec<String>, pub recognized: Vec<String>,
    pub keyframes: Vec<f64>, pub validation: Vec<Verification>,
    pub stderr_tail: String, pub error: String,
}
impl ChatResult {
    pub fn summary(&self) -> String {
        if self.status == "unsupported" {
            return format!("⛔ 明确不支持：{}\n   这些需求建议交给 MLT / Remotion / 专业 NLE 或专门服务；本 Client 不会生成看似成功的产物。",
                self.unsupported.join("、"));
        }
        if self.status == "unrecognized" {
            return format!("⚠ 没识别到具体编辑意图，未执行。\n   {}",
                if self.error.is_empty() { "请换更明确的说法，或用 --llm 接真实模型。".into() }
                else { self.error.clone() });
        }
        if self.status == "cloud_unavailable" {
            return format!("⛔ 这是云端专属能力，但没有配置云端 provider，未执行。\n   {}\n   \
                本 Client 不会静默降级成本地近似结果；请注入 CloudProvider，或改用本机 FFmpeg 能做的说法。",
                self.error);
        }
        if !self.ok { return format!("❌ {}", self.error); }
        if self.backend == "cloud" && self.task.is_some() {
            let t = self.task.as_ref().unwrap();
            return format!("☁ 云端任务 {}（{}，轮询 {} 次）\n   产物：{}",
                t.get("state").map(|v| v.str_or("")).unwrap_or_default(),
                t.get("task_id").map(|v| v.str_or("")).unwrap_or_default(),
                t.get("poll_count").map(|v| v.i_or(0)).unwrap_or(0),
                if self.outputs.is_empty() { "无".into() } else { self.outputs.join("、") })
                + &if !self.recognized.is_empty() {
                    format!("\n   识别能力：{}", self.recognized.join("、")) } else { String::new() }
                + &if !self.warnings.is_empty() {
                    format!("\n   ⚠ {}", self.warnings[..self.warnings.len().min(4)].join("；")) }
                  else { String::new() };
        }
        let mut s = if self.outputs.is_empty() {
            "✅ 已生成命令（dry-run，未执行）".to_string()
        } else { format!("✅ 产物：{}", self.outputs.join("、")) };
        if !self.keyframes.is_empty() {
            let k: Vec<String> = self.keyframes.iter().take(12).map(|x| format!("{x}")).collect();
            let more = if self.keyframes.len() > 12 { format!(" ...（共 {} 个）", self.keyframes.len()) }
                else { String::new() };
            s.push_str(&format!("\n   实测关键帧时间点：[{}]{more}", k.join(", ")));
        }
        if !self.validation.is_empty() {
            let bad = self.validation.iter().filter(|v| !v.issues.is_empty()).count();
            s.push_str(&format!("\n   产物校验：{} 个{}", self.validation.len(),
                if bad > 0 { format!("，{bad} 个有偏差") } else { "，全部符合预期".into() }));
        }
        if !self.recognized.is_empty() {
            s.push_str(&format!("\n   识别能力：{}", self.recognized.join("、")));
        }
        if !self.notes.is_empty() { s.push_str(&format!("\n   {}", self.notes)); }
        if !self.warnings.is_empty() {
            s.push_str(&format!("\n   ⚠ {}", self.warnings[..self.warnings.len().min(6)].join("；")));
        }
        s
    }
    pub fn to_json(&self) -> Json { jobj(vec![
        ("ok", jbool(self.ok)), ("status", jstr(&self.status)),
        ("backend", jstr(if self.backend.is_empty() { "local" } else { &self.backend })),
        ("task", self.task.clone().unwrap_or(jnull())),
        ("command", jstr(&self.command)),
        ("commands", jarr(self.commands.iter().map(|x| jstr(x.clone())).collect())),
        ("output_path", jstr(&self.output_path)), ("outputs", strings(&self.outputs)),
        ("notes", jstr(&self.notes)), ("warnings", strings(&self.warnings)),
        ("unsupported", strings(&self.unsupported)), ("recognized", strings(&self.recognized)),
        ("keyframes", nums(&self.keyframes)),
        ("validation", jarr(self.validation.iter().map(|v| v.to_json()).collect())),
        ("error", jstr(&self.error)),
        ("plan", self.plan.as_ref().map(|p| p.to_json()).unwrap_or(jnull())),
    ]) }
}

#[derive(Clone, Debug, Default)]
pub struct ExecuteResult {
    pub ok: bool, pub argv: Vec<String>, pub commands: Vec<Vec<String>>,
    pub output_path: String, pub outputs: Vec<String>, pub expected: Expected,
    pub warnings: Vec<String>, pub stderr_tail: String, pub error: String,
    pub commands_run: usize,
}

pub struct FFmpegClient {
    pub workspace: PathBuf,
    planner: Box<dyn Planner>,
    registered: Vec<String>,
    task_runner: Option<TaskRunner>,
}
impl FFmpegClient {
    pub fn new(workspace: impl AsRef<Path>, planner: Option<Box<dyn Planner>>) -> Self {
        let ws = workspace.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&ws);
        FFmpegClient { workspace: ws, planner: planner.unwrap_or_else(planner_from_env),
            registered: vec![], task_runner: None }
    }
    pub fn offline(workspace: impl AsRef<Path>) -> Self {
        FFmpegClient::new(workspace, Some(Box::new(RulePlanner)))
    }

    /// 注入可插拔云端后端；不注入就保持纯本地、零依赖、零网络。
    pub fn with_cloud(workspace: impl AsRef<Path>, planner: Option<Box<dyn Planner>>,
                      provider: Box<dyn CloudProvider>, poll_interval: f64,
                      timeout_s: f64) -> Self {
        let mut c = FFmpegClient::new(workspace, planner);
        c.task_runner = Some(TaskRunner::new(provider, poll_interval, timeout_s));
        c
    }

    /// 带本地链路桩的 Client：不联网、不要 Key，跑通 submit→poll→fetch。
    /// **产物是本机近似转码，不是真实云端 AI 结果**，仅用于架构验证与 demo。
    pub fn mock_cloud(workspace: impl AsRef<Path>, delay: f64) -> Self {
        let ws = workspace.as_ref().to_path_buf();
        let _ = std::fs::create_dir_all(&ws);
        let provider = Box::new(MockCloudProvider::new(ws.clone(), delay));
        FFmpegClient::with_cloud(ws, Some(Box::new(RulePlanner)), provider, 0.1, 900.0)
    }

    pub fn cloud_capabilities(&self) -> Json { cloud_capability_list() }

    pub fn add_media(&mut self, src: impl AsRef<Path>, name: Option<&str>) -> Result<MediaInfo, String> {
        let src = src.as_ref();
        if !src.is_file() { return Err(format!("素材不存在：{}", src.display())); }
        let dst_name = name.unwrap_or_else(|| src.file_name().and_then(|x| x.to_str()).unwrap_or("media"));
        let dst = self.workspace.join(Path::new(dst_name).file_name().unwrap());
        if src != dst {
            std::fs::copy(src, &dst).map_err(|e| format!("复制素材失败：{e}"))?;
        }
        let n = dst.file_name().unwrap().to_string_lossy().to_string();
        if !self.registered.contains(&n) { self.registered.push(n); }
        Ok(probe(&dst))
    }

    pub fn discover(&self) -> Vec<Json> {
        let names: Vec<String> = if !self.registered.is_empty() { self.registered.clone() }
        else {
            std::fs::read_dir(&self.workspace).map(|rd| {
                let mut v: Vec<String> = rd.filter_map(|e| e.ok())
                    .filter(|e| e.path().is_file())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| !n.starts_with('_')
                        && MEDIA_EXT.iter().any(|x| n.to_lowercase().ends_with(x)))
                    .collect();
                v.sort(); v
            }).unwrap_or_default()
        };
        names.iter().filter_map(|n| {
            let p = self.workspace.join(n);
            if !p.is_file() { return None; }
            let info = probe(&p);
            let mut j = info.summary();
            if let Json::Obj(ref mut o) = j {
                o.push(("has_video".into(), jbool(info.has_video)));
                o.push(("has_audio".into(), jbool(info.has_audio)));
                o.push(("has_subtitle".into(), jbool(info.has_subtitle)));
            }
            Some(j)
        }).collect()
    }

    pub fn capabilities(&self) -> Json { capability_list() }

    pub fn plan_only(&self, text: &str, revision: &str) -> Result<Plan, String> {
        let media = self.discover();
        self.planner.plan(text, &media, revision)
    }

    fn probe_map(&self, plan: &Plan) -> HashMap<i64, MediaInfo> {
        let mut m = HashMap::new();
        for (i, s) in plan.sources.iter().enumerate() {
            if !s.path.is_empty() && s.kind != "color" && s.kind != "testsrc" {
                m.insert(i as i64, probe(self.workspace.join(&s.path)));
            }
        }
        m
    }

    pub fn chat(&self, text: &str, dry_run: bool, revision: &str) -> ChatResult {
        self.chat_with_backend(text, dry_run, revision, None)
    }

    /// 三参数 chat 的扩展版：backend_override 可显式指定 local/cloud/auto。
    /// local 会连带清掉 cloud_op，绝不留下「半云端」Plan。
    pub fn chat_with_backend(&self, text: &str, dry_run: bool, revision: &str,
                             backend_override: Option<&str>) -> ChatResult {
        let media = self.discover();
        let mut plan = match self.planner.plan(text, &media, revision) {
            Ok(p) => p,
            Err(e) => return ChatResult { ok: false, status: "error".into(), error: e, ..Default::default() },
        };
        if let Some(b) = backend_override {
            if ["local", "cloud", "auto"].contains(&b) {
                plan.backend = b.into();
                if b == "local" { plan.cloud_op = None; plan.cloud_params.clear(); }
            }
        }
        let needs_cloud = plan.cloud_op.is_some() && plan.backend != "local";
        // v0.4.1：先把原文与语义补进 Plan，让返回的 plan 与任务契约一致
        if needs_cloud { Self::ensure_cloud_context(&mut plan, text); }
        let be = if needs_cloud { "cloud" } else { "local" };
        let common = |r: &mut ChatResult| {
            r.plan = Some(plan.clone()); r.notes = plan.notes.clone();
            r.recognized = plan.recognized.clone(); r.unsupported = plan.unsupported.clone();
            r.warnings = plan.warnings.clone(); r.backend = be.into();
        };
        if !plan.unsupported.is_empty() {
            let mut r = ChatResult { ok: false, status: "unsupported".into(),
                unsupported: plan.unsupported.clone(),
                error: format!("明确不支持：{}", plan.unsupported.join("、")), ..Default::default() };
            common(&mut r); return r;
        }
        let unrec: Vec<String> = plan.warnings.iter()
            .filter(|w| w.contains("没识别到") || w.contains("未识别")).cloned().collect();
        if !unrec.is_empty() {
            let compiled = compile_plan(&plan, &self.workspace, &self.probe_map(&plan)).ok();
            let mut r = ChatResult { ok: false, status: "unrecognized".into(),
                error: unrec.join("；"), ..Default::default() };
            if let Some(c) = compiled {
                r.argv = c.argv().clone();
                r.command = pretty_argv(&r.argv);
                r.commands = c.commands.iter().map(|x| pretty_argv(x)).collect();
            }
            common(&mut r); return r;
        }
        if needs_cloud { return self.run_cloud(&plan, dry_run); }
        self.finish(&plan, self.execute(&plan, dry_run), dry_run)
    }

    /// 直接给一个已构造好的 Plan 走完整流程（编译 / 云端 → 执行 → 校验）。
    /// 上层 Agent 自己解析自然语言、或复用/改写 plan_only() 的结果时用这个入口。
    pub fn chat_with_plan(&self, plan: &Plan, dry_run: bool) -> ChatResult {
        if !plan.unsupported.is_empty() {
            return ChatResult { ok: false, status: "unsupported".into(),
                unsupported: plan.unsupported.clone(), plan: Some(plan.clone()),
                error: format!("明确不支持：{}", plan.unsupported.join("、")),
                ..Default::default() };
        }
        let mut p = plan.clone();
        if p.cloud_op.is_some() && p.backend != "local" {
            Self::ensure_cloud_context(&mut p, "");
            return self.run_cloud(&p, dry_run);
        }
        self.finish(&p, self.execute(&p, dry_run), dry_run)
    }

    // ------------------------------------------------------------ 云端后端

    /// v0.4.1：把原文 / 计划说明 / 可确定的语义补进 cloud_params。
    /// 规划器已做过一次；这里兜底手写 Plan 与分步入口，幂等且显式值优先。
    fn ensure_cloud_context(plan: &mut Plan, text: &str) {
        if plan.cloud_op.is_some() {
            plan.cloud_params = merge_cloud_params(
                &capture_cloud_context(text, &plan.notes, plan.cloud_op.as_deref()),
                &plan.cloud_params);
        }
    }

    fn run_cloud(&self, plan: &Plan, dry_run: bool) -> ChatResult {
        // 调用方（chat_with_backend / chat_with_plan）已 ensure_cloud_context；
        // 这里只读，plan 与任务契约里的 params 完全一致。
        let op = plan.cloud_op.clone().unwrap_or_default();
        let mut warns = plan.warnings.clone();
        let base = || ChatResult {
            plan: Some(plan.clone()), notes: plan.notes.clone(),
            recognized: plan.recognized.clone(), backend: "cloud".into(),
            ..Default::default()
        };
        if cloud_output_suffix(&op).is_none() {
            let mut r = base(); r.status = "error".into();
            r.error = format!("未知的 cloud_op：{op}"); r.warnings = warns;
            return r;
        }
        let runner = match &self.task_runner {
            Some(t) if t.available() => t,
            _ => {
                // 关键：不静默降级成本地近似，也不生成看似成功的产物
                let desc = CLOUD_CAPABILITIES.iter().find(|c| c.name == op)
                    .map(|c| c.description).unwrap_or("云端能力");
                warns.push("未静默降级为本地：云端能力需要注入 CloudProvider 才会执行".into());
                let mut r = base();
                r.status = "cloud_unavailable".into();
                r.error = format!("「{desc}」是云端专属能力，本机 FFmpeg 做不了；当前未配置 CloudProvider");
                r.warnings = warns;
                return r;
            }
        };
        let inputs = task_inputs(plan, &self.workspace);
        if inputs.is_empty() {
            let mut r = base(); r.status = "error".into(); r.warnings = warns;
            r.error = "云端任务找不到可用的输入素材（请先 add_media）".into();
            return r;
        }
        let output = task_output(plan);
        let params = params_obj(&plan.cloud_params);
        if dry_run {
            let rec = TaskRecord {
                task_id: "task_dry_run".into(), op: op.clone(),
                provider: runner.provider_name(), state: "pending".into(),
                inputs: inputs.clone(), output: output.clone(), params,
                warnings: vec!["dry-run：只生成任务契约，未提交".into()],
                ..Default::default()
            };
            let mut r = base(); r.ok = true; r.status = "ok".into();
            r.task = Some(rec.to_json()); r.warnings = warns;
            return r;
        }
        let rec = runner.run(&op, &params, &inputs, &output);
        let ok = rec.state == "succeeded" && !rec.outputs.is_empty();
        let mut r = base();
        r.ok = ok; r.status = if ok { "ok" } else { "error" }.into();
        r.task = Some(rec.to_json());
        r.outputs = if ok { rec.outputs.clone() } else { vec![] };
        r.output_path = if ok { rec.outputs.first().cloned().unwrap_or_default() } else { String::new() };
        warns.extend(rec.warnings.clone()); r.warnings = warns;
        r.error = rec.error.clone();
        r
    }

    // 分步入口：上层 Agent 可以自己轮询，不必阻塞在 run() 里
    fn runner(&self) -> Result<&TaskRunner, String> {
        match &self.task_runner {
            Some(t) if t.available() => Ok(t),
            _ => Err("未配置可用的 CloudProvider；请用 with_cloud()/mock_cloud() 注入，或走本地 backend".into()),
        }
    }
    pub fn submit_task(&self, plan: &Plan) -> Result<TaskRecord, String> {
        let op = plan.cloud_op.as_ref().ok_or("这个 Plan 不是云端任务（cloud_op 为空）")?;
        let mut p = plan.clone();
        Self::ensure_cloud_context(&mut p, "");
        self.runner()?.submit(op, &params_obj(&p.cloud_params),
                              &task_inputs(plan, &self.workspace), &task_output(plan))
    }
    pub fn poll_task(&self, id: &str) -> Result<TaskRecord, String> { self.runner()?.poll(id) }
    pub fn fetch_task(&self, id: &str, target: Option<&str>) -> Result<TaskRecord, String> {
        self.runner()?.fetch(id, target)
    }
    pub fn run_task(&self, plan: &Plan) -> TaskRecord {
        let op = match &plan.cloud_op {
            Some(o) => o.clone(),
            None => return TaskRecord { state: "failed".into(),
                error: "这个 Plan 不是云端任务（cloud_op 为空）".into(), ..Default::default() },
        };
        let mut p = plan.clone();
        Self::ensure_cloud_context(&mut p, "");
        match self.runner() {
            Ok(t) => t.run(&op, &params_obj(&p.cloud_params),
                           &task_inputs(plan, &self.workspace), &task_output(plan)),
            Err(e) => TaskRecord { state: "failed".into(), error: e, ..Default::default() },
        }
    }

    fn finish(&self, plan: &Plan, executed: ExecuteResult, dry_run: bool) -> ChatResult {
        let mut r = ChatResult {
            ok: if dry_run { true } else { executed.ok },
            status: if dry_run || executed.ok { "ok" } else { "error" }.into(),
            argv: executed.argv.clone(), command: pretty_argv(&executed.argv),
            commands: executed.commands.iter().map(|x| pretty_argv(x)).collect(),
            output_path: if dry_run { String::new() } else { executed.output_path.clone() },
            outputs: if dry_run { vec![] } else { executed.outputs.clone() },
            notes: plan.notes.clone(), recognized: plan.recognized.clone(),
            unsupported: plan.unsupported.clone(), plan: Some(plan.clone()),
            backend: "local".into(),
            warnings: plan.warnings.clone(), stderr_tail: executed.stderr_tail.clone(),
            error: executed.error.clone(), ..Default::default()
        };
        for w in &executed.warnings { if !r.warnings.contains(w) { r.warnings.push(w.clone()); } }
        if dry_run || !executed.ok { return r; }

        // 产物回读校验 + 关键帧回读
        let outs = plan.all_outputs();
        for (i, p) in executed.outputs.iter().enumerate() {
            let pl = Path::new(p);
            let ext = pl.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
            if NO_VERIFY_EXT.contains(&format!(".{ext}").as_str()) || p.contains('%') {
                let mut v = Verification::default();
                v.path = p.clone();
                v.size_bytes = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                r.validation.push(v);
                continue;
            }
            let mut exp = executed.expected.clone();
            if let Some(o) = outs.get(i) {
                if let Some(w) = o.width { exp.width = Some(w); }
                if let Some(h) = o.height { exp.height = Some(h); }
                if let Some(f) = o.fps { exp.fps = Some(f as f64); }
                if o.mute { exp.has_audio = Some(false); }
            }
            let v = verify_output(p, &exp);
            for issue in &v.issues {
                let w = format!("产物校验[{}]：{}", pl.file_name().unwrap().to_string_lossy(), issue);
                if !r.warnings.contains(&w) { r.warnings.push(w); }
            }
            r.validation.push(v);
        }
        if let Some(first) = executed.outputs.first() {
            let l = first.to_lowercase();
            if [".mp4", ".mkv", ".mov", ".webm", ".avi"].iter().any(|e| l.ends_with(e)) {
                r.keyframes = keyframe_times(first);
            }
        }
        r
    }

    pub fn execute(&self, plan: &Plan, dry_run: bool) -> ExecuteResult {
        let compiled: CompileResult = match compile_plan(plan, &self.workspace, &self.probe_map(plan)) {
            Ok(c) => c,
            Err(e) => return ExecuteResult { ok: false, error: e, ..Default::default() },
        };
        if dry_run {
            return ExecuteResult { ok: true, argv: compiled.argv().clone(),
                commands: compiled.commands.clone(), expected: compiled.expected.clone(),
                warnings: compiled.warnings.clone(), ..Default::default() };
        }
        let results = run_commands(&compiled.commands, &compiled.output_paths, 900);
        let all_ok = results.iter().all(|x| x.ok);
        let stderr = results.iter().filter(|r| !r.stderr_tail.is_empty())
            .map(|r| r.stderr_tail.clone()).collect::<Vec<_>>().join("\n");
        let error = results.iter().find(|r| !r.error.is_empty())
            .map(|r| r.error.clone()).unwrap_or_default();
        ExecuteResult {
            ok: all_ok, argv: compiled.argv().clone(), commands: compiled.commands.clone(),
            output_path: if all_ok { compiled.output_path() } else { String::new() },
            outputs: if all_ok { compiled.output_paths.clone() } else { vec![] },
            expected: compiled.expected.clone(), warnings: compiled.warnings.clone(),
            stderr_tail: stderr, error, commands_run: results.len(),
        }
    }

    /// 借鉴 Concat 的多步 JSON 流程驱动：按顺序执行一组 Plan，
    /// 当后续步骤的 `sources[0].path` 为空或为 `"$prev"` 时，自动衔接上一步的主产物。
    pub fn run_pipeline(&self, steps: &[Plan], dry_run: bool) -> PipelineResult {
        if steps.is_empty() {
            return PipelineResult {
                ok: false,
                status: "error".into(),
                error: "pipeline 没有任何步骤".into(),
                ..Default::default()
            };
        }
        let mut step_results = Vec::with_capacity(steps.len());
        let mut outputs = Vec::new();
        let mut prev_output = String::new();

        for (idx, raw_step) in steps.iter().enumerate() {
            let mut step = raw_step.clone();
            if let Some(first) = step.sources.first_mut() {
                if first.path == "$prev" || (first.path.is_empty() && !prev_output.is_empty()) {
                    if prev_output.is_empty() {
                        return PipelineResult {
                            ok: false,
                            status: "error".into(),
                            steps_completed: idx,
                            step_results,
                            outputs,
                            error: format!("第 {} 步引用了 $prev，但上一步没有可用产物", idx + 1),
                        };
                    }
                    first.path = prev_output.clone();
                }
            } else if !prev_output.is_empty() {
                let mut src = Source::default();
                src.path = prev_output.clone();
                step.sources.push(src);
            }

            let res = self.chat_with_plan(&step, dry_run);
            if !res.ok {
                let status = if res.status.is_empty() { "error".into() } else { res.status.clone() };
                let err = format!("第 {} 步失败：{}", idx + 1, res.error);
                step_results.push(res);
                return PipelineResult {
                    ok: false,
                    status,
                    steps_completed: idx,
                    step_results,
                    outputs,
                    error: err,
                };
            }
            if !res.output_path.is_empty() {
                prev_output = res.output_path.clone();
                outputs.push(res.output_path.clone());
            } else if let Some(first_out) = res.outputs.first() {
                prev_output = first_out.clone();
                outputs.push(first_out.clone());
            }
            step_results.push(res);
        }

        PipelineResult {
            ok: true,
            status: "ok".into(),
            steps_completed: steps.len(),
            step_results,
            outputs,
            error: String::new(),
        }
    }

    /// 从 JSON 字符串解析并执行多步 pipeline。
    /// 支持两种顶层格式：`{ "steps": [ Plan, ... ] }` 或直接 `[ Plan, ... ]`。
    pub fn run_pipeline_json(&self, json_str: &str, dry_run: bool) -> PipelineResult {
        let parsed = match parse(json_str) {
            Ok(j) => j,
            Err(e) => return PipelineResult {
                ok: false, status: "error".into(),
                error: format!("pipeline JSON 解析失败：{e}"), ..Default::default()
            },
        };
        let arr = match &parsed {
            Json::Arr(items) => items.as_slice(),
            Json::Obj(_) => match parsed.get("steps") {
                Some(Json::Arr(items)) => items.as_slice(),
                _ => return PipelineResult {
                    ok: false, status: "error".into(),
                    error: "pipeline JSON 必须是数组或包含 steps 数组的对象".into(),
                    ..Default::default()
                },
            },
            _ => return PipelineResult {
                ok: false, status: "error".into(),
                error: "pipeline JSON 必须是数组或包含 steps 数组的对象".into(),
                ..Default::default()
            },
        };
        let mut steps = Vec::with_capacity(arr.len());
        for (i, item) in arr.iter().enumerate() {
            if !matches!(item, Json::Obj(_)) {
                return PipelineResult {
                    ok: false, status: "error".into(),
                    error: format!("第 {} 步不是有效的 Plan 对象", i + 1),
                    ..Default::default()
                };
            }
            steps.push(Plan::from_json(item));
        }
        self.run_pipeline(&steps, dry_run)
    }
}

#[derive(Clone, Debug, Default)]
pub struct PipelineResult {
    pub ok: bool,
    pub status: String,
    pub steps_completed: usize,
    pub step_results: Vec<ChatResult>,
    pub outputs: Vec<String>,
    pub error: String,
}
impl PipelineResult {
    pub fn summary(&self) -> String {
        if self.ok {
            format!("✅ pipeline 完成：{} 步{}",
                self.steps_completed,
                if self.outputs.is_empty() {
                    "（dry-run，未执行）".into()
                } else {
                    format!("，产物：{}", self.outputs.join(" -> "))
                })
        } else {
            format!("❌ pipeline 中断（已完成 {} 步，状态 {}）：{}",
                self.steps_completed, self.status, self.error)
        }
    }
    pub fn to_json(&self) -> Json {
        jobj(vec![
            ("ok", jbool(self.ok)),
            ("status", jstr(&self.status)),
            ("steps_completed", jint(self.steps_completed as i64)),
            ("outputs", strings(&self.outputs)),
            ("error", jstr(&self.error)),
            ("step_results", jarr(self.step_results.iter().map(|r| r.to_json()).collect())),
        ])
    }
}
