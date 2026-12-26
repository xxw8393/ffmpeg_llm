//! v0.4 异步任务层：把「云端能力」抽象成 submit → poll → fetch 三段式。
//! 与 ffmpeg-client-py/tasks.py 逐字段对等。
//!
//! - CloudProvider 是 trait，真实 provider 以后实现同一个 trait 即可插进来；
//! - 核心 Client 不依赖任何账号 / Key / 网络，零 crate 依赖不变；
//! - 没配 provider 时显式拒绝（status=cloud_unavailable），**绝不静默降级**；
//! - MockCloudProvider 是时间戳驱动的本地桩，真跑通链路；产物只是本机
//!   近似转码，不是真实云端 AI 结果，warning 里会写明。
use crate::json::*;
use crate::runner::{probe, ffmpeg_bin};
use crate::schema::{cloud_output_suffix, Plan};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const TASK_STATES: &[&str] = &["pending", "running", "succeeded", "failed"];

fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

static TASK_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct TaskRecord {
    pub task_id: String,
    pub op: String,
    pub provider: String,
    pub backend: String,
    pub state: String,
    pub poll_count: i64,
    pub submitted_at: f64,
    pub due_at: f64,
    pub inputs: Vec<String>,
    pub output: String,
    pub params: Json,
    pub outputs: Vec<String>,
    pub warnings: Vec<String>,
    pub error: String,
}
impl Default for TaskRecord {
    fn default() -> Self {
        TaskRecord {
            task_id: String::new(), op: String::new(), provider: String::new(),
            backend: "cloud".into(), state: "pending".into(), poll_count: 0,
            submitted_at: 0.0, due_at: 0.0, inputs: vec![], output: String::new(),
            params: Json::Obj(vec![]), outputs: vec![], warnings: vec![], error: String::new(),
        }
    }
}
impl TaskRecord {
    pub fn done(&self) -> bool { self.state == "succeeded" || self.state == "failed" }

    pub fn to_json(&self) -> Json { jobj(vec![
        ("task_id", jstr(&self.task_id)), ("op", jstr(&self.op)),
        ("provider", jstr(&self.provider)), ("backend", jstr(&self.backend)),
        ("state", jstr(&self.state)), ("poll_count", jint(self.poll_count)),
        ("submitted_at", jnum(self.submitted_at)), ("due_at", jnum(self.due_at)),
        ("inputs", strings(&self.inputs)), ("output", jstr(&self.output)),
        ("params", self.params.clone()), ("outputs", strings(&self.outputs)),
        ("warnings", strings(&self.warnings)), ("error", jstr(&self.error)),
    ]) }

    pub fn from_json(j: &Json) -> TaskRecord {
        let mut r = TaskRecord::default();
        r.task_id = j.get("task_id").map(|v| v.str_or("")).unwrap_or_default();
        r.op = j.get("op").map(|v| v.str_or("")).unwrap_or_default();
        r.provider = j.get("provider").map(|v| v.str_or("")).unwrap_or_default();
        r.backend = j.get("backend").map(|v| v.str_or("cloud")).unwrap_or_else(|| "cloud".into());
        r.state = j.get("state").map(|v| v.str_or("pending")).unwrap_or_else(|| "pending".into());
        r.poll_count = j.get("poll_count").map(|v| v.i_or(0)).unwrap_or(0);
        r.submitted_at = j.get("submitted_at").map(|v| v.f_or(0.0)).unwrap_or(0.0);
        r.due_at = j.get("due_at").map(|v| v.f_or(0.0)).unwrap_or(0.0);
        r.inputs = j.get("inputs").map(|v| v.arr().iter().map(|x| x.str_or("")).collect()).unwrap_or_default();
        r.output = j.get("output").map(|v| v.str_or("")).unwrap_or_default();
        r.params = j.get("params").cloned().unwrap_or(Json::Obj(vec![]));
        r.outputs = j.get("outputs").map(|v| v.arr().iter().map(|x| x.str_or("")).collect()).unwrap_or_default();
        r.warnings = j.get("warnings").map(|v| v.arr().iter().map(|x| x.str_or("")).collect()).unwrap_or_default();
        r.error = j.get("error").map(|v| v.str_or("")).unwrap_or_default();
        r
    }
}

/// 可插拔云端后端。真实 provider 只需实现这五个方法（全部 &self，文件 IO 即可）。
pub trait CloudProvider {
    fn name(&self) -> String;
    fn available(&self) -> bool;
    fn submit(&self, op: &str, params: &Json, inputs: &[String],
              output: &str) -> Result<TaskRecord, String>;
    fn poll(&self, task_id: &str) -> Result<TaskRecord, String>;
    fn fetch(&self, task_id: &str, target: Option<&str>) -> Result<TaskRecord, String>;
}

pub struct MockCloudProvider {
    workspace: PathBuf,
    root: PathBuf,
    delay: f64,
}
impl MockCloudProvider {
    pub fn new(workspace: impl AsRef<Path>, delay: f64) -> Self {
        let ws = workspace.as_ref().to_path_buf();
        let root = ws.join("_tasks");
        let _ = std::fs::create_dir_all(&root);
        MockCloudProvider { workspace: ws, root, delay: delay.max(0.0) }
    }
    fn dir(&self, task_id: &str) -> Result<PathBuf, String> {
        if !task_id.starts_with("task_") || task_id.contains('/') || task_id.contains('\\') {
            return Err(format!("非法 task_id：{task_id}"));
        }
        Ok(self.root.join(task_id))
    }
    fn load(&self, task_id: &str) -> Result<TaskRecord, String> {
        let p = self.dir(task_id)?.join("task.json");
        if !p.is_file() { return Err(format!("任务不存在：{task_id}")); }
        let text = std::fs::read_to_string(&p).map_err(|e| format!("读任务失败：{e}"))?;
        Ok(TaskRecord::from_json(&parse(&text)?))
    }
    fn save(&self, rec: &TaskRecord) -> Result<TaskRecord, String> {
        let d = self.dir(&rec.task_id)?;
        std::fs::create_dir_all(&d).map_err(|e| format!("建任务目录失败：{e}"))?;
        std::fs::write(d.join("task.json"), rec.to_json().pretty())
            .map_err(|e| format!("写任务失败：{e}"))?;
        Ok(rec.clone())
    }
    fn materialize(&self, rec: &TaskRecord) -> Result<Vec<PathBuf>, String> {
        let d = self.dir(&rec.task_id)?;
        let ext = cloud_output_suffix(&rec.op).unwrap_or("mp4");
        let dst = d.join(format!("result.{ext}"));
        if ext == "srt" {
            std::fs::write(&dst, "1\n00:00:00,000 --> 00:00:03,000\n[mock] 云端 ASR 占位字幕\n")
                .map_err(|e| format!("写 SRT 失败：{e}"))?;
            return Ok(vec![dst]);
        }
        let src = rec.inputs.first().map(PathBuf::from)
            .ok_or_else(|| "云端任务没有输入素材".to_string())?;
        if !src.is_file() { return Err(format!("输入素材不存在：{}", src.display())); }
        let info = probe(&src);
        let ff = ffmpeg_bin();
        let mut cmd: Vec<String> = vec![ff.clone(), "-hide_banner".into(),
            "-loglevel".into(), "error".into(), "-y".into(), "-i".into(),
            src.to_string_lossy().to_string()];
        if ["png", "jpg", "jpeg"].contains(&ext) {
            cmd.extend(["-frames:v".into(), "1".into(), "-update".into(), "1".into()]);
        } else if ["mp3", "wav", "m4a", "flac", "ogg", "opus"].contains(&ext) {
            if !info.has_audio && !info.has_video {
                return Err("素材里没有可提取的音轨".into());
            }
            cmd.extend(["-vn".into(), "-t".into(), "3".into(), "-c:a".into(),
                if ext == "mp3" { "libmp3lame" } else { "pcm_s16le" }.into()]);
        } else if info.has_video {
            let vf = if rec.op == "super_resolution" {
                "scale=iw*1.5:ih*1.5:flags=lanczos,unsharp=5:5:0.5"
            } else { "scale=iw:ih" };
            cmd.extend(["-t".into(), "3".into(), "-vf".into(), vf.into(),
                "-an".into(), "-c:v".into(), "libx264".into(),
                "-preset".into(), "ultrafast".into(), "-crf".into(), "32".into(),
                "-pix_fmt".into(), "yuv420p".into()]);
        } else {
            cmd = vec![ff, "-hide_banner".into(), "-loglevel".into(), "error".into(),
                "-y".into(), "-f".into(), "lavfi".into(), "-i".into(),
                "color=c=black:s=320x240:r=25:d=1".into(), "-frames:v".into(), "1".into(),
                "-c:v".into(), "libx264".into(), "-preset".into(), "ultrafast".into(),
                "-crf".into(), "32".into(), "-pix_fmt".into(), "yuv420p".into()];
        }
        cmd.push(dst.to_string_lossy().to_string());
        let out = Command::new(&cmd[0]).args(&cmd[1..]).output()
            .map_err(|e| format!("执行 mock ffmpeg 失败：{e}"))?;
        if !out.status.success() || !dst.is_file() {
            let tail = String::from_utf8_lossy(&out.stderr);
            return Err(format!("mock 产物生成失败：{}",
                tail.trim().lines().rev().take(4).collect::<Vec<_>>().into_iter().rev()
                    .collect::<Vec<_>>().join("\n")));
        }
        Ok(vec![dst])
    }
}
impl CloudProvider for MockCloudProvider {
    fn name(&self) -> String { "mock".into() }
    fn available(&self) -> bool { true }

    fn submit(&self, op: &str, params: &Json, inputs: &[String],
              output: &str) -> Result<TaskRecord, String> {
        if cloud_output_suffix(op).is_none() {
            return Err(format!("未知的 cloud_op：{op}"));
        }
        let seq = TASK_SEQ.fetch_add(1, Ordering::Relaxed);
        let stamp = (now_secs() * 1_000_000.0) as u64;
        let rec = TaskRecord {
            task_id: format!("task_{:x}_{:x}", stamp, seq),
            op: op.into(), provider: self.name(), state: "pending".into(),
            submitted_at: now_secs(), due_at: now_secs() + self.delay,
            inputs: inputs.to_vec(), output: output.into(), params: params.clone(),
            warnings: vec![
                "mock provider 仅验证 submit→poll→fetch 链路；产物是本机 FFmpeg 近似转码，\
                 不是真实云端 AI 结果".into(),
            ],
            ..Default::default()
        };
        self.save(&rec)
    }

    fn poll(&self, task_id: &str) -> Result<TaskRecord, String> {
        let mut rec = self.load(task_id)?;
        rec.poll_count += 1;
        if rec.done() { return self.save(&rec); }
        if now_secs() < rec.due_at {
            rec.state = "running".into();
            return self.save(&rec);
        }
        match self.materialize(&rec) {
            Ok(paths) => {
                rec.outputs = paths.iter().map(|p| p.to_string_lossy().to_string()).collect();
                rec.state = "succeeded".into();
            }
            Err(e) => { rec.state = "failed".into(); rec.error = e; }
        }
        self.save(&rec)
    }

    fn fetch(&self, task_id: &str, target: Option<&str>) -> Result<TaskRecord, String> {
        let mut rec = self.load(task_id)?;
        if rec.state != "succeeded" {
            if rec.error.is_empty() {
                rec.error = format!("任务尚未成功（state={}），不能 fetch", rec.state);
            }
            return Ok(rec);
        }
        let src = match rec.outputs.first() {
            Some(p) => PathBuf::from(p),
            None => { rec.state = "failed".into(); rec.error = "任务成功但没有产物".into();
                      return self.save(&rec); }
        };
        let name = target.unwrap_or(rec.output.as_str());
        let fname = Path::new(name).file_name()
            .ok_or_else(|| "产物路径不合法".to_string())?;
        let dst = self.workspace.join(fname);   // 与编译器同一条路径锁：只取文件名
        if !src.is_file() {
            rec.state = "failed".into(); rec.error = "内部产物已丢失".into();
            return self.save(&rec);
        }
        std::fs::copy(&src, &dst).map_err(|e| format!("复制产物失败：{e}"))?;
        rec.outputs = vec![dst.to_string_lossy().to_string()];
        rec.warnings.push(format!("已落盘：{}", fname.to_string_lossy()));
        self.save(&rec)
    }
}

pub struct TaskRunner {
    provider: Box<dyn CloudProvider>,
    pub poll_interval: f64,
    pub timeout_s: f64,
}
impl TaskRunner {
    pub fn new(provider: Box<dyn CloudProvider>, poll_interval: f64, timeout_s: f64) -> Self {
        TaskRunner { provider, poll_interval: poll_interval.max(0.01),
                     timeout_s: timeout_s.max(1.0) }
    }
    pub fn provider_name(&self) -> String { self.provider.name() }
    pub fn available(&self) -> bool { self.provider.available() }
    pub fn submit(&self, op: &str, params: &Json, inputs: &[String],
                  output: &str) -> Result<TaskRecord, String> {
        self.provider.submit(op, params, inputs, output)
    }
    pub fn poll(&self, id: &str) -> Result<TaskRecord, String> { self.provider.poll(id) }
    pub fn fetch(&self, id: &str, target: Option<&str>) -> Result<TaskRecord, String> {
        self.provider.fetch(id, target)
    }
    /// submit → 轮询 → fetch 一次跑完；超时就明确 failed，不假装成功。
    pub fn run(&self, op: &str, params: &Json, inputs: &[String],
               output: &str) -> TaskRecord {
        if !self.provider.available() {
            let mut r = TaskRecord::default();
            r.task_id = "task_unavailable".into(); r.op = op.into();
            r.provider = self.provider.name(); r.state = "failed".into();
            r.error = "云端 provider 不可用".into();
            return r;
        }
        let mut rec = match self.provider.submit(op, params, inputs, output) {
            Ok(r) => r,
            Err(e) => {
                let mut r = TaskRecord::default();
                r.task_id = "task_submit_failed".into(); r.op = op.into();
                r.provider = self.provider.name(); r.state = "failed".into(); r.error = e;
                return r;
            }
        };
        let start = Instant::now();
        while !rec.done() {
            if start.elapsed() > Duration::from_secs_f64(self.timeout_s) {
                rec.state = "failed".into();
                rec.error = format!("轮询超时（>{:.0}s），任务可能仍在云端运行", self.timeout_s);
                break;
            }
            std::thread::sleep(Duration::from_secs_f64(self.poll_interval));
            rec = match self.provider.poll(&rec.task_id) {
                Ok(r) => r,
                Err(e) => { rec.state = "failed".into(); rec.error = e; break; }
            };
        }
        if rec.state == "succeeded" {
            match self.provider.fetch(&rec.task_id, Some(output)) {
                Ok(r) => rec = r,
                Err(e) => { rec.state = "failed".into(); rec.error = e; }
            }
        }
        rec
    }
}

/// 从 Plan 里挑出云端任务的输入素材（实体文件，跳过 color/testsrc）。
pub fn task_inputs(plan: &Plan, workspace: &Path) -> Vec<String> {
    plan.sources.iter().filter_map(|s| {
        if s.kind == "color" || s.kind == "testsrc" || s.path.is_empty() { return None; }
        let name = Path::new(&s.path).file_name()?;
        let p = workspace.join(name);
        if p.is_file() { Some(p.to_string_lossy().to_string()) } else { None }
    }).collect()
}

/// 云端任务目标产物名：优先 cloud_params.output，否则 Plan 的 output.path。
pub fn task_output(plan: &Plan) -> String {
    let mut name = plan.cloud_params.iter()
        .find(|(k, _)| k == "output")
        .and_then(|(_, v)| v.as_str()).unwrap_or("").to_string();
    if name.is_empty() {
        name = plan.all_outputs().first().map(|o| o.path.clone()).unwrap_or_else(|| "out.mp4".into());
    }
    let suffix = plan.cloud_op.as_ref()
        .and_then(|o| cloud_output_suffix(o)).unwrap_or("mp4");
    let stem = Path::new(&name).file_stem()
        .map(|x| x.to_string_lossy().to_string()).filter(|s| !s.is_empty())
        .unwrap_or_else(|| "cloud".into());
    format!("{stem}.{suffix}")
}
