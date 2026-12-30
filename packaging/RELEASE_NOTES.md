# ffmpeg-llm v0.3.0

这一版加入语音口令、可持续剪辑会话，以及面向 Windows 的完整包。

## 主要变化

- 支持 `--voice` / `--voice-file` 语音口令，默认识别 Paraformer-small，并对项目指令做高置信纠错
- 新增持续剪辑会话和桌面窗口：可连续修改、修复上一版、撤销
- Windows 默认规划走本机 Ollama：`http://127.0.0.1:11434/v1`，模型 `qwen2.5:7b`，无需 API Key
- GitHub 发布 Windows 完整包 `ffmpeg-llm-windows-x86_64-full.zip`
- 包内附带 Gyan **full** 构建的 `ffmpeg.exe` / `ffprobe.exe`，覆盖字幕烧录、文字叠加等精简构建经常缺少的能力
- 完整包内附 `README.md`，说明安装、用法、能力范围和明确不支持的事项

## 使用前

1. 安装并启动 Ollama，执行 `ollama pull qwen2.5:7b`
2. 会话窗口需要本机 Python 3
3. 解压后先看包里的 `README.md`

## 产物

- `ffmpeg-llm-windows-x86_64-full.zip`：Windows 完整包
- `ffmpeg-client-windows-x86_64-with-ffmpeg.zip`：客户端 + 全功能 FFmpeg
- `ffmpeg-client-windows-x86_64.exe`：仅客户端，需自备 FFmpeg
- `ffmpeg-client-linux-x86_64` / `ffmpeg-client-macos-arm64`：其他平台轻量二进制
