# ffmpeg-llm v0.3.2

这一版加入语音口令、可持续剪辑会话，以及 Rust / Python 分开的三端完整包。

## 主要变化

- 支持 `--voice` / `--voice-file` 语音口令，默认识别 Paraformer-small，并对项目指令做高置信纠错
- 新增持续剪辑会话和桌面窗口：可连续修改、修复上一版、撤销
- Windows 默认规划走本机 Ollama：`http://127.0.0.1:11434/v1`，模型 `qwen2.5:7b`，无需 API Key
- GitHub 发布 Rust / Python 分开的三端完整包，解压到本地就能用
- Python 完整包是脚本压缩包，需要本机 Python 3；Rust 完整包是命令行客户端，不带 Python 脚本
- 完整包内附带全功能 FFmpeg / FFprobe，覆盖字幕烧录、文字叠加等精简构建经常缺少的能力
- 完整包内附 `README.md`，说明安装、用法、能力范围和明确不支持的事项
- 完整包内置已链接 MNN 的 `funasr-mnn` 与 Paraformer-small 模型，解压后可直接用语音口令
- Paraformer-small 的 MNN 模型由 GitHub 转换，并保存为备用 Release `asr-paraformer-small`
- 修复 Windows 和 Linux 完整包的构建问题，三端打包前都会实际跑一次语音识别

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
