# ffmpeg-llm Windows Rust 完整版

用中文说话或打字，让电脑帮你剪视频、处理音频。  
你说「画面旋转 90 度」「裁掉前 10 秒」「响度归一化到 -16」，软件会先理解成一份安全的编辑计划，再调用本目录自带的全功能 FFmpeg 去执行。

这是 Rust 命令行完整包，不包含 Python 脚本，也不需要安装 Python。会话窗口在 Python 完整包里。

它不是专业多轨剪辑软件，也不会直接让模型去拼任意 `ffmpeg` 命令。

## 开始前

1. 安装并启动 [Ollama](https://ollama.com)
2. 拉取模型：

```bat
ollama pull qwen2.5:7b
```

3. 确认包内已带齐这些文件，解压后即可剪辑和语音口令：
   - `bin\ffmpeg-client.exe`
   - `bin\ffmpeg.exe` / `bin\ffprobe.exe`（Gyan **full** 全功能构建）
   - `bin\funasr-mnn.exe`
   - `asr\models\model.mnn`、`am.mvn`、`tokens.json`

Windows 默认走本机 Ollama：`http://127.0.0.1:11434/v1`，模型 `qwen2.5:7b`。不需要 API Key。

## 怎么用

```bat
ffmpeg-client.bat "画面旋转 90 度" --media in.mp4
ffmpeg-client.bat "裁剪前 10 秒，响度归一化到 -16 LUFS" --media in.mp4
ffmpeg-client.bat --voice --media in.mp4
ffmpeg-client.bat --capabilities
ffmpeg-client.bat --doctor
```

素材和产物都放在 `workspace\` 里。路径不能跳出这个工作区。

## 选择麦克风

`--voice` 默认使用找到的第一个麦克风。想换一个，先查看设备名：

```bat
bin\ffmpeg.exe -list_devices true -f dshow -i dummy
```

再把标有 `(audio)` 的设备名填进 `workspace\config.json`，例如 `"audio_device": "Microphone (Realtek Audio)"`。留空即恢复自动选择。

## 能做什么

本机可直接做的常见操作：

- 裁剪、多段拼接、转场、变速、倒放、旋转 / 翻转 / 按拍摄方向自动转正
- 缩放、裁画面、竖屏模糊背景、调色、加文字、加水印
- 字幕烧录或封装独立字幕轨
- 音频抽取、BGM 混音、响度归一化、淡入淡出、降噪、人声增强
- 导出常见容器，以及 GIF、HLS、封面帧、图片序列
- 局部打码、去水印 / 台标
- 语音口令：先识别成文字，再按上面的剪辑能力执行

下面这些需要你自己接云端服务，没接时会明确说做不了，不会假装成功：

- AI 超分 / 画质增强
- 硬字幕擦除
- 语音转写字幕
- 人声分离
- 高光智剪
- 图像抠图

## 做不到什么

- 多轨时间线工程
- 实时推流（RTMP / RTSP）
- 运动追踪
- 集群转码
- 曲线动画编辑器
- AI 补帧 / 插帧

说法太绕、或超出上面范围时，软件会拒绝执行，不会乱改你的文件。

## 目录说明

| 路径 | 用途 |
|---|---|
| `ffmpeg-client.bat` | 命令行入口 |
| `bin\` | Rust 客户端、全功能 FFmpeg、MNN 语音识别程序 |
| `workspace\` | 素材、成片和 `config.json` |
| `asr\models\` | 本地语音识别模型 |

更完整的能力清单可运行：`ffmpeg-client.bat --capabilities`
