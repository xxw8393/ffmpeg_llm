//! 持续剪辑会话：当前成片、对话记录、失败不挪 head、撤销。
use crate::client::FFmpegClient;
use crate::config::UserConfig;
use crate::json::{jarr, jbool, jint, jobj, jstr, parse, strings, Json};
use crate::llm::OpenAIPlanner;
use crate::runner::probe;
use crate::schema::ToJson;
use std::path::{Path, PathBuf};

const OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434/v1";
const OLLAMA_MODEL: &str = "qwen2.5:7b";

const SESSION_FILE: &str = "session.json";
const REPAIR_MARKERS: &[&str] = &[
    "不对", "转反", "反了", "再", "改成", "取消刚才", "还是", "太亮", "太暗", "不够",
];
const UNDO_MARKERS: &[&str] = &["撤销", "回到上一步", "取消刚才那步", "回到原片"];

fn probe_view(path: &Path) -> Json {
    let name = path
        .file_name()
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_default();
    if !path.is_file() {
        return jobj(vec![("path", jstr(name)), ("exists", jbool(false))]);
    }
    let info = probe(path);
    let mut fields = match info.summary() {
        Json::Obj(v) => v,
        _ => vec![],
    };
    fields.push(("exists".into(), jbool(true)));
    fields.push(("has_video".into(), jbool(info.has_video)));
    fields.push(("has_audio".into(), jbool(info.has_audio)));
    Json::Obj(fields)
}

fn json_strings(value: Option<&Json>) -> Vec<String> {
    value
        .map(|v| {
            v.arr()
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

pub struct Session {
    workspace: PathBuf,
    state: Json,
    offline: bool,
}

impl Session {
    pub fn open(workspace: impl AsRef<Path>) -> Result<Self, String> {
        let workspace = workspace.as_ref().to_path_buf();
        std::fs::create_dir_all(&workspace).map_err(|e| format!("创建工作区失败：{e}"))?;
        crate::config::apply_packaged_runtime(&workspace);
        let mut session = Self {
            workspace,
            state: empty_state(),
            offline: false,
        };
        session.load()?;
        Ok(session)
    }

    /// 固定使用内置规则规划，忽略工作区配置、环境变量和 Windows 的 Ollama 默认值。
    pub fn open_offline(workspace: impl AsRef<Path>) -> Result<Self, String> {
        let mut session = Self::open(workspace)?;
        session.offline = true;
        Ok(session)
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn load(&mut self) -> Result<(), String> {
        let path = self.workspace.join(SESSION_FILE);
        if path.is_file() {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("读取会话失败：{e}"))?;
            self.state = parse(&text)?;
        }
        Ok(())
    }

    fn save(&self) -> Result<(), String> {
        std::fs::write(self.workspace.join(SESSION_FILE), self.state.pretty() + "\n")
            .map_err(|e| format!("写入会话失败：{e}"))
    }

    fn originals(&self) -> Vec<String> {
        json_strings(self.state.get("originals"))
    }

    fn head(&self) -> String {
        self.state.get("head").and_then(|v| v.as_str()).unwrap_or("").to_string()
    }

    fn turns(&self) -> Vec<Json> {
        self.state
            .get("turns")
            .map(|v| v.arr().to_vec())
            .unwrap_or_default()
    }

    fn set_field(&mut self, key: &str, value: Json) {
        if let Json::Obj(fields) = &mut self.state {
            if let Some(slot) = fields.iter_mut().find(|(k, _)| k == key) {
                slot.1 = value;
            } else {
                fields.push((key.to_string(), value));
            }
        }
    }

    pub fn snapshot(&self) -> Json {
        let originals = self.originals();
        let mut names = originals.clone();
        for turn in self.turns() {
            if let Some(out) = turn.get("output").and_then(|v| v.as_str()) {
                if !out.is_empty() && !names.iter().any(|n| n == out) {
                    names.push(out.to_string());
                }
            }
        }
        let head = self.head();
        if !head.is_empty() && !names.iter().any(|n| n == &head) {
            names.push(head.clone());
        }
        let files = names
            .into_iter()
            .map(|name| {
                let mut view = match probe_view(&self.workspace.join(&name)) {
                    Json::Obj(v) => v,
                    _ => vec![],
                };
                let role = if originals.iter().any(|n| n == &name) {
                    "original"
                } else {
                    "output"
                };
                view.push(("role".into(), jstr(role)));
                view.push(("current".into(), jbool(name == head)));
                Json::Obj(view)
            })
            .collect();
        jobj(vec![
            ("originals", strings(&originals)),
            ("head", jstr(head)),
            ("turns", jarr(self.turns())),
            (
                "cursor",
                jint(self.state.get("cursor").and_then(|v| v.i_opt()).unwrap_or(-1)),
            ),
            ("files", jarr(files)),
        ])
    }

    pub fn add_original(&mut self, src: impl AsRef<Path>) -> Result<Json, String> {
        let src = src.as_ref();
        if !src.is_file() {
            return Err(format!("素材不存在：{}", src.display()));
        }
        let name = src
            .file_name()
            .and_then(|x| x.to_str())
            .ok_or("素材名无效")?
            .to_string();
        let dst = self.workspace.join(&name);
        if src != dst {
            std::fs::copy(src, &dst).map_err(|e| format!("复制素材失败：{e}"))?;
        }
        let mut originals = self.originals();
        if !originals.iter().any(|n| n == &name) {
            originals.push(name.clone());
        }
        self.set_field("originals", strings(&originals));
        if self.head().is_empty() {
            self.set_field("head", jstr(&name));
            self.set_field("cursor", jint(0));
        }
        self.save()?;
        let mut info = match probe_view(&dst) {
            Json::Obj(v) => v,
            _ => vec![],
        };
        info.push(("ok".into(), jbool(true)));
        Ok(Json::Obj(info))
    }

    pub fn set_head(&mut self, name: &str) -> Result<Json, String> {
        let target = Path::new(name)
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or(name);
        if !self.workspace.join(target).is_file() {
            return Err(format!("找不到文件：{target}"));
        }
        self.set_field("head", jstr(target));
        self.save()?;
        Ok(self.snapshot())
    }

    fn heads(&self) -> Vec<String> {
        let mut heads = Vec::new();
        if let Some(first) = self.originals().first() {
            heads.push(first.clone());
        }
        for turn in self.turns() {
            let ok = matches!(turn.get("ok"), Some(Json::Bool(true)));
            if ok {
                if let Some(out) = turn.get("output").and_then(|v| v.as_str()) {
                    if !out.is_empty() {
                        heads.push(out.to_string());
                    }
                }
            }
        }
        heads
    }

    pub fn undo(&mut self) -> Result<Json, String> {
        let heads = self.heads();
        if heads.is_empty() {
            return Ok(self.snapshot());
        }
        let head = self.head();
        let idx = heads.iter().position(|h| h == &head).unwrap_or(heads.len() - 1);
        if idx > 0 {
            self.set_field("head", jstr(&heads[idx - 1]));
            self.set_field("cursor", jint((idx - 1) as i64));
            self.save()?;
        }
        Ok(self.snapshot())
    }

    fn kind(&self, text: &str) -> &'static str {
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if UNDO_MARKERS.iter().any(|m| compact.contains(m)) {
            return "undo";
        }
        if !self.turns().is_empty() && REPAIR_MARKERS.iter().any(|m| compact.contains(m)) {
            return "repair";
        }
        "edit"
    }

    fn mentioned_extras(&self, text: &str) -> Vec<String> {
        let head = self.head();
        let mut extras = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.workspace) {
            let mut names: Vec<String> = rd
                .filter_map(|e| e.ok())
                .filter(|e| e.path().is_file())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n != SESSION_FILE && !n.starts_with('_') && n != &head && text.contains(n))
                .collect();
            names.sort();
            extras = names;
        }
        extras
    }

    fn next_output_name(&mut self, suffix: &str) -> String {
        let seq = self.state.get("seq").and_then(|v| v.i_opt()).unwrap_or(0) + 1;
        self.set_field("seq", jint(seq));
        format!("head_{seq:03}{suffix}")
    }

    fn last_success(&self) -> Option<Json> {
        self.turns()
            .into_iter()
            .rev()
            .find(|t| matches!(t.get("ok"), Some(Json::Bool(true))))
    }

    pub fn say(&mut self, text: &str, voice_raw: Option<&str>) -> Result<Json, String> {
        let prompt = text.trim();
        if prompt.is_empty() {
            return Err("指令为空".into());
        }
        let kind = self.kind(prompt);
        if kind == "undo" {
            let snap = self.undo()?;
            let head = snap.get("head").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let after = if head.is_empty() {
                Json::Obj(vec![])
            } else {
                probe_view(&self.workspace.join(&head))
            };
            let turn = jobj(vec![
                ("kind", jstr("undo")),
                ("text", jstr(prompt)),
                ("voice_raw", jstr(voice_raw.unwrap_or(""))),
                ("ok", jbool(true)),
                ("status", jstr("ok")),
                ("input", jstr("")),
                ("output", jstr(&head)),
                ("recognized", jarr(vec![])),
                ("warnings", jarr(vec![])),
                ("unsupported", jarr(vec![])),
                ("command", jstr("")),
                ("before", Json::Obj(vec![])),
                ("after", after),
                ("validation", jarr(vec![])),
                ("error", jstr("")),
            ]);
            let mut turns = self.turns();
            turns.push(turn.clone());
            self.set_field("turns", jarr(turns));
            self.save()?;
            return Ok(turn);
        }

        let head = self.head();
        if head.is_empty() {
            return Err("请先拖入或选择素材".into());
        }
        let before = probe_view(&self.workspace.join(&head));
        let extras = self.mentioned_extras(prompt);
        let mut client = if self.offline {
            FFmpegClient::offline(&self.workspace)
        } else {
            client_for_session(&self.workspace)
        };
        client.add_media(self.workspace.join(&head), None)?;
        for extra in extras {
            client.add_media(self.workspace.join(extra), None)?;
        }

        let mut revision = String::new();
        if kind == "repair" {
            if let Some(last) = self.last_success() {
                revision = jobj(vec![
                    (
                        "previous_text",
                        jstr(last.get("text").and_then(|v| v.as_str()).unwrap_or("")),
                    ),
                    (
                        "previous_plan",
                        last.get("plan").cloned().unwrap_or(Json::Null),
                    ),
                    (
                        "previous_output",
                        jstr(last.get("output").and_then(|v| v.as_str()).unwrap_or("")),
                    ),
                    ("user_fix", jstr(prompt)),
                ])
                .dump();
            }
        }

        let result = client.chat(prompt, false, &revision);
        let mut output_name = String::new();
        let mut after = Json::Obj(vec![]);
        if result.ok && !result.output_path.is_empty() {
            let produced = {
                let p = PathBuf::from(&result.output_path);
                if p.is_absolute() {
                    p
                } else {
                    self.workspace.join(p)
                }
            };
            let suffix = produced
                .extension()
                .and_then(|x| x.to_str())
                .map(|s| format!(".{s}"))
                .unwrap_or_else(|| {
                    Path::new(&head)
                        .extension()
                        .and_then(|x| x.to_str())
                        .map(|s| format!(".{s}"))
                        .unwrap_or_else(|| ".mp4".into())
                });
            output_name = self.next_output_name(&suffix);
            let dest = self.workspace.join(&output_name);
            if produced != dest {
                std::fs::copy(&produced, &dest).map_err(|e| format!("保存产物失败：{e}"))?;
                let produced_name = produced
                    .file_name()
                    .map(|x| x.to_string_lossy().to_string())
                    .unwrap_or_default();
                // 编译器返回规范化路径（Windows 上带 \\?\ 前缀），两边都规范化后再比较。
                if same_dir(produced.parent(), &self.workspace)
                    && !self.originals().iter().any(|n| n == &produced_name)
                {
                    let _ = std::fs::remove_file(&produced);
                }
            }
            self.set_field("head", jstr(&output_name));
            after = probe_view(&dest);
        }

        let turn = jobj(vec![
            ("kind", jstr(kind)),
            ("text", jstr(prompt)),
            ("voice_raw", jstr(voice_raw.unwrap_or(""))),
            ("ok", jbool(result.ok)),
            ("status", jstr(&result.status)),
            ("input", jstr(&head)),
            ("output", jstr(&output_name)),
            ("recognized", strings(&result.recognized)),
            ("warnings", strings(&result.warnings)),
            ("unsupported", strings(&result.unsupported)),
            ("command", jstr(&result.command)),
            ("before", before),
            ("after", after),
            (
                "validation",
                jarr(result.validation.iter().map(|v| v.to_json()).collect()),
            ),
            ("error", jstr(&result.error)),
            (
                "plan",
                result
                    .plan
                    .as_ref()
                    .map(|p| p.to_json())
                    .unwrap_or(Json::Null),
            ),
        ]);
        let mut turns = self.turns();
        turns.push(turn.clone());
        self.set_field("turns", jarr(turns));
        self.save()?;
        Ok(turn)
    }
}

fn same_dir(parent: Option<&Path>, workspace: &Path) -> bool {
    let Some(parent) = parent else { return false };
    if parent == workspace {
        return true;
    }
    match (parent.canonicalize(), workspace.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn env_or(keys: &[&str]) -> String {
    for key in keys {
        if let Ok(v) = std::env::var(key) {
            let t = v.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    String::new()
}

fn client_for_session(workspace: &Path) -> FFmpegClient {
    let cfg = UserConfig::load(workspace);
    let mut base = if !cfg.llm_base_url.trim().is_empty() {
        cfg.llm_base_url.trim().to_string()
    } else {
        env_or(&["FFMPEG_LLM_BASE_URL", "OPENAI_BASE_URL"])
    };
    let mut model = if !cfg.llm_model.trim().is_empty() {
        cfg.llm_model.trim().to_string()
    } else {
        env_or(&["FFMPEG_LLM_MODEL", "OPENAI_MODEL"])
    };
    let key = if !cfg.llm_api_key.trim().is_empty() {
        cfg.llm_api_key.trim().to_string()
    } else {
        env_or(&["FFMPEG_LLM_API_KEY", "OPENAI_API_KEY"])
    };
    if base.is_empty() && cfg!(windows) {
        base = OLLAMA_BASE_URL.to_string();
        if model.is_empty() {
            model = OLLAMA_MODEL.to_string();
        }
    }
    if !base.is_empty() || !key.is_empty() {
        FFmpegClient::new(
            workspace,
            Some(Box::new(OpenAIPlanner {
                model: if model.is_empty() {
                    "gpt-4o-mini".into()
                } else {
                    model
                },
                api_key: key,
                base_url: if base.is_empty() {
                    "https://api.openai.com/v1".into()
                } else {
                    base
                },
            })),
        )
    } else {
        FFmpegClient::offline(workspace)
    }
}

fn empty_state() -> Json {
    jobj(vec![
        ("originals", jarr(vec![])),
        ("head", jstr("")),
        ("turns", jarr(vec![])),
        ("cursor", jint(-1)),
        ("seq", jint(0)),
    ])
}
