# ffmpeg-llm Python 完整版

用中文说话或打字，让电脑帮你剪视频、处理音频。  
你说「画面旋转 90 度」「裁掉前 10 秒」「响度归一化到 -16」，软件会先理解成一份安全的编辑计划，再调用本目录自带的全功能 FFmpeg 去执行。

这是 Python 脚本压缩包：里面是 `ffmpeg_client` 源码脚本，不是编译后的二进制。解压后需要本机 Python 3。它不包含 Rust 客户端。

它不是专业多轨剪辑软件，也不会直接让模型去拼任意 `ffmpeg` 命令。

## 开始前

1. 安装 Python 3，并确保 `python3` 能在终端里用。
2. 解压后进入本目录。macOS 若提示无法打开，先执行：

```bash
xattr -cr .
chmod +x start-session.sh ffmpeg-client.sh bin/*
```

3. 确认包内已带齐这些文件，解压后即可剪辑和语音口令：
   - `python/ffmpeg_client/`（Python 脚本）
   - `bin/ffmpeg` / `bin/ffprobe`（静态全功能构建）
   - `bin/funasr-mnn`（已链接 MNN）
   - `asr/models/model.mnn`、`am.mvn`、`tokens.json`

文字口令默认走内置规则规划，不需要先装大模型。若要更自然的理解，可在本机启动 Ollama 或 oMLX，再在 `workspace/config.json` 里填写 `llm_base_url` / `llm_model`。

## 怎么用

**会话窗口（推荐）**

```bash
./start-session.sh
```

把视频拖进窗口，然后连续打字或说话，例如：

- 画面旋转 90 度
- 不对，转反了
- 裁掉前 3 秒
- 撤销

每次成功编辑都会基于当前成片继续改；原片会保留。说「撤销」可回到上一步。

**命令行**

```bash
./ffmpeg-client.sh "画面旋转 90 度" --media in.mp4
./ffmpeg-client.sh "裁剪前 10 秒，响度归一化到 -16 LUFS" --media in.mp4
./ffmpeg-client.sh --capabilities
./ffmpeg-client.sh --doctor
```

素材和产物都放在 `workspace/` 里。路径不能跳出这个工作区。

## 选择麦克风

想给 `--voice` 换一个麦克风，先查看设备，再填进 `workspace/config.json` 的 `audio_device`。留空即恢复默认。

- macOS：运行 `bin/ffmpeg -f avfoundation -list_devices true -i ""`，填音频设备的编号，例如 `"audio_device": "1"`。
- Linux：运行 `pactl list short sources`，填设备名。

会话窗口里的语音使用系统默认麦克风，请在系统声音设置里切换。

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
| `start-session.sh` | 打开会话窗口 |
| `ffmpeg-client.sh` | 命令行入口 |
| `python/` | Python 脚本 |
| `bin/` | 全功能 FFmpeg 和 MNN 语音识别程序 |
| `workspace/` | 素材、成片和 `config.json` |
| `asr/models/` | 本地语音识别模型 |

更完整的能力清单可运行：`./ffmpeg-client.sh --capabilities`
