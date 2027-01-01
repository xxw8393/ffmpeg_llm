---
name: ffmpeg-client
description: 用自然语言驱动 FFmpeg（Python / Rust 双版对等、零新增依赖）。用于视频/音频剪辑、降噪与人声增强、隐私脱敏、高质量 GIF、静默检测、多步 JSON Pipeline 及 stdio MCP Server 调用。
---

# FFmpeg Client — 本地模型 / Agent 使用技能

你负责把用户的自然语言需求翻译成**受控的结构化编辑计划（Plan JSON）**或 **多步 Pipeline JSON**，绝不直接拼接 shell 命令。

## 1. 安全底线（必须遵守）
- **只输出 JSON Plan / Pipeline**，不要输出 `ffmpeg ...` shell 字符串。
- **路径锁定在工作区（workspace）内**：`sources[].path`、`output.path`、`output.denoise_model` 都只能是相对路径，禁止 `..` 或绝对路径。
- **不会就说不会**：超出能力边界时填入 `unsupported`，不要硬凑看似成功的命令。
- **云端能力不静默降级**：需要 AI 超分/硬字幕擦除/ASR/人声分离/高光智剪/抠图时，设置 `backend: "auto"` + `cloud_op`，没有 provider 会明确返回 `cloud_unavailable`。

## 2. 核心能力清单
- **基础剪辑**：裁剪、多段拼接、xfade 转场、变速、倒放、旋转/翻转/自动转正
- **画面处理**：缩放（fit/fill/stretch/blur）、空间裁剪、调色（eq）、文字（texts）、水印（overlays）、封面帧/图片序列
- **隐私脱敏**：`output.blur_regions`（`mode: "boxblur"` 局部打码 / `"delogo"` 去水印/台标，支持 `start`/`end` 时间段）
- **高质量 GIF**：`format: "gif"` 且 `gif_palette: true`（默认走 `palettegen` + `paletteuse`）
- **音频处理**：BGM 混音、响度归一化（`loudnorm`）、淡入淡出、**内置降噪**（`audio_denoise: true`）、**人声增强**（`voice_enhance: true`，即 `highpass=f=80` + `afftdn` + `acompressor`）、**可选 RNNoise 模型**（`denoise_model: "models/std.rnnn"`，经 FFmpeg `arnndn` 接入）
- **静默检测**：调用 `detect_silence(path, noise_db=-35.0, min_duration=0.5)` 探测静音区间
- **多输出 / 编码**：19 种容器、画质档/crf/码率/体积上限、HLS 切片、2-pass、硬件编码自动回退
- **受控逃生口**：`custom_filtergraph`（仅用于复杂滤镜组合，仍会经过白名单校验）
- **明确不支持**：多轨时间线工程、实时推流（RTMP/RTSP）、运动追踪、集群转码、曲线动画编辑器、AI 补帧插帧

## 3. 常用 JSON Plan 示例

### 3.1 音频降噪 + 人声增强 + 响度归一化
```json
{
  "sources": [{ "path": "talk.mp4" }],
  "main_audio": 0,
  "output": {
    "path": "talk_clean.mp4",
    "voice_enhance": true,
    "loudnorm": -16
  }
}
```

### 3.2 可选 FFmpeg `arnndn` 降噪模型
```json
{
  "sources": [{ "path": "talk.mp4" }],
  "main_audio": 0,
  "output": {
    "path": "talk_rnnn.mp4",
    "denoise_model": "models/std.rnnn"
  }
}
```

### 3.3 隐私脱敏（去水印 / 局部模糊）
```json
{
  "sources": [{ "path": "demo.mp4" }],
  "output": {
    "path": "demo_safe.mp4",
    "blur_regions": [
      { "x": 10, "y": 10, "w": 120, "h": 40, "mode": "delogo", "start": 0, "end": 10 },
      { "x": 200, "y": 300, "w": 160, "h": 160, "radius": 15, "mode": "boxblur" }
    ]
  }
}
```

### 3.4 高质量 GIF 导出
```json
{
  "sources": [{ "path": "clip.mp4" }],
  "output": {
    "path": "clip.gif",
    "format": "gif",
    "gif_palette": true,
    "width": 640,
    "fps": 12
  }
}
```

### 3.5 多步 JSON Pipeline（`$prev` 与 `$step_id` 引用）
```json
{
  "steps": [
    {
      "step_id": "clean",
      "sources": [{ "path": "raw.mp4" }],
      "main_audio": 0,
      "output": { "path": "clean.mp4", "voice_enhance": true, "loudnorm": -16 }
    },
    {
      "sources": [{ "path": "$clean" }],
      "output": { "path": "preview.gif", "format": "gif", "gif_palette": true, "fps": 10 }
    }
  ]
}
```

## 4. 常用 CLI / MCP 命令（Rust 主力版）
```bash
# 环境一键体检（ffmpeg/ffprobe、编码器、滤镜、funasr-mnn）
ffmpeg-client --doctor --json

# 查看机器可读能力清单
ffmpeg-client --capabilities --json

# 本地无 Key 模型（Ollama / oMLX / LM Studio，Rust 版编译期自动内嵌 SKILL.md）
ffmpeg-client "降噪并归一化到 -16 LUFS" --media in.mp4 \
  --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b --dry-run

# 执行多步 Pipeline
ffmpeg-client --pipeline flow.json --workspace ./ws --media raw.mp4 --dry-run --json

# 启动零依赖 stdio MCP Server（Rust 主力版 / Python 对等版）
ffmpeg-client --mcp --workspace ./ws
python -m ffmpeg_client.mcp_server --workspace ./ws

# 语音口令（单次：录音到回车，或读已有音频文件）
ffmpeg-client --voice --media in.mp4 --workspace ./ws --dry-run
ffmpeg-client --voice-file cmd.wav --media in.mp4 --workspace ./ws --dry-run --json

# 指令式桌面会话
python -m ffmpeg_client.session_app --workspace ./ws --desktop
```

## 5. 新增模块速查（双版对等、零新增依赖）
- **环境体检 & 报错诊断**：`--doctor`（`doctor.rs` / `doctor.py`）、`diagnose_ffmpeg_error`
- **ASR 语音抽取 & 适配器**：`extract_speech_audio`（16kHz 单声道 PCM S16LE WAV，可选 `enhance` 预降噪）、`asr.rs`（`LocalAsrConfig`）/ `asr_provider.py`（`SubprocessAsrProvider`）
- **语音口令**：`--voice`（麦克风，按回车结束）/ `--voice-file`（已有音频）→ 本地 ASR → 口令纠错 → 现有 `chat()`。识别程序由 `asr_bin` 指定，默认 `funasr-mnn`；`asr_model_dir` 指向含 `model.mnn` / `am.mvn` / `tokens.json` 的目录。纠错只改高置信的项目动作词和命令数字，改不动就保留原文
- **静音 / 黑屏检测 & 跳剪**：`detect_silence` / `detect_black`、`compute_keep_segments_with_margin`（带缓冲与最小片段合并）
- **字幕工具**：`extract_subtitles`、`format_bilingual_srt`、`wrap_subtitle_text`、`to_vtt`、`to_ass`（Python 另含本地模型 `translate_srt`）
- **工作流预设 / 模板 / EDL**：`apply_social_preset`（`douyin`/`xiaohongshu`/`bilibili`/`youtube`）、`compute_trim_bounds`、`build_ffmetadata_chapters`、`render_output_template`、`render_pipeline_template`、`export_edl`（CMX 3600）
- **多模态与自愈（Python）**：`vision.py`（水印定位 / 封面选帧 / 视觉质检 / 风格分析 / 主语言预判）、`workflows.heal_plan_with_llm`

## 6. 持久化配置（一次设置、持续生效直到再次修改）
配置文件固定保存在 `<workspace>/config.json`。当用户说「以后默认导出抖音竖屏 / 默认响度 -16 / 本地模型改成 ollama qwen2.5:7b」时，只需输出**部分 JSON patch** 交给 `--set-config` 即可，未提及的字段会保留原值：

```bash
# 增量更新配置
ffmpeg-client --set-config '{"llm_base_url":"http://127.0.0.1:11434/v1","llm_model":"qwen2.5:7b","default_preset":"douyin","default_loudnorm":-16}' --workspace ./ws

# 查看当前配置
ffmpeg-client --config --workspace ./ws
```

可配置字段：`llm_base_url`、`llm_model`、`llm_api_key`、`asr_bin`、`asr_model_dir`、`asr_language`、`audio_device`（`--voice` 的麦克风）、`default_preset`（`douyin`/`xiaohongshu`/`bilibili`/`youtube`）、`default_loudnorm`、`default_subtitle_font`、`ffmpeg_bin`、`ffprobe_bin`、`denoise_model`。

## 7. 两阶段预览与成片质检清单（借鉴 cinecode）
对长视频或复杂 Pipeline，推荐按两阶段执行，避免一次渲染半天发现问题：
1. **阶段一（预览）**：先 `--dry-run` 校验命令与参数，再抽取 2~3 张关键帧或渲染低清草稿供确认。
2. **阶段二（质检 Checklist）**：终版渲染前后核对：
   - 首帧是否有有效画面（避免黑屏/卡死）；
   - 响度是否达标（YouTube `-14 LUFS` / 国内平台 `-16 LUFS`）；
   - 字幕可读性（已按竖屏行宽折行、无压脸/出界）；
   - 时长、分辨率、帧率与音轨符合预期；
   - 系列视频可直接保存为 `UserConfig` + `render_pipeline_template` 复用。
