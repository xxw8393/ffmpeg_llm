# ffmpeg-llm v0.3.3

这一版改进了 `--voice` 语音口令的麦克风选择和录音。

## 主要变化

- 可以在 `workspace/config.json` 的 `audio_device` 里指定麦克风，环境变量 `FFMPEG_AUDIO_DEVICE` 可临时覆盖
- Windows 未指定麦克风时，自动使用找到的第一个麦克风
- 修复录音失败时会再次执行上一次语音口令的问题
- 避免长时间录音因日志缓冲写满而卡住
- 支持读取带 BOM 的 `config.json`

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
