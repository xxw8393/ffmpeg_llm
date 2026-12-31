# FFmpeg Client — Python / Rust 双版本

用自然语言驱动 FFmpeg：LLM 只输出**结构化编辑计划**，白名单编译器把它变成
受控的 `ffmpeg argv`，执行后回读产物校验；**不会就说不会**，超出边界的需求显式拒绝。

当前版本 `0.3.3`。两个目录是**逐能力对等实现**，同一套 Plan 语义、同一套安全边界、
同一套五态结果、同一套双模后端：

| 目录 | 语言 | 依赖 | 测试 | 演示 |
|---|---|---|---|---|
| `ffmpeg-client-py/` | Python 3.10+ | 零第三方（接 LLM 用 `openai>=1`） | 95 单测 | 33 用例 |
| `ffmpeg-client-rs/` | Rust 1.99+ | **零 crate**（接 LLM 借系统 `curl`） | 55 测试 | 40 用例 |

两版能力规模完全一致：**25 类本机能力 + 6 类云端专属能力 / 19 种容器 /
77 个逃生口白名单滤镜 / 45 个 Output 字段 / 可插拔双模后端**。
同一句自然语言在两版里会得到语义等价的 Plan、状态与结果。

---

## 怎么选

- **要快速接进 Python Agent / 改两行就加能力** → `ffmpeg-client-py/`
- **要单二进制分发、无 Python 运行时、静态类型约束** → `ffmpeg-client-rs/`
- 两版都能 `--dry-run` 只出命令、`--json` 输出结构化结果、`--capabilities`
  打印两张机器可读能力清单，适合当同一个上层 Agent 的可替换后端。

Rust 版在受限网络（crates.io 403）下依然能构建：它不依赖任何 crate，
JSON、HTTP、CLI、任务层全用标准库实现。

---

## 30 秒跑起来

从源码跑时，系统需要先装 `ffmpeg` / `ffprobe`。Windows 完整包已自带全功能 FFmpeg。
两版默认**纯本地、零网络、零 Key**。Windows 完整包默认走本机 Ollama。

```bash
# Python 版
cd ffmpeg-client-py
python -m unittest discover -s tests -v       # 95 个
python examples/demo.py                       # 33/33

# Rust 版（工具链安装命令见 ffmpeg-client-rs/README.md）
cd ../ffmpeg-client-rs
cargo test                                    # 55 个
cargo run --example demo                      # 40/40
./target/debug/ffmpeg-client --capabilities
```

CLI 用法两版一致：

```bash
# Python
python -m ffmpeg_client.cli "画面旋转 90 度" --media in.mp4 --workspace ./ws --dry-run
# Rust
./target/debug/ffmpeg-client "画面旋转 90 度" --media in.mp4 --workspace ./ws --dry-run
```

接真实 LLM：两版都读 `FFMPEG_LLM_API_KEY` / `FFMPEG_LLM_BASE_URL` / `FFMPEG_LLM_MODEL`（兼容 `OPENAI_*`），
任意 OpenAI-compatible 端点（Qwen / DeepSeek / vLLM / Ollama / LM Studio）都能填 `base_url`。
**本地模型无需 API Key**：只要传入 `--base-url` 或设置 `FFMPEG_LLM_BASE_URL` 即自动启用 `OpenAIPlanner`（Rust 仅在 `api_key` 非空时附带 `Authorization` 头）。
没配模型时自动降级到离线规则版。

```bash
# macOS（oMLX，无 Key）
ffmpeg-client "画面旋转 90 度，响度归一化到 -16 LUFS" \
    --media in.mp4 --base-url http://127.0.0.1:8000/v1 --model <你的模型名> --dry-run

# Windows（Ollama，无 Key）
ffmpeg-client.exe "画面旋转 90 度，响度归一化到 -16 LUFS" \
    --media in.mp4 --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b --dry-run

# JSON 多步 Pipeline（支持 { "steps": [...] } 或 [...]，"$prev" 自动衔接上一步产物）
ffmpeg-client --pipeline flow.json --workspace ./ws --media in.mp4 --dry-run --json

# 语音口令：麦克风录一句（按回车结束），或直接给音频文件
ffmpeg-client --voice --media in.mp4 --workspace ./ws --dry-run
ffmpeg-client --voice-file cmd.wav --media in.mp4 --workspace ./ws --dry-run --json

# 指令式桌面会话：拖入素材后连续打字或说话
python -m ffmpeg_client.session_app --workspace ./ws --desktop
```

---

## 本次新增核心能力（双版本对等）

- **JSON 多步 Pipeline 驱动**：两版均新增 `PipelineResult`、`run_pipeline` / `run_pipeline_json` 与 CLI `--pipeline <file>`；支持 `{ "steps": [Plan, ...] }` 或 `[Plan, ...]`，后续步骤 `sources[0].path` 为空或为 `"$prev"` 时自动衔接上一步主产物，任一步失败/不支持/云端不可用即短路返回。
- **无 Key 本地模型链路**：两版均支持 `FFMPEG_LLM_*` 环境变量与 `OpenAIPlanner.local(base_url, model)`；CLI 只要传 `--base-url` 即自动切换 `OpenAIPlanner`，适配 Ollama / LM Studio / vLLM。
- **三端打包与 CI 发布**：`ffmpeg-client-rs/scripts/build.sh`（Linux / macOS）、`build.ps1`（Windows）以及仓库根 `.github/workflows/build.yml`（矩阵编译 `windows-latest` / `ubuntu-latest` / `macos-latest`，`v*` tag 自动发布 GitHub Release）。CI 下载全功能 FFmpeg，分别产出 Rust / Python 的三端完整包；Windows 默认规划走本机 Ollama `http://127.0.0.1:11434/v1` / `qwen2.5:7b`。完整包内有面向最终用户的 `README.md`。

---

## 三端完整包

Rust 版和 Python 版分开打包。给最终用户的是 GitHub Release / Actions 产物，解压到本地就能用。

Python 版是脚本压缩包：里面是 `ffmpeg_client` 源码，需要本机 Python 3。Rust 版是单文件客户端，不带 Python 脚本。

Rust 完整包：

- Windows：`ffmpeg-llm-rust-windows-x86_64-full.zip`
- macOS：`ffmpeg-llm-rust-macos-arm64-full.tar.gz`
- Linux：`ffmpeg-llm-rust-linux-x86_64-full.tar.gz`

Python 完整包：

- Windows：`ffmpeg-llm-py-windows-x86_64-full.zip`
- macOS：`ffmpeg-llm-py-macos-arm64-full.tar.gz`
- Linux：`ffmpeg-llm-py-linux-x86_64-full.tar.gz`

每个完整包都带齐全功能 FFmpeg / FFprobe、已链接 MNN 的 `funasr-mnn`，以及 Paraformer-small 的 `model.mnn` / `am.mvn` / `tokens.json`。Python 包另外带会话窗口脚本。

MNN 模型由 GitHub Actions 转换，并保存在备用 Release `asr-paraformer-small`，不必把大模型文件放进 git。

Windows：

1. 安装并启动 [Ollama](https://ollama.com)，执行 `ollama pull qwen2.5:7b`
2. Python 包还需要本机 Python 3
3. 解压后先看包内 `README.md`。Rust 包用 `ffmpeg-client.bat`，Python 包用 `start-session.bat`

macOS / Linux：

1. Python 包需要本机 Python 3
2. 解压后先看包内 `README.md`。Rust 包用 `./ffmpeg-client.sh`，Python 包用 `./start-session.sh`
3. 文字口令默认可直接用；要更自然的理解再接本机 Ollama 或 oMLX

Ollama 和 `qwen2.5:7b` 不打进压缩包，需要在本机安装。

---

## 结果状态（两版一致）

| status | 含义 | ok |
|---|---|---|
| `ok` | 命令已生成 / 产物已落盘（本地或云端） | `true` |
| `unsupported` | 明确超出边界（实时推流、AI 补帧、多轨时间线…） | `false` |
| `unrecognized` | 命中关键词但没解析出字段，**未执行** | `false` |
| `cloud_unavailable` | 云端专属能力但没配 provider；**未静默降级** | `false` |
| `error` | 编译、FFmpeg 或云端任务失败 | `false` |

结果还带 `backend`（`local` / `cloud`）与 `task`（云端任务快照）。
产物回读会核对时长 / 分辨率 / 帧率 / 音轨，偏差进 `validation[].issues`。

---

## 能力速览

**本机 25 类**：音频配画面与波形频谱 · 裁剪 / 多段拼接 / xfade / 变速 / 倒放 ·
字幕烧录 / 独立字幕轨 / 时间对齐 · 缩放四模式 / 空间裁剪 / 竖屏模糊背景 ·
旋转翻转 + 按 rotation 自动转正 · 调色 / 文字 / 水印 / 动画关键帧 ·
BGM 混音 / 响度归一化 / 淡入淡出 · 画质档 / crf / 码率 / 体积上限 ·
19 种容器 / 多输出多码率 / HLS 切片 / 2-pass / 硬件编码自动回退 ·
图片序列 / 封面帧 / 元数据章节封面 · 编码 I 帧 · 受校验的自定义滤镜逃生口。

**云端专属 6 类**（需 `backend=auto/cloud` + `cloud_op` + provider）：
超分 / 画质增强、硬字幕擦除、语音转写 SRT、人声分离、高光智剪、图像抠图。

**明确不支持（连云端也不做）**：多轨时间线工程、实时推流、运动追踪、集群转码、
曲线动画编辑器、AI 补帧 / 插帧。

> v0.1.0 起「语音识别生成字幕」「AI 视频增强」不再是硬拒绝，而是路由到云端；
> 没配 provider 时返回 `cloud_unavailable`，**不会偷偷用本机 `scale` 冒充超分**。

> 它始终不是 FFmpeg 的全能力镜像，而是「自然语言 → 安全渲染」的编排器。
> 复杂时间线建议把 Client 当渲染后端，上层接 MLT / Remotion / MoviePy。

语音口令走同一条自然语言链路：`--voice` / `--voice-file` 先把声音转成文字，再交给原来的 `chat()`。
识别后端读 `<workspace>/config.json` 的 `asr_bin`（默认 PATH 里的 `funasr-mnn`）和 `asr_model_dir`，契约仍是 16kHz 单声道 WAV → `.srt`。
`--voice` 的麦克风写在 `audio_device`（Windows 填设备名，macOS 填编号，Linux 填 PulseAudio 源名）；留空时 Windows 自动选第一个麦克风。环境变量 `FFMPEG_AUDIO_DEVICE` 可临时覆盖。
本仓库的 `funasr-mnn` 会把 16kHz WAV 识别成 `.srt`；`asr_bin` 指向该二进制，`asr_model_dir` 指向含 `model.mnn` / `am.mvn` / `tokens.json` 的目录。
进入规划前会对项目口令做高置信纠错：近音动作词和 `度/秒/倍/%` 前的中文数字会收成规划器能解析的写法，例如「画面旋装九十度」→「画面旋转90度」。

```bash
# 工作区 config.json 示例
{"asr_bin":"/path/to/funasr-mnn/build/funasr-mnn","asr_model_dir":"/path/to/funasr-mnn/models"}
```

---

## v0.1.0 双模后端（两版对等）

FFmpeg 是**处理工具，不是理解工具**。这版抄了 AI MediaKit 那套 `local/cloud`
双模共用参数面的架构，但**不接任何第三方服务**：核心零依赖、零网络、零 Key。

- Plan 加三个字段：`backend`（`local` 默认 / `cloud` / `auto`）、`cloud_op`、
  `cloud_params`。`validate()` 挡住不一致组合，`backend_override="local"` 会连带清掉 `cloud_op`。
- 云端一单常要 3~7 分钟，所以补了 `submit → poll → fetch` 异步任务层：
  Python 是 `CloudProvider` ABC + `tasks.py`，Rust 是 `CloudProvider` trait + `tasks.rs`。
  `TaskRecord` 逐字段对等，落在 `workspace/_tasks/<task_id>/task.json`，重启可续轮询。
- `MockCloudProvider` 是本地链路桩：不联网、不要 Key 就能真跑通整条链路，
  产物是本机 FFmpeg **近似转码**（warning 里写明，不是真实 AI 结果）。
- 真实 provider 实现四/五个方法即可插进来；凭据只走环境变量。

```bash
# Python：mock 是本地链路桩，none（默认）是纯本地
python -m ffmpeg_client.cli "把这个视频超分增强到 1080p" \
    --media in.mp4 --workspace ./ws --cloud-provider mock --json
python -m ffmpeg_client.cli "把这个视频超分增强到 1080p" \
    --media in.mp4 --workspace ./ws --backend local --dry-run

# Rust
./target/debug/ffmpeg-client "把这个视频超分增强到 1080p" \
    --media in.mp4 --workspace ./ws --cloud-provider mock --json
```

> 组合用法：云端出完结果，再把它当素材喂给本地 Plan 做拼接 / 压制 / 格式转换，
> 正好串成一条流水线。

### v0.1.0：云端语义透传

**云端不需要懂中文**——它拿的是 `cloud_op` + 参数，理解留在本地。但只填
`resolution` 会丢掉「剪 3 个 15 秒高光、偏燃向」里的细节。这版两版都补了：
原话（`prompt`）、计划说明（`notes`）与可结构化的 `clip_count` /
`clip_duration_s` / `style` / `aspect_ratio` / `language` / `stem` / `target`
一并进 `cloud_params`，**显式填的值优先**，且幂等覆盖 `chat` / `chat_with_plan` /
`submit_task` / `run_task` / `dry-run` 全部入口；手写 Plan 没有原文时只补 `notes`，
不伪造 `prompt`。开放式风格描述不会被翻成标签，但原文始终在 `prompt` 里，
想自己理解的 provider 直接读它即可。

---

## 安全边界（两版一致）

- LLM 只输出 JSON Plan，命令由编译器生成；全程 argv 列表、`shell=False` 等价，不拼 shell 字符串；
- 路径锁在 workspace 内，滤镜名 / 表达式标识符走白名单，`file=` 只能引用工作区内文件；
- `custom_filtergraph` 是唯一允许模型写滤镜的口子，仍逐段过 77 个白名单；
- **云端绝不静默降级**：没配 provider 一律 `cloud_unavailable`、`ok=false`、无产物；
- `task_id` 校验前缀、`fetch` 只取文件名；`dry-run` 云端只出任务契约不提交；
- 全部数值 / 格式 / 引用越界在 `validate()` 拦掉；产物跑完 ffprobe 回读校验。

---

## 各版详细文档

- `ffmpeg-client-py/README.md`：三问三答、双模后端与接真实 provider、九类常见操作、
  实现取舍、安全边界、已验证结果
- `ffmpeg-client-rs/README.md`：零依赖取舍、工具链安装、库接入与 trait 实现、
  与 Python 版的逐项差异清单

两版都把「加新能力」收敛成三处互不耦合的改动：schema（字段+校验）、
compiler（滤镜链）、llm（提示词+Schema+few-shot+规则解析）。
加新云端能力则只需在 `CLOUD_CAPABILITIES` 注册一项 + 让 provider 支持该 `op`。
