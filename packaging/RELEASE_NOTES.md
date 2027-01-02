# ffmpeg-llm v0.3.4

这一版完成了 **`rea-video` 双版合入、闭环质检、`--auto-heal` 自愈、本地低内存 `funasr-mnn` 端到端跑通与双 VAD 级联准备**。

## 主要变化

- **本地 ASR / `funasr-mnn` 端到端打通**：
  - 使用中文 **Paraformer-small** W8 权值量化（`model.mnn` 实际仅 **69 MB**），运行时启用 `MNN::BackendConfig::Memory_Low`（`memory=2`）与 `-DMNN_LOW_MEMORY=ON`
  - CI 已跑通真实 `testdata/cmd.wav` 推理验收
  - `decode.cpp` 新增 `split_sentences`（按中英文标点与 UTF-8 长度切分为多条 SRT cue）和 `merge_vad_segments`（±120ms 缓冲、≤300ms 合并）
  - CI 同步新增 **FSMN-VAD**（~2.79 MB）与 **Silero VAD**（~3.00 MB）`.mnn` 转换选项
- **分析层 × 渲染层闭环**：
  - 合入 `rea-video-py` / `rea-video-rs`（含 `viewrec`、`pipeline` 与技术方案文档）
  - Rust & Python 双版新增 `plan-diff`（对比 `Plan` 与 `breakdown.json` 镜头数/时长/切点偏差）和三段式 Markdown 质检报告（`render_audit_markdown`）
  - Rust CLI 新增 `--plan-diff <plan.json> <breakdown.json>` 与 `--audit <plan.json> <breakdown.json>`
- **体验与稳定性**：
  - Rust & Python 双版 CLI 新增 `--auto-heal`（FFmpeg 失败时带 `stderr_tail` 自动重试 1 次）
  - Rust CLI 启动自动加载 `<workspace>/config.json`（`UserConfig` 默认值自动生效，显式参数优先）
  - 新增 `format_progress_line`（`-progress pipe:1` 百分比/速度格式化）
  - 保留 v0.3.3 的 `--voice` 麦克风选择与录音稳定性改进

## 使用前

1. Windows 先安装并启动 Ollama，执行 `ollama pull qwen2.5:7b`
2. Python 完整包需要本机 Python 3
3. 解压后先看包里的 `README.md`

## 产物

- `ffmpeg-llm-rust-windows-x86_64-full.zip`：Windows Rust 完整包
- `ffmpeg-llm-rust-macos-arm64-full.tar.gz`：macOS Rust 完整包
- `ffmpeg-llm-rust-linux-x86_64-full.tar.gz`：Linux Rust 完整包
- `ffmpeg-llm-py-windows-x86_64-full.zip`：Windows Python 脚本完整包
- `ffmpeg-llm-py-macos-arm64-full.tar.gz`：macOS Python 脚本完整包
- `ffmpeg-llm-py-linux-x86_64-full.tar.gz`：Linux Python 脚本完整包
- `ffmpeg-client-windows-x86_64-with-ffmpeg.zip`：Rust 客户端 + 全功能 FFmpeg
- `ffmpeg-client-windows-x86_64.exe`：仅 Rust 客户端，需自备 FFmpeg
- `ffmpeg-client-linux-x86_64` / `ffmpeg-client-macos-arm64`：其他平台轻量二进制
