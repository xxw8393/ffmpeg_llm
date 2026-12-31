# FFmpeg Client

用自然语言驱动 FFmpeg 的 Python 客户端：一句话描述需求 → LLM 输出**结构化编辑计划**
→ 白名单编译成 `ffmpeg argv` → 执行 → 回读产物校验。
**不会就说不会**：超出能力边界或没听懂的需求会显式拒绝，绝不生成看似成功的产物。

当前版本 `0.3.3`：25 类本机能力 + 6 类云端专属能力 / 19 种容器 /
77 个逃生口白名单滤镜 / 45 个 Output 字段 / 可插拔双模后端与异步任务层。
**默认纯本地、零依赖、零成本、零网络**；云端能力要显式开启，没配 provider 就明确拒绝。

---

## 先回答最初的三个判断

**1. 音频能直接转成视频吗？能。**
FFmpeg 本来就能用 `color` / 静态图 / `testsrc` 造一条视频轨，再把音频挂上去输出 mp4；
也能用 `showwaves` / `showspectrum` 把音频画成动态波形或频谱视频。不需要 GUI 软件。

**2. 能编辑视频吗？能，但它不是剪辑软件。**
裁剪、拼接、转场、缩放、字幕、叠加、变速、调色、混音都在滤镜链里完成。
但 FFmpeg 没有「时间线 + 多轨道 + 工程文件」，复杂剪辑建议上 MLT / Shotcut / Remotion。

**3. 「插入关键帧」要分两种，这是最容易混淆的地方：**

| 你说的 | FFmpeg 里的对应物 | 本项目怎么做 |
|---|---|---|
| 拖动定位、HLS 切片用的关键帧 | 编码 I 帧 / GOP | `-force_key_frames 0,5,12`，用 ffprobe 可回读验证 |
| 画面元素在某个时刻移动/缩放的动画关键帧 | 滤镜参数随时间变化 | 把关键帧编译成 `overlay=x='if(lt(t,5),...)'` 逐帧表达式，帧间线性插值 |

FFmpeg **没有** After Effects 那种带贝塞尔曲线的关键帧曲线编辑器，
但用时间表达式可以做出位移动画，本项目已经把这件事封装好了。

---

## 它怎么工作

```
自然语言 + 素材信息（时长/分辨率/旋转/HDR/字幕流…）
      │  Planner（OpenAIPlanner / RulePlanner）
      │  ← 共用 CAPABILITIES + CLOUD_CAPABILITIES + UNSUPPORTED_HINTS
      ▼
   Plan（受约束的 JSON，不是命令行；带 backend / cloud_op / recognized …）
      │  validate()：backend 与 cloud_op 一致性、数值与引用越界
      ├──────────── backend=local ────────────┐
      │                                       ▼
      │                    compile_plan() 白名单编译 → ffmpeg argv（1 或 2 条）
      │                                       │  subprocess.run(shell=False)
      │                                       ▼
      │              产物 + 命令 + 实测关键帧 + verify_output() 回读校验
      │
      └── backend=cloud/auto ── CloudProvider.submit → poll → fetch
                                  │  TaskRecord（task_id / state / poll_count）
                                  ▼
                    产物 + 任务快照 + 显式 warning（无 provider 直接 cloud_unavailable）
```

**关键设计：LLM 永远不直接输出 ffmpeg 命令。** 它只描述意图，编译器负责落命令，
所以提示词注入、路径穿越、乱拼参数都无法变成可执行 shell。

`ChatResult.status` 有五种，上层 Agent 直接按它分支：

| status | 含义 | ok |
|---|---|---|
| `ok` | 命令已生成 / 产物已落盘（本地或云端） | `True` |
| `unsupported` | 需求明确超出能力边界（如实时推流、AI 补帧） | `False` |
| `unrecognized` | 命中了能力关键词但离线规则版没解析出字段，未执行 | `False` |
| `cloud_unavailable` | 云端专属能力，但没配 CloudProvider；**未静默降级** | `False` |
| `error` | 编译、FFmpeg 或云端任务失败，带 `error` | `False` |

`ChatResult` 还带 `backend`（`local` / `cloud`）与 `task`（云端任务快照）。

---

## 30 秒跑起来

系统需要先装 `ffmpeg` / `ffprobe`（本项目在 FFmpeg 4.4 + Python 3.10 上验证过）。

```bash
cd ffmpeg-client-py
python examples/demo.py                     # 33 个真实用例，不需要 API Key / 不联网
python -m unittest discover -s tests -v     # 95 个单元测试（含真跑 FFmpeg）
python -m ffmpeg_client.cli --capabilities  # 本机 + 云端两张能力清单
```

CLI 用法：

```bash
python -m ffmpeg_client.cli "把音频做成 720p 黑底视频，第 1 秒打关键帧" \
    --media voice.mp3 --workspace ./ws --dry-run      # 只看命令
python -m ffmpeg_client.cli "画面旋转 90 度" --media in.mp4 --workspace ./ws --json
python -m ffmpeg_client.cli "加个背景音乐 bgm.mp3，音量归一化到 -16 LUFS" \
    --media in.mp4 --media bgm.mp3 --workspace ./ws
python -m ffmpeg_client.cli --voice --media in.mp4 --workspace ./ws --dry-run
python -m ffmpeg_client.cli --voice-file cmd.wav --media in.mp4 --workspace ./ws --dry-run --json
python -m ffmpeg_client.session_app --workspace ./ws --desktop
```

语音识别读工作区 `config.json` 的 `asr_bin`（默认 PATH 中的 `funasr-mnn`）和 `asr_model_dir`（含 `model.mnn` / `am.mvn` / `tokens.json`）。`--voice` 的麦克风写在 `audio_device`，Windows 留空时自动选第一个。识别文本进入规划前会做项目口令纠错，例如「画面旋装九十度」收成「画面旋转90度」。

`--json` 输出含 `status` / `backend` / `task` / `recognized` / `unsupported` /
`outputs` / `validation`，可以直接喂给上层 Agent 做分支判断。

---

## v0.1.0 双模后端与异步任务层

FFmpeg 是**处理工具，不是理解工具**：超分、硬字幕擦除、语音转字幕、人声分离、
高光智剪、图像抠图这六类活，本机滤镜链做不到。这版把架构从「纯本地编译器」
升级成「可插拔执行后端」，抄的是 AI MediaKit 那套 `local/cloud` 双模设计，
但**不接任何第三方服务**：核心依旧零依赖、零网络、零 Key。

### 6 类云端专属能力

| `cloud_op` | 能力 | 默认产物 |
|---|---|---|
| `super_resolution` | AI 超分 / 画质增强 | `.mp4` |
| `erase_subtitle` | 硬字幕 / 水印擦除 | `.mp4` |
| `asr_subtitles` | 语音转写 SRT 字幕 | `.srt` |
| `separate_voice` | 人声 / 背景音分离 | `.mp3` |
| `highlights` | 高光智剪 / 自动出片 | `.mp4` |
| `remove_background` | 图像抠图 / 背景移除 | `.png` |

「超分」「语音识别生成字幕」原来在 `UNSUPPORTED_HINTS` 里是硬拒绝；
现在命中云端能力时改走 `detect_unsupported_routed()` 路由，不再拒绝。
**AI 补帧 / 插帧、实时推流、多轨时间线、曲线动画仍连云端也不做**，照旧硬拒绝。

### 三个新字段

```python
Plan(
    backend="auto",                 # local（默认，免费同步）| cloud | auto
    cloud_op="super_resolution",
    cloud_params={"resolution": "1080p", "version": "standard"},
    ...
)
```

`validate()` 会挡住不一致的组合：`backend=local` 带 `cloud_op`、
`backend=cloud` 不带 `cloud_op`、未知 `cloud_op`、未知 `backend`。
`chat(..., backend_override="local")` 会连带清掉 `cloud_op`，不留半云端 Plan。

### 异步任务：submit → poll → fetch

云端一单常要 3~7 分钟，同步 `subprocess.run` + 900s 超时会撞墙。
所以新加 `tasks.py`：

- `CloudProvider` 是 ABC，只需实现 `available / submit / poll / fetch` 四个方法；
  真实 provider（火山、自建服务）以后实现同一个接口即可插进来。
- `TaskRecord` 是可序列化的任务快照：`task_id / op / state / poll_count /
  submitted_at / due_at / inputs / output / params / outputs / warnings / error`，
  落在 `workspace/_tasks/<task_id>/task.json`，重启后能继续轮询。
- `TaskRunner.run()` 一次跑完三段；轮询超时明确 `failed`，**不假装成功**。
- 分步入口：`client.submit_task(plan)` / `poll_task(id)` / `fetch_task(id, target)`
  / `run_task(plan)`，适合上层 Agent 自己盯着。

### 最重要的一条：绝不静默降级

文章里那套 cloud-first 在缺 Key 时会**悄悄**降级成 local-first，只在 stderr 打条警告，
自动化脚本很容易踩坑。这里反过来：

```python
r = FFmpegClient("./ws").chat("把这个视频超分增强到 1080p")
r.status    # 'cloud_unavailable'
r.ok        # False
r.outputs   # [] —— 没有产物，不生成看似成功的本地近似结果
r.warnings  # ['未静默降级为本地：云端能力需要注入 CloudProvider 才会执行']
```

要么显式注入 provider，要么 `backend_override="local"` 主动退回本机 FFmpeg，
要么换个本机真能做的说法。行为永远写进 `status` 和 `warnings`。

### 本地链路桩（不联网 / 不要 Key）

`MockCloudProvider` 用时间戳驱动：`submit` 只写任务文件，第一次 `poll` 返回
`running`，到点后调本机 FFmpeg 生成**近似产物**并标记 `succeeded`，`fetch` 落盘。
这样能真跑通整条链路，但 warning 里会写明「不是真实云端 AI 结果」。

```bash
# CLI：mock 是本地链路桩，none（默认）是纯本地
python -m ffmpeg_client.cli "把这个视频超分增强到 1080p" \
    --media in.mp4 --workspace ./ws --cloud-provider mock --json
python -m ffmpeg_client.cli "把这个视频超分增强到 1080p" \
    --media in.mp4 --workspace ./ws --backend local --dry-run
```

```python
from ffmpeg_client import FFmpegClient, MockCloudProvider, mock_cloud_client

# 一行拿到可跑的桩 Client
c = mock_cloud_client("./ws", delay=0.15)
c.add_media("in.mp4")
r = c.chat("语音转字幕，生成 SRT")
print(r.backend, r.task["state"], r.outputs)   # cloud succeeded [...]

# 等价于显式注入
c = FFmpegClient("./ws", cloud_provider=MockCloudProvider("./ws", 0.15))
```

### 接真实 provider

继承 `CloudProvider` 实现四方法，`submit` 里发 HTTP 拿到 `task_id` 就返回，
`poll` 查状态，`fetch` 把产物下载到 workspace（路径锁同样只取文件名）。
鉴权信息放环境变量，不要写进 Plan 或 `cloud_params`。
没配 Key 时 `available()` 返回 `False`，Client 就会给 `cloud_unavailable`。

```python
class MyProvider(CloudProvider):
    name = "my-cloud"
    def available(self): return bool(os.environ.get("MY_KEY"))
    def submit(self, op, params, inputs, output): ...
    def poll(self, task_id): ...
    def fetch(self, task_id, target=None): ...

c = FFmpegClient("./ws", cloud_provider=MyProvider())
```

> 组合用法：云端出完结果，再把它当素材喂给本地 Plan 做拼接 / 压制 / 格式转换，
> 正好串成一条流水线。

---

## v0.1.0 云端语义透传：原话与细节不再丢

**云端不需要懂中文**——它拿到的是 `cloud_op` + 参数，自然语言理解留在本地 Planner。
但 v0.1.0 只自动填了 `resolution` / `version`，像「剪 3 个 15 秒高光、偏燃向」里的
条数、时长、风格会丢，`notes` 也没交给 provider。这版把这件事补齐：

```python
r = client.chat("剪 3 个 15 秒高光，偏燃向，做成竖屏")
r.task["params"]
# {'prompt': '剪 3 个 15 秒高光，偏燃向，做成竖屏',
#  'notes': '识别到：…',
#  'clip_count': 3, 'clip_duration_s': 15.0,
#  'style': 'energetic', 'style_raw': '燃向', 'aspect_ratio': '9:16'}
```

**自动捕获的字段**：

| 字段 | 来源 | 例子 |
|---|---|---|
| `prompt` | 用户原话 | 对话式 provider 可直接转发 |
| `notes` | Plan 的结构化说明 | 与 `prompt` 不等时才写 |
| `clip_count` | 「剪 3 个」「三段」「选 5 条」 | 阿拉伯数字与中文数字都认 |
| `clip_duration_s` | 「15 秒」「每段 2 分钟」 | 只在片段语境下认，不会把「第 5 秒打关键帧」误读成片长 |
| `style` / `style_raw` | 轻量风格词表 | 燃向→`energetic`、卡点→`beat`、电影感→`cinematic`… |
| `aspect_ratio` | 「竖屏 / 9:16 / 横屏」 | `9:16` / `16:9` |
| `resolution` / `version` | 1080p / 精细化 / pro | 手写 Plan 时的兜底 |
| 按 op 专属 | `stem`（人声 / 伴奏 / 两轨）、`language`（zh/en/ja/yue/ko）、`target`（字幕 / 水印） | 由 `cloud_op` 决定 |

**三条原则**：

- **显式优先**：`merge_cloud_params(auto, explicit)`，你在 `cloud_params` 里手填的值永远不被覆盖；
- **幂等且全入口覆盖**：两个 Planner、`chat()`、`chat_with_plan()`、`submit_task()`、
  `run_task()`、`dry_run` 的任务契约都走同一份 `_ensure_cloud_context()`，
  所以 `r.plan.cloud_params` 与 `r.task["params"]` 完全一致；
- **不编造**：手写 Plan 没有原文时只补 `notes`，**不会伪造 `prompt`**。

LLM 侧的 `SYSTEM_PROMPT` / `TOOL_SCHEMA` 也加了第 25 条与字段说明，
鼓励模型自己填 `clip_count` 等；漏填了再由本地捕获兜底。
自由函数 `capture_cloud_context()` / `merge_cloud_params()` 已导出，可单独复用。

> 边界：风格词表是**固定映射**，只认表里那十几个词；「稍微忧郁一点的赛博朋克」
> 这类开放式描述不会被翻译成标签，但**原文始终在 `prompt` 里**，provider 想自己
> 理解可以读它。`cloud_params` 仍是透传容器，取值合法性由 provider 负责。

---

## 接 LLM

```python
from ffmpeg_client import FFmpegClient
from ffmpeg_client.llm import OpenAIPlanner

client = FFmpegClient("./workspace", planner=OpenAIPlanner(
    model="qwen-plus",
    api_key="sk-...",
    base_url="https://dashscope.aliyuncs.com/compatible-mode/v1",  # 任意 OpenAI-compatible 端点
))
client.add_media("voice.mp3")

r = client.chat("把音频做成 1080p 黑底视频，第 5 秒和 12 秒打关键帧")
print(r.status)         # ok / unsupported / unrecognized / cloud_unavailable / error
print(r.backend)        # local / cloud
print(r.command)        # 可读命令
print(r.outputs)        # 产物路径列表（支持多输出）
print(r.keyframes)      # ffprobe 实测的 I 帧时间点
print(r.validation)     # 产物回读：时长/分辨率/帧率/音轨是否符合 Plan
```

也可以设置环境变量 `OPENAI_API_KEY` / `OPENAI_BASE_URL` / `OPENAI_MODEL`，
`planner_from_env()` 有 Key 就自动接 LLM，没有就降级到离线 `RulePlanner`。
DeepSeek、Qwen、vLLM、Ollama 的 OpenAI 兼容端点都能直接填 `base_url`。

**两阶段确认**（让 LLM 先出方案，人确认后再执行）：

```python
plan = client.plan_only("把两段视频拼接，中间 0.5 秒淡入淡出")
print(plan.to_dict())       # 给用户看 / 存库 / 二次改写
r = client.execute(plan)    # 确认后才落盘
print(client.capabilities())  # 给 LLM / Agent 的机器可读能力清单
```

**接真实模型时**，把 `SYSTEM_PROMPT` 里的字段清单和 few-shot 换成自己的即可；
`Plan.from_dict()` 对缺字段、多余字段都宽松处理，不会因模型多吐一个键就崩。

---

## 能力清单（本机 25 类 + 云端 6 类）

按 `python -m ffmpeg_client.cli --capabilities` 可一次拿到两张机器可读清单
（含 `name` / `description` / 触发意图 `hint` / 默认产物 `output`）；
`client.capabilities()` 取本机清单，`client.cloud_capabilities()` 取云端清单。

| 类别 | 能力 |
|---|---|
| 画面生成 | 音频配画面、波形/频谱可视化 |
| 剪辑 | 时间裁剪、多段拼接、xfade 转场、变速（0.25~4x）、倒放 |
| 音频 | 多轨混音 / 背景音乐、响度归一化、淡入淡出、音量、静音 |
| 画面 | 缩放（fit/fill/stretch/none/blur）、空间裁剪、旋转翻转、自动校正 rotation、基础调色、文字标题、图片水印、动画关键帧、竖屏模糊背景、降噪锐化 |
| 字幕 | 烧录 / 独立字幕轨 / 时间戳整体对齐 |
| 编码输出 | 画质档 / crf / 码率 / 体积上限 / tune、19 种容器与格式转换、多输出多码率、HLS 切片、2-pass、硬件编码自动回退、图片序列、封面帧、元数据 / 章节 / 封面 |
| 关键帧 | 编码 I 帧（`-force_key_frames`）、动画位移关键帧 |
| 逃生口 | `custom_filtergraph` 受校验自定义滤镜链 |

**明确不支持（连云端也不做，命中即显式拒绝）**：多轨时间线工程、实时推流、
运动追踪、集群转码、曲线动画编辑器、AI 补帧 / 插帧。这些建议交给
MLT / Remotion / 专业 NLE 或专门服务，本 Client 不会硬凑一个 Plan 交差。

> v0.1.0 起「语音识别生成字幕」「AI 视频增强（超分 / 画质修复）」不再是硬拒绝，
> 而是路由到云端能力；没配 provider 时返回 `cloud_unavailable`，见上文双模章节。

---

## Plan 速查

| 意图 | 字段 |
|---|---|
| 音频配画面 | `sources` 里放 `kind=color`，`main_video` 指向它，`main_audio` 指向音频 |
| 波形/频谱视频 | `visualize={"enabled":true,"mode":"waves\|spectrum"}` |
| 编码关键帧 | `output.force_keyframes=[0,5,12]` |
| 动画关键帧 | `overlays[].keyframes=[{"t":0,"x":0},{"t":5,"x":800}]` |
| **多轨混音** | `audio_tracks=[{source:1,volume:0.25,fade_in:1,fade_out:2}]` |
| **旋转 / 响度 / 淡入淡出** | `output.rotate=90`、`loudnorm=-16`、`fade_in=1`、`fade_out=1` |
| **文字 / 调色** | `output.texts=[{text:"标题",position:"center"}]`、`output.eq={brightness:0.08,...}` |
| **多输出** | `outputs=[{path:"1080.mp4",width:1920,height:1080},{path:"720.mp4",width:1280,height:720}]` |
| **HLS / 2-pass / 硬件** | `output.hls={enabled:true,time:6}`、`two_pass=true`、`hwaccel="nvenc"` |
| **封面帧 / 图片序列** | `output.frame_at=3`（配图片后缀）、`image_sequence=true` + `frame_step=1` |
| **自定义滤镜** | `custom_filtergraph="eq=brightness=0.1,unsharp=5:5:0.8"` |
| **云端专属能力** | `backend="auto"` / `"cloud"` + `cloud_op="super_resolution"` + `cloud_params={...}` |
| 格式转换 | 改 `output.path` 后缀；只换容器用 `stream_copy=true` |

完整字段见 `ffmpeg_client/schema.py`，LLM 用的 JSON Schema 与 few-shot 在 `ffmpeg_client/llm.py`。

---

## 常见操作速查

### 上一轮补的九类

| 需求 | 自然语言例子 | 落到 Plan |
|---|---|---|
| **裁剪一段** | `把 a.mp4 的 0~3 秒和 8~12 秒拼起来` | `segments` 两个 element 各自 start/duration |
| **多段拼接** | `把 a.mp4 和 b.mp4 拼起来，中间加 0.5 秒淡入淡出` | `segments` 多个 element + `transition=0.5` |
| **快进 / 慢放** | `快进 3 倍` / `慢放 0.25 倍` | `output.speed`（0.25~4.0），超出 atempo 单级上限自动串联 |
| **字幕对齐** | `字幕 sub.srt 延后 2 秒，做成独立字幕轨` | `subtitles` + `subtitle_offset` + `subtitle_mode="soft"` |
| **缩放** | `缩到 720p 铺满不留黑边` / `缩到 50%` | `width/height` + `resize_mode` 或 `scale_percent`；`crop="W:H:X:Y"` 在缩放前生效 |
| **水印** | `右下角加水印，透明度 50%` | `overlays[].position` + `opacity` + `scale` |
| **压缩质量** | `高画质，压缩到 5MB` / `码率 2M` | `quality`（lossless/high/medium/small/tiny）、`crf`、`video_bitrate`、`max_size_mb`、`tune` |
| **转化格式** | `转成 avi，静音，只保留前 8 秒` | `output.path` 后缀（19 种容器），`stream_copy=true` 可只换封装 |

### 本轮补齐的

| 需求 | 自然语言例子 | 落到 Plan / 实现 |
|---|---|---|
| **背景音乐 / 混音** | `加个背景音乐 bgm.mp3，声音小一点` | `audio_tracks` → `amix` + 各轨 `volume`/`afade` |
| **响度归一化** | `音量归一化到 -16 LUFS` | `loudnorm` 单趟 + `aformat` 固定采样率/声道 |
| **旋转 / 翻转** | `画面旋转 90 度` / `转正` | `transpose` / `hflip` / `vflip`；`auto_rotate` 按 ffprobe 的 rotation 自动校正手机素材 |
| **黑场淡入淡出** | `开头淡入，结尾淡出黑场` | `fade` + `afade`，音画同步 |
| **画面文字** | `在画面上写一行标题文字` | `drawtext=textfile=`，文本写进工作区 txt 而非拼进滤镜表达式 |
| **基础调色** | `画面调亮一点，加点对比度` | `eq=brightness:contrast:saturation:gamma`，自动挑中文字体（WenQuanYi Micro Hei） |
| **倒放** | `倒放这个视频` | `reverse` + `areverse`，按时长上限保护内存（≤60s） |
| **提取封面帧** | `提取第 3 秒的封面图` | `-ss` + `-frames:v 1`，输出自动改成图片格式 |
| **竖屏模糊背景** | `做成 9:16 竖屏，两边加模糊背景` | `split` + `gblur` + `overlay`，不同于 `fill` 的硬裁切 |
| **降噪 / 锐化** | `给视频降噪` | 走 `custom_filtergraph` 逃生口：`hqdn3d` / `unsharp` |
| **多输出 / 多码率** | `导出 1080p 和 720p 两个版本` | `outputs[]`（≤8 路），视频 `split` + 音频 `asplit`，共享滤镜链 |
| **HLS 切片** | `切成 HLS 切片用于网页播放` | `-f hls` + `-hls_time` + `-sc_threshold 0` |
| **2-pass / 硬件编码** | `用 NVENC 做 2-pass` | 2-pass 自动切 `-b:v`；硬件编码器**运行时真编一帧**探测，不可用自动回退软件编码 |
| **元数据 / 章节 / 封面** | `标题：Demo，加章节` | `-metadata` / `-map_chapters` / `attached_pic` |

---

## 几个实现上的取舍

- **`segments` 取代旧的 `timeline` 作为主时间线**。同一素材可以出现多次并各自裁剪，
  这是「抽两段拼起来」能成立的关键；`timeline` 保留兼容。多段时音轨也会跟着 `concat`，
  并统一采样率/声道，避免不同素材参数不一致导致 FFmpeg 报错。
- **字幕对齐是「先改文件，再渲染」**：编译器解析 SRT/VTT/ASS 的时间戳整体平移，
  写出 `_subshift_*.srt`，烧录和软字幕都引用这一份，语义一致，也不依赖容器的 `-itsoffset` 差异。
  软字幕只在 mp4/mov/m4v/mkv/webm 可用，其余容器自动回退烧录；开软字幕时会跳过 `-shortest`。
- **变速同时改画面和声音**：`setpts=(PTS-STARTPTS)/speed` + 串联 `atempo`。
  慢放时合成输入按 `1/speed` 多给一截，输出 `-t` 按变速后时长算。
- **多输出时音视频都要分叉**：`filter_complex` 的一个输出标签只能被 `-map` 一次，
  所以视频走 `split`、音频走 `asplit`，各路独立的分辨率/码率在输出级处理。
- **画质档位本质是 crf 预设**（0/18/23/28/32）。指定 `video_bitrate` 会切到 ABR 并去掉 crf；
  `two_pass` 强制走 `-b:v`（libx264 明确禁止 CRF + 2pass）；`max_size_mb` 走 `-fs`，
  是尽力而为的上限，达到后内容可能被截断，编译器会给出 warning。
- **容器扩到 19 种**：avi 自动用 `mpeg4 + mp3`（避开 mpeg4 不认 `-crf` 的坑），
  webm 用 VP9 + Opus，新增 m3u8 / png / jpg 用于 HLS、封面帧和图片序列。
- **产物校验不是「文件存在就算成功」**：执行完 ffprobe 回读时长/分辨率/帧率/音轨，
  和 Plan 的预期比对，偏差写进 `validation[].issues` 与 `warnings`。
  变速、拼接、`-fs` 截断这几处最容易偏，靠这条兜住。
- **探测上下文补全**：除时长/分辨率/编码外，还会读 fps、码率、采样率、声道、rotation、
  pix_fmt、HDR、时基、SAR、帧数、字幕流语言。LLM 判断「要不要旋转」「有没有内嵌字幕」
  全靠这些，信息薄了就会瞎猜。

---

## 安全边界

- LLM 只输出 JSON Plan，命令由 `compiler.py` 生成；
- 全程 `subprocess.run(argv_list, shell=False)`，不拼 shell 字符串；
- 所有路径 `resolve()` 后必须落在 workspace 内，滤镜内路径额外转义；
- 滤镜名、表达式标识符走白名单，`system(...)` 这类注入会被拒绝；
- **`custom_filtergraph` 是唯一允许模型写滤镜的口子**，仍须逐段过白名单：
  滤镜名必须命中 77 个白名单之一，只允许 `,` 串联，禁止 `; [ ] $ \` | & < >`
  （不能另起链、不能自造标签劫持已有标签），参数字符集受限，`file=` 只能引用工作区内已有文件；
- `drawtext` 的文本写进 `_text_*.txt` 由 `textfile=` 读取，彻底避开把用户输入拼进滤镜表达式；
- crf / fps / 分辨率 / 时长 / speed / GOP / crop / 码率 / 体积 / 透明度 / 字幕偏移 /
  旋转角度 / LUFS / eq / 字体大小 / 倒放时长都有范围与格式校验；
- `dry_run=True` 可先预览命令再决定是否执行；云端 dry-run 只出任务契约，不提交；
- **云端能力绝不静默降级**：没配 `CloudProvider` 一律 `cloud_unavailable`，
  `ok=False` 且无产物；不会偷偷用本机 `scale` 冒充超分；
- `backend=local` 带 `cloud_op`、`backend=cloud` 不带 `cloud_op` 等组合在
  `validate()` 就被挡住；`task_id` 校验前缀、`fetch` 只取文件名锁在 workspace 内；
- 凭据只走环境变量，不写进 Plan / `cloud_params` / 任务文件；
- 输出统一带 `-t` 上限，避免 `showwaves` 或合成源无限输出；
- 字幕平移、文字、2-pass 日志等内部文件以 `_` 开头，不会被 `discover()` 当成新素材反复喂给 LLM。

---

## 已验证结果

`examples/demo.py` **33 个用例全部真实落盘**（不需要 API Key、不联网）：

- ①~⑦ 基础能力：音频配黑底 + 强制 I 帧回读 `[0.0, 1.0, 2.0]`、波形可视化、
  动画关键帧位移插值回读 `[0.0, 1.5, 3.0]`、mp4→webm、xfade 转场、mp3→wav；
- ⑧~⑬ 九类常见操作：裁剪拼接、快进、慢放、字幕延后、半透明水印 + 铺满缩放、
  画质档 + 体积上限 + 转 avi，全部自然语言驱动；
- ⑭~㉓ 补齐能力：BGM 混音 + 响度、旋转翻转、调色 + 文字、黑场淡入淡出、
  倒放、封面帧、竖屏模糊背景、1080p/720p 双输出、HLS 切片、降噪逃生口；
- ㉔ P0 诚实性：实时推流 → `unsupported`、GOP 说法 → `unrecognized`，都不生成产物；
- ㉕~㉚ v0.1.0 双模后端：云端超分 / 语音转字幕 / 人声分离三项真跑
  `submit→poll→fetch`（`state=succeeded`、产物落盘）、无 provider →
  `cloud_unavailable`、`backend_override="local"` 退回本机 FFmpeg、云端 dry-run 不提交；
- ㉛~㉜ v0.1.0 语义透传：自然语言「剪 3 个 15 秒高光，偏燃向，做成竖屏」的
  `prompt` / 条数 / 时长 / 风格 / 画幅完整进 `task.params`；手写 Plan 只带 `notes`、不编造原文。

**95 个单元测试**覆盖：注入拒绝、路径越界、表达式编译、变速串联、缩放四模式、
水印定位、字幕平移、软字幕流、容器扩展，以及
显式拒绝 / 零识别 / 能力清单 / 逃生口白名单 / 多输出 / HLS / 2-pass / 硬件回退 /
自动 rotation / 元数据封面 / 产物校验 / 真跑 FFmpeg 的端到端用例，
再加 `tests/test_cloud.py`：v0.1.0 的 15 项（云端能力识别、路由版拒绝、backend 一致性、
Plan/任务记录 JSON 往返、无 provider 显式拒绝、全链路与分步调用、轮询超时 `failed`、
dry-run 不提交、本地能力无回归），以及 v0.1.0 新增的 12 项
（原文 / 说明捕获、条数中文数字、时长语境判别、分辨率不误判、按 op 的
stem / language / target、显式值优先、chat 全参数透传、dry-run 契约、手写 Plan 兜底、
本地 Plan 不受影响）。

另做过 17 项真跑复核（混音、响度、旋转、淡入淡出、文字调色、倒放、封面帧、
图片序列、模糊背景、多输出、HLS、2-pass、硬件回退、元数据、自定义滤镜、
自动 rotation、降噪），产物时长 / 分辨率 / 音轨结构均正常。

---

## 已知边界 / 扩展点

- **仍不是 FFmpeg 全能力镜像**：它是「高频意图 → 安全渲染」的编排器，不是 API 翻译层。
  按参数覆盖率算远低于 1%，但按「日常被问到的任务」算能接住大部分。
- **云端只提供架构与链路桩，不含真实 provider**：6 类 `cloud_op` 的
  `submit/poll/fetch` 契约、`TaskRecord`、显式拒绝都齐了，但接哪个服务、用什么鉴权、
  计费与素材上云都由你自己的 `CloudProvider` 实现决定；核心零依赖不变。
- `MockCloudProvider` 的产物是本机 FFmpeg **近似转码**（超分只是 lanczos 放大+
  unsharp、ASR 是占位 SRT），不是真实 AI 结果，warning 里写明；别拿它评估画质。
- 云端任务状态落在本地 `_tasks/` 文件，不是分布式任务队列；进程重启能续轮询，
  但不做多机协调。真实服务建议把 `TaskRecord` 映射到服务端 `task_id`。
- `cloud_params` 是透传字典，Client 不校验其具体键（只要求是对象），
  取值范围由 provider 自己负责。v0.1.0 会自动补 `prompt` / `notes` 与可确定的语义字段，
  但风格词表是固定映射，开放式描述不会被翻成标签（原文仍完整保留在 `prompt` 里）。
- `xfade` 转场时画面淡入淡出，但音轨是硬切 `concat`，过渡可能略有偏差（编译器会 warning）；
- `amix` 会做归一化，各轨平衡靠 `audio_tracks[].volume` 手调；
- `loudnorm` 是**单趟**，精度不如双趟分析；
- `reverse` 要把整段解码进内存，超过 60 秒会拒绝；
- `2-pass` 只支持单输出；多码率请分别执行；
- 硬件编码靠「真编一帧」探测可用性，某些环境需要额外驱动/权限；
- 封面图 `attached_pic` 在 mp4 支持有限，mkv 更稳；
- 字幕对齐只平移时间戳，不改字体/样式/位置；ASS 特效标签原样保留；
- `-fs` 体积上限是尽力而为，达到后内容可能被截断；
- GIF 走单遍量化，没用 `palettegen`，颜色质量有限；
- VP9 默认 `-deadline realtime -cpu-used 8` 换取速度，可在 `compiler.py` 调整；
- **关键帧动画仍只能线性插值**，做不了缓动曲线 / 旋转缩放关键帧；
- `custom_filtergraph` 只允许线性滤镜链，不能改图结构（不能自造 `split`/`concat` 分支）；
- **离线 `RulePlanner` 是关键词兜底**，说法太绕会返回 `unrecognized`；
  生产环境建议接 `OpenAIPlanner`，或手写 Plan 走 `plan_only()` → `execute()`；
- `visualize.enabled` 时 `timeline` 整段跳过，音频可视化与拼接互斥；
- 要加新能力通常各改几行：`schema.py` 加字段与校验、`compiler.py` 加滤镜链、
  `llm.py` 加提示词/Schema/few-shot/规则解析，三处互不耦合；
- 真正的曲线动画 / 多轨时间线 / 实时推流，建议把本 Client 当「渲染后端」，
  上层接 MLT、MoviePy 或 Remotion 做时间线编排。
