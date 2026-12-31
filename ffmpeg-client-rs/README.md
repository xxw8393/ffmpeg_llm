# FFmpeg Client（Rust 对等实现）

`ffmpeg-client-py` 的**逐能力对等重写**：同一套 Plan 语义、同一套安全边界、
同一套状态机，只是把 Python 换成 Rust 并去掉所有第三方 crate。

```
ffmpeg-client-py/     Python 3.10+ 版（95 单测 / 33 demo）
ffmpeg-client-rs/     Rust 1.99+ 版（55 测试 / 40 demo）  ← 本目录
```

当前版本 `0.3.3`。两版都用同一套 `CAPABILITIES`（25 类本机）、
`CLOUD_CAPABILITIES`（6 类云端专属）、`UNSUPPORTED_HINTS`（硬拒绝清单）、
19 种容器、77 个逃生口白名单滤镜、45 个 `Output` 字段，
以及同一套双模后端与 `submit→poll→fetch` 任务语义。
同一句自然语言在两版里会得到语义等价的 Plan、状态与结果。

---

## 为什么零依赖

受限网络里 `crates.io` 返回 403，所以这一版**不依赖任何 crate**，
`Cargo.toml` 里 `[dependencies]` 是空的。为此手写了几块标准库能力：

| Python 版 | Rust 版 |
|---|---|
| `json` 模块 | `src/json.rs`：迷你 JSON 解析/序列化，对象保序、`\uXXXX` 与代理对、代码块提取 |
| `dataclasses.asdict` | `ToJson` trait + 各结构体的 `to_json()` |
| `re` 正则 | `src/llm.rs`：大小写不敏感子串匹配 + 数字扫描做区间/数值提取 |
| `openai` SDK | `OpenAIPlanner` 用系统 `curl` 发 function-calling 请求（**仅接真实 LLM 时需要 curl**） |
| `subprocess.run(shell=False)` | `std::process::Command`（argv 列表，不经过 shell） |

其余全是标准库：`std::fs` / `std::path` / `std::process` / `std::sync::OnceLock`。

---

## 装工具链 / 构建

系统需要先有 `ffmpeg` / `ffprobe`（在 FFmpeg 4.4 上验证过）。

```bash
# 装 Rust（受限网络用腾讯镜像，与 Python 版同环境）
set -e
mkdir -p /data/workspace/.rustool /data/workspace/.cargo /data/workspace/.rustup
pip download -q --no-deps -d /data/workspace/.rustool rustup
python3 - <<'PY'
import zipfile, glob, os
p = glob.glob('/data/workspace/.rustool/*.whl')[0]
z = zipfile.ZipFile(p)
n = [x for x in z.namelist() if x.endswith('/scripts/rustup')][0]
open('/data/workspace/.rustool/rustup-init','wb').write(z.read(n))
os.chmod('/data/workspace/.rustool/rustup-init', 0o755)
PY
export RUSTUP_DIST_SERVER=https://mirrors.cloud.tencent.com/rustup
export RUSTUP_UPDATE_ROOT=https://mirrors.cloud.tencent.com/rustup/rustup
export CARGO_HOME=/data/workspace/.cargo
export RUSTUP_HOME=/data/workspace/.rustup
/data/workspace/.rustool/rustup-init -y --profile minimal --default-toolchain stable --no-modify-path
```

```bash
cd ffmpeg-client-rs
cargo build                       # 库 + CLI
cargo test                        # 55 个测试（3 内置 + 24 集成 + 28 云端，含真跑 FFmpeg）
cargo run --example demo          # 40 个端到端用例，不需要 API Key
./target/debug/ffmpeg-client --capabilities
```

产物落在 `target/debug/`，`cargo build --release` 出优化版。

---

## CLI

```bash
BIN=./target/debug/ffmpeg-client

$BIN "把音频做成 720p 黑底视频，第 1 秒打关键帧" \
    --media voice.mp3 --workspace ./ws --dry-run       # 只看命令
$BIN "画面旋转 90 度" --media in.mp4 --workspace ./ws --json
$BIN "加个背景音乐 bgm.mp3，音量归一化到 -16 LUFS" \
    --media in.mp4 --media bgm.mp3 --workspace ./ws
$BIN --capabilities               # 本机 + 云端两张清单（加 --json 输出 JSON）
$BIN --voice --media in.mp4 --workspace ./ws --dry-run
$BIN --voice-file cmd.wav --media in.mp4 --workspace ./ws --dry-run --json
# 会话 JSON 与 Python `Session` 对等；桌面窗口：
# python3 -m ffmpeg_client.session_app --workspace ./ws --desktop

# v0.1.0 双模：mock 是本地链路桩，不联网 / 不要 Key；none（默认）是纯本地
$BIN "把这个视频超分增强到 1080p" \
    --media in.mp4 --workspace ./ws --cloud-provider mock --json
$BIN "把这个视频超分增强到 1080p" \
    --media in.mp4 --workspace ./ws --backend local --dry-run
```

选项：`--workspace` `--media`（可重复） `--dry-run` `--llm` `--model` `--base-url`
`--api-key` `--json` `--capabilities` `--cloud-provider none|mock` `--backend local|cloud|auto`
`--voice` `--voice-file`。

`--voice` / `--voice-file` 会先把声音识别成文字，再做项目口令纠错，然后走原来的自然语言入口。
工作区 `config.json` 可设 `asr_bin` / `asr_model_dir` / `asr_language` / `audio_device`（`--voice` 的麦克风，Windows 留空时自动选第一个）；`asr_bin` 为空时默认 `funasr-mnn`。`asr_model_dir` 应指向含 `model.mnn` / `am.mvn` / `tokens.json` 的目录。
纠错只改高置信近音和命令数字，例如「画面旋装九十度」→「画面旋转90度」；改不动就保留原文。

`--json` 输出含 `ok` / `status` / `backend` / `task` / `recognized` / `unsupported` /
`outputs` / `validation` / `keyframes` / `command`，可直接喂给上层 Agent。

**五种状态**（与 Python 版一致）：

| status | 含义 | ok |
|---|---|---|
| `ok` | 命令已生成 / 产物已落盘（本地或云端） | `true` |
| `unsupported` | 需求明确超出边界（实时推流、AI 补帧…） | `false` |
| `unrecognized` | 命中关键词但离线规则版没解析出字段，**未执行** | `false` |
| `cloud_unavailable` | 云端专属能力但没配 provider；**未静默降级** | `false` |
| `error` | 编译、FFmpeg 或云端任务失败 | `false` |

---

## 作为库接入

```rust
use ffmpeg_client::*;

// 离线规则版（无 API Key）
let mut client = FFmpegClient::offline("./workspace");
client.add_media("in.mp4", None)?;
let r = client.chat("画面旋转 90 度", false, "");
println!("{}", r.summary());
println!("{:?}", r.keyframes);

// 两阶段确认：先出 Plan，人确认后再执行
let plan = client.plan_only("把两段视频拼接", "")?;
println!("{}", plan.to_json().pretty());
let r = client.execute(&plan, false);

// 上层自己解析自然语言 / 复用改写 Plan 时用这个入口
let r = client.chat_with_plan(&plan, false);
```

**接真实 LLM**（任意 OpenAI-compatible 端点）：

```rust
use ffmpeg_client::llm::OpenAIPlanner;
let planner = OpenAIPlanner {
    model: "qwen-plus".into(),
    api_key: "sk-...".into(),
    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
};
let client = FFmpegClient::new("./workspace", Some(Box::new(planner)));
```

或设 `OPENAI_API_KEY` / `OPENAI_BASE_URL` / `OPENAI_MODEL` 后用
`FFmpegClient::new(ws, None)`，`planner_from_env()` 有 Key 就接 LLM、没有就降级
`RulePlanner`。DeepSeek / Qwen / vLLM / Ollama 的兼容端点都能填 `base_url`。

> `OpenAIPlanner` 用 `curl -sS --max-time 90` 发请求，这是零 crate 依赖的取舍；
> 离线 `RulePlanner` 和手写 Plan 路径完全不需要 curl，也不需要网络。

---

## v0.1.0 双模后端（Rust 特有实现）

与 Python 版语义完全对等，但用 trait + `Box<dyn>` 实现，**仍然零 crate**：
`tasks.rs` 只用了 `std::fs` / `std::process::Command` / `std::time` / `AtomicU64`。

### 6 类云端专属能力

`super_resolution` / `erase_subtitle` / `asr_subtitles` / `separate_voice` /
`highlights` / `remove_background`，定义在 `schema.rs::CLOUD_CAPABILITIES`。
命中它们时 `detect_unsupported_routed()` 会把「AI 视频增强 / 语音识别生成字幕」
从硬拒绝里摘掉改走云端路由；**AI 补帧 / 插帧、实时推流、多轨时间线仍硬拒绝**。

### Plan 三个新字段

```rust
Plan {
    backend: "auto".into(),                  // local（默认）| cloud | auto
    cloud_op: Some("super_resolution".into()),
    cloud_params: vec![("resolution".into(), jstr("1080p"))],
    ..Default::default()
}
```

`validate()` 挡住 `local` 带 `cloud_op`、`cloud` 不带 `cloud_op`、未知 op / backend。
`chat_with_backend(text, dry_run, revision, Some("local"))` 会连带清掉 `cloud_op`。

### CloudProvider trait

```rust
pub trait CloudProvider {
    fn name(&self) -> String;
    fn available(&self) -> bool;
    fn submit(&self, op: &str, params: &Json, inputs: &[String],
              output: &str) -> Result<TaskRecord, String>;
    fn poll(&self, task_id: &str) -> Result<TaskRecord, String>;
    fn fetch(&self, task_id: &str, target: Option<&str>) -> Result<TaskRecord, String>;
}
```

真实 provider 实现这五个方法即可插进来：`TaskRunner::new(Box::new(provider),
poll_interval, timeout_s)` 负责 `submit → poll → fetch` 一次跑完，超时明确 `failed`。
`TaskRecord` 与 Python 版逐字段对等，落在 `workspace/_tasks/<task_id>/task.json`。

### 工厂与链路桩

```rust
// 不联网、不要 Key，真跑通整条链路；产物是本机近似转码，不是真实 AI 结果
let mut c = FFmpegClient::mock_cloud("./ws", 0.15);
c.add_media("in.mp4", None)?;
let r = c.chat("语音转字幕，生成 SRT", false, "");
assert_eq!(r.backend, "cloud");
println!("{:?}", r.task);   // state=succeeded / poll_count / task_id

// 或显式注入自己的 provider
let c = FFmpegClient::with_cloud("./ws", None, Box::new(MyProvider::new()), 0.2, 900.0);

// 分步：上层 Agent 自己盯轮询
let rec = c.submit_task(&plan)?;
let rec = c.poll_task(&rec.task_id)?;
let rec = c.fetch_task(&rec.task_id, Some("clean.mp4"))?;
```

`MockCloudProvider` 用时间戳推进状态，`materialize()` 调本机 FFmpeg 生成近似产物，
warning 里会写明「不是真实云端 AI 结果」。

### 绝不静默降级

```rust
let c = FFmpegClient::offline("./ws");            // 没注入 provider
let r = c.chat("把这个视频超分增强到 1080p", false, "");
// r.status == "cloud_unavailable"，r.ok == false，r.outputs.is_empty()
// r.warnings 含「未静默降级为本地」，不会偷偷用 scale 冒充超分
```

凭据只走环境变量；`task_id` 校验前缀、`fetch` 只取文件名锁在 workspace 内。

---

## v0.1.0 云端语义透传（Rust 实现）

与 Python 版语义对等。**云端不需要懂中文**，它拿的是 `cloud_op` + 参数；
自然语言理解留在本地 Planner。但只填 `resolution` 会丢掉「剪 3 个 15 秒高光、
偏燃向」里的条数 / 时长 / 风格，这版补齐：

```rust
let r = c.chat("剪 3 个 15 秒高光，偏燃向，做成竖屏", false, "");
let p = r.task.unwrap().get("params").unwrap().clone();
// prompt / notes / clip_count=3 / clip_duration_s=15 / style=energetic / aspect_ratio=9:16
```

`schema.rs::capture_cloud_context(text, notes, cloud_op)` 用 `scan_numbers()`
（ASCII 数字扫描，UTF-8 安全）与子串匹配捕获 `prompt` / `notes` / `clip_count` /
`clip_duration_s` / `style` / `style_raw` / `aspect_ratio` / `resolution` / `version`，
以及按 op 专属的 `stem` / `language` / `target`。返回 `Vec<(String, Json)>`，
由 `merge_cloud_params(&auto, &explicit)` 合并——**显式值优先，重复调用幂等**。

覆盖全部入口：`chat_with_backend()`、`chat_with_plan()`、`submit_task()`、
`run_task()` 都调 `FFmpegClient::ensure_cloud_context()`，
所以返回的 `plan.cloud_params` 与 `TaskRecord.params` 完全一致。
手写 Plan 没有原文时只补 `notes`，**不会伪造 `prompt`**。

`SYSTEM_PROMPT` 加了第 25 条、`TOOL_SCHEMA` 给 `cloud_params` 加了字段说明、
few-shot 增了一例高光智剪；`detect_cloud_op()` 也补上了
「剪 3 个 15 秒高光」这类口语说法（纯子串匹配，不引正则 crate）。

> 边界：风格词表是固定映射，开放式描述不会被翻成标签，但**原文始终在 `prompt` 里**；
> `cloud_params` 仍是透传容器，取值合法性由 provider 负责。

---

## 架构

```
自然语言 + 素材信息（duration/分辨率/rotation/HDR/字幕流…）
      │  Planner trait（OpenAIPlanner / RulePlanner）
      │  ← 共用 CAPABILITIES + CLOUD_CAPABILITIES + UNSUPPORTED_HINTS
      ▼
   Plan（受约束的结构体，不是命令行；带 backend / cloud_op）
      │  validate()：backend 一致性 + 数值/引用越界
      ├──────────── backend=local ───────────┐
      │                                      ▼
      │                 compile_plan() 白名单编译 → Vec<Vec<String>>（1 或 2 条）
      │                                      │  std::process::Command（shell=False 等价）
      │                                      ▼
      │             产物 + 命令 + 实测 I 帧 + verify_output() 回读校验
      │
      └── backend=cloud/auto ── CloudProvider.submit → poll → fetch
                                 │  TaskRecord（task_id / state / poll_count）
                                 ▼
                   产物 + 任务快照 + 显式 warning（无 provider 直接 cloud_unavailable）
```

**LLM 永远不直接输出 ffmpeg 命令**，它只填 Plan 字段；命令由编译器生成。
`SYSTEM_PROMPT` / `TOOL_SCHEMA`（function calling）/ 12 组 few-shot 都在 `src/llm.rs`。

### 目录

| 文件 | 职责 |
|---|---|
| `src/json.rs` | 迷你 JSON：解析、美化/紧凑序列化、代码块提取 |
| `src/schema.rs` | Plan 全量结构体 ↔ JSON 宽松互转、`validate()`、本机/云端能力清单、拒绝清单 |
| `src/runner.rs` | ffprobe 探测、受控执行、关键帧回读、产物校验、硬件编码器真编一帧探测 |
| `src/compiler.rs` | Plan → argv，安全边界、全部滤镜链、字幕平移、多输出、HLS/2-pass |
| `src/tasks.rs` | `CloudProvider` trait、`TaskRecord`、`TaskRunner`、`MockCloudProvider` |
| `src/llm.rs` | Planner trait、规则版意图解析、OpenAI 兼容接入 |
| `src/client.rs` | 统一门面、五态结果、云端路由 / 分步任务、dry-run、多产物校验 |
| `src/lib.rs` / `src/main.rs` | 库导出 / CLI |
| `examples/demo.rs` | 40 个端到端用例 |
| `tests/integration.rs` | 24 个集成测试 |
| `tests/cloud.rs` | 28 个双模后端 / 异步任务 / 语义透传测试 |

---

## 能力（本机 25 类 + 云端 6 类，与 Python 版逐项对等）

音频配画面 / 波形频谱 · 时间裁剪与多段拼接 · xfade 转场 · 变速 0.25~4x ·
倒放 · 字幕烧录/独立字幕轨/时间对齐 · 缩放（fit/fill/stretch/none/blur）·
空间裁剪 · 旋转翻转 + 按 ffprobe rotation 自动转正 · 基础调色 · 画面文字 ·
图片水印 · 位移动画关键帧 · 竖屏模糊背景 · 降噪锐化 ·
多轨混音/背景音乐 · 响度归一化 · 黑场淡入淡出 ·
画质档/crf/码率/体积上限/tune · 19 种容器 · 多输出多码率 · HLS 切片 ·
2-pass · 硬件编码自动回退 · 图片序列 · 封面帧 · 元数据/章节/封面 ·
编码 I 帧强制 · `custom_filtergraph` 受校验逃生口。

**云端专属 6 类**（需 `backend=auto/cloud` + `cloud_op` + provider）：
超分 / 画质增强、硬字幕擦除、语音转写 SRT、人声分离、高光智剪、图像抠图。
定义在 `schema.rs::CLOUD_CAPABILITIES`，走 `CloudProvider.submit→poll→fetch`。

**明确不支持（连云端也不做，命中即显式拒绝）**：多轨时间线工程、实时推流、
运动追踪、集群转码、曲线动画编辑器、AI 补帧 / 插帧。

> v0.1.0 起「语音识别生成字幕」「AI 视频增强（超分 / 画质修复）」不再是硬拒绝，
> 而是路由到云端能力；没配 provider 时返回 `cloud_unavailable`，见双模章节。

完整字段语义见 `src/llm.rs::SYSTEM_PROMPT`，两张机器可读清单用
`client.capabilities()` / `client.cloud_capabilities()` 或 CLI `--capabilities --json`。

---

## 安全边界

- LLM 只输出结构化 Plan，命令由 `compiler.rs` 生成；
- 全程 `std::process::Command`（argv 列表），不拼 shell 字符串；
- 所有路径 `canonicalize()` 后必须落在 workspace 内，滤镜内路径额外转义；
- **编译期拒绝输出覆盖输入素材**（FFmpeg 不支持 in-place 编辑）；
- `custom_filtergraph` 逐段过 77 个滤镜白名单，禁止 `; [ ] $ \` | & < >`
  （不能另起链、不能自造标签劫持已有标签），参数字符集受限，
  `file=` / `fontfile=` 只能引用工作区内已存在文件；
- `drawtext` 文本写进 `_text_*.txt` 由 `textfile=` 读取，不把用户输入拼进滤镜表达式；
- 动画关键帧表达式走 26 个标识符白名单，`system(...)` 之类会被拒；
- crf / fps / 分辨率 / 时长 / speed / GOP / crop / 码率 / 体积 / 透明度 /
  字幕偏移 / 旋转角度 / LUFS / eq / 字号 / 倒放时长都有范围与格式校验；
- `dry_run` 只出命令不执行（云端 dry-run 只出任务契约、不提交）；输出统一带 `-t` 上限；
- **云端能力绝不静默降级**：没配 `CloudProvider` 一律 `cloud_unavailable`，
  `ok=false` 且无产物，不会偷偷用 `scale` 冒充超分；
- `validate()` 挡住 `local` 带 `cloud_op`、`cloud` 不带 `cloud_op` 等不一致组合；
  `task_id` 校验前缀与路径分隔符，`fetch` 只取文件名锁在 workspace 内；
- 凭据只走环境变量，不写进 Plan / `cloud_params` / 任务文件；
- 字幕平移、文字、2-pass 日志等内部文件以 `_` 开头，不会被 `discover()` 当成新素材。

---

## 已验证结果

| 项目 | 结果 |
|---|---|
| `cargo test` | **55 个测试全过**（3 内置单测 + 24 集成 + 28 云端） |
| `cargo run --example demo` | **40/40 用例真跑 FFmpeg 落盘** |
| Python 版回归 | 95 单测 + 33/33 demo 全过 |

`examples/demo.rs` 分五段：
- A 段 20 项手写 Plan：BGM 混音+响度、旋转翻转、淡入淡出、文字+调色、倒放、
  封面帧、图片序列、竖屏模糊背景、多输出、HLS、2-pass、硬件回退、元数据/章节/封面、
  自定义滤镜、自动 rotation、字幕平移、快进缩放、强制 I 帧；
- B 段 10 句自然语言：混音、旋转、调色、倒放、淡入淡出、封面帧、模糊背景、
  HLS、降噪、快进，全部 `status=ok`；
- C 段 P0 诚实性：实时推流 → `unsupported`、`GOP 调成 30` → `unrecognized`，
  两者 `ok=false` 且不生成产物；
- D 段 v0.1.0 双模：云端超分 / 语音转字幕 / 人声分离三项真跑
  `submit→poll→fetch`（`state=succeeded`、`poll_count≥1`、产物落盘）、
  无 provider → `cloud_unavailable`、`backend` 强制本地退回 FFmpeg、
  云端 dry-run 不提交，共 6 项全过；
- E 段 v0.1.0 语义透传：自然语言「剪 3 个 15 秒高光，偏燃向，做成竖屏」的
  `prompt` / 条数 / 时长 / 风格 / 画幅完整进 `task.params`；
  手写 Plan 只带 `notes`、不编造 `prompt`，共 2 项全过。

`tests/cloud.rs` 的 28 项覆盖：v0.1.0 的 16 项（云端能力识别、路由版拒绝、
backend 一致性、Plan / `TaskRecord` JSON 往返、无 provider 显式拒绝、全链路与分步调用、
轮询超时 `failed`、dry-run 不提交、`to_json()` 含 `backend`/`task`、本地能力无回归），
以及 v0.1.0 新增的 12 项（原文 / 说明捕获、条数中文数字、时长语境判别、
分辨率不误判、按 op 的 stem / language / target、显式值优先、
chat 全参数透传、dry-run 契约、手写 Plan 兜底、本地 Plan 不受影响）。

集成测试里还有一个真跑用例：音频配黑底 + 强制 I 帧，ffprobe 回读
`keyframes=[0.0, 1.0]`，产物校验 `issues=[]`。
另有 `shift_subtitle` 测试确认中文 SRT 平移后UTF-8不损坏、时间戳正确。

---

## 与 Python 版的差异（诚实清单）

**语义对等，实现取舍不同**：

| 维度 | Python 版 | Rust 版 |
|---|---|---|
| 依赖 | 零第三方（接 LLM 用 `openai>=1`） | 零 crate（接 LLM 用系统 `curl`） |
| JSON | 标准库 `json` | 手写 `src/json.rs` |
| 意图解析 | 正则 | 子串匹配 + 数字扫描（`0~3 秒` 这类区间两种实现语义一致） |
| 类型 | dataclass + 动态 `from_dict` | 静态结构体 + 宽松 `from_json`（多余字段同样忽略） |
| 执行 | `subprocess.run(shell=False)` | `std::process::Command`（等价） |
| 编码 | 字符串直接拼 | `String` 拼接 + UTF-8 边界处理（`shift_subtitle` 逐字符而非逐字节） |
| 测试数 | 95 单测 + 33 demo | 55 测试 + 40 demo（断言粒度不同，覆盖同一批能力） |
| 云端后端 | `CloudProvider` ABC + `tasks.py` | `CloudProvider` trait + `tasks.rs`（`Box<dyn>`） |
| 任务参数 | `dict[str, Any]` | `Vec<(String, Json)>` 保序列表 → `params_obj()` |

**Rust 版额外补的一处边界**：编译期检查「输出路径 == 输入素材路径」并报错。
Python 版靠 FFmpeg 自己在运行时拒绝 in-place 编辑，Rust 版提前挡住。

**两版共同的已知边界**：
- 仍不是 FFmpeg 全能力镜像，是「高频意图 → 安全渲染」的编排器；
- **云端只提供架构与链路桩，不含真实 provider**：6 类 `cloud_op` 的契约、
  `TaskRecord`、显式拒绝都齐了，接哪个服务 / 鉴权 / 计费由自己的 `CloudProvider` 决定；
- `MockCloudProvider` 产物是本机 FFmpeg **近似转码**（超分=lanczos+unsharp、
  ASR=占位 SRT），不是真实 AI 结果，warning 里写明，别拿它评估画质；
- 任务状态落在本地 `_tasks/` 文件，不是分布式队列；重启可续轮询，不做多机协调；
- `cloud_params` 是透传容器，Client 只校验它是对象，取值由 provider 负责；
  v0.1.0 会自动补 `prompt` / `notes` 与可确定的语义字段，但风格词表是固定映射，
  开放式描述不会被翻成标签（原文仍完整保留在 `prompt` 里）；
- `xfade` 转场时音轨仍是硬切 `concat`（会 warning）；
- `loudnorm` 单趟、精度不如双趟；`amix` 会归一化，靠各轨 `volume` 调平衡；
- `reverse` 整段解码进内存，>60s 会被拒；`2-pass` 只支持单输出；
- `-fs` 是尽力而为上限，达到后可能截断；GIF 未用 `palettegen`；
- 关键帧动画仍只能线性插值；`custom_filtergraph` 只允许线性滤镜链；
- 离线 `RulePlanner` 是关键词兜底，说法太绕会返回 `unrecognized`，
  生产建议接 `OpenAIPlanner` 或手写 Plan 走 `chat_with_plan()`；
- `visualize.enabled` 时 `segments`/`timeline` 跳过，可视化与拼接互斥。

---

## 加新能力

三处互不耦合，各改几行：

1. `src/schema.rs`：结构体加字段 + `to_json()` / `from_json()` + `validate()` 范围校验；
2. `src/compiler.rs`：白名单 / 滤镜链构造；
3. `src/llm.rs`：`SYSTEM_PROMPT` 加一句语义、`TOOL_SCHEMA` 加属性、few-shot 加一例、
   规则版加一段解析。

真正的曲线动画 / 多轨时间线 / 实时推流，建议把 Client 当渲染后端，
上层接 MLT、MoviePy 或 Remotion。
