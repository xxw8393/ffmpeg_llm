# rea-video 双版本：工具层视频拆解（Python / Rust 对等）

对标 [JuneYaooo/rea-video](https://github.com/JuneYaooo/rea-video) 的**工具层**与
[VIDEO.md 开放格式](https://videomd.github.io/videomd/)，做成两个逐逻辑对等的目录：

```
rea-video-py/     Python 3.10+ 标准库版（rea_video.py）
rea-video-rs/     Rust 1.99+ 零 crate 版
```

**这是「分析层」的 Rust 对等实现，不是整个 rea-video 的移植。** 分层边界见下。

## 为什么只翻工具层

rea-video 是 Python 生态 + ML 权重 + agent skill + 生成流水线的复合体：

| 层 | 内容 | 本包 |
|---|---|---|
| 工具层 | 切镜、帧节奏、噪声证据、AIGC 元数据、音频包络、VIDEO.md 分层包 | ✅ 两版对等实现 |
| 看/录层 | 网格图、对比图、单文件查看页、Canvas IR → filtergraph / rawvideo mp4 | ✅ 两版对等，零浏览器（技术方案 12） |
| 闭环层 | Plan ↔ breakdown 的 diff/质检/语义透传/复核契约/复刻任务/验收 | ✅ 两版对等（技术方案：分析渲染闭环） |
| 判定层 | 硬证据优先、冲突标 flag、`made_mix` 按时长占比 | ✅ 启发式对等（tools-only） |
| 视觉层 | Gemini / 豆包看图、反向提示词、不确定镜复核 | ⛔ 留给 `CloudProvider` |
| 音频模型 | UVR MDX-Net、BandIt v2（PyTorch 权重，首次下载）、BPM/调性/唱说 | ⛔ 留在 Python 侧 |
| 生成层 | capsule-cinema、MiniMax H3 / Wan / Seedance、Remotion、ChatCut | ⛔ 只给复刻路线，不出片 |
| 报告层 | report.html / PDF、ReaVideo Bench、rea-toon | ⛔ 不做 |

PyTorch 权重翻成 Rust 零依赖没意义；付费模型生成该走 provider 抽象，
而不是塞进分析器。capsule-cinema 的「先 `--dry-run` 看调用次数和费用、确认再跑」
几乎就是 FFmpeg Client v0.4 里 `CloudProvider` + 云端 dry-run 的同构设计。

## 架构呼应（和 FFmpeg Client 一脉相承）

- **VIDEO.md 分层**（L0 卡片 → L1 地图 → L2 时间线 → L3 单镜 → L4 原始）≈
  「LLM 只输出结构化 Plan，不吞几十万 token 原始数据」；
- **`seen` 与推断键（`made~`）分开** ≈ 「LLM 只描述意图，命令由白名单编译器生成」；
- **`flag` / `open_questions` / `readers`** ≈ 五态结果里的
  `unrecognized` / `cloud_unavailable`，不会假装成功；
- **`videomd --check`** ≈ 产物回读校验，生成完自己先核一遍不变量。

## 30 秒跑起来

系统需要 `ffmpeg` / `ffprobe`；Rust 版另需 `sha256sum`。

```bash
# 造一条 3 镜 6 秒的合成素材
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i "testsrc=s=320x240:r=25:d=2" \
  -f lavfi -i "color=c=blue:s=320x240:r=25:d=2" \
  -f lavfi -i "smptebars=s=320x240:r=25:d=2" \
  -f lavfi -i "sine=frequency=440:duration=6" \
  -filter_complex "[0:v][1:v][2:v]concat=n=3:v=1:a=0[v]" -map "[v]" -map 3:a \
  -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p -c:a aac -t 6 clip.mp4

# Python 版
python rea-video-py/rea_video.py decompose clip.mp4 -o out/py --json
python rea-video-py/rea_video.py videomd out/py --check

# Rust 版
cd rea-video-rs && cargo build --offline --release && cd ..
./rea-video-rs/target/release/rea-video-rs decompose clip.mp4 -o out/rs --json
./rea-video-rs/target/release/rea-video-rs videomd out/rs --check
```

## 对等验证结果（同一条 clip.mp4）

| 项目 | 结果 |
|---|---|
| `probe --json` evidence | 逐字段完全一致（切点 `[0,2,4]`、cadence 11 位、noise_psnr、音频包络、sha256） |
| `breakdown.json` | 解析后除 `generator.name` 外逐字段相同 |
| `video/*.md`、`frames/*.jpg` | 逐字节相同 |
| `VIDEO.md` | 除 `generator` 行与地图里 `breakdown.json` 的 token 估算数外一致 |
| 两版 `videomd --check` | 均通过 |
| 自动校验抓错 | 首版漏抽帧时，check 主动报「引用了不存在的帧」，补上后才通过 |

VIDEO.md 唯一差异来源：Rust 手写 JSON 把整数值浮点写成 `6`，Python 写成 `6.0`，
紧凑串长度不同 → 地图里的 token 估算数差 8。规范允许 producer 自选 tokenizer，
属序列化器风格差异，不是逻辑不对等。

## 串起两个项目

`breakdown.json` 的 `shots[].start/duration` 可直接变成 FFmpeg Client 的 `segments`：

```python
from ffmpeg_client import FFmpegClient, Plan, Source, Segment, Output
import json
bd = json.load(open("out/py/breakdown.json"))
segs = [Segment(source=0, start=s["start"], duration=s["duration"]) for s in bd["shots"]]
c = FFmpegClient("./ws"); c.add_media("./ws/clip.mp4")
c.execute(Plan(sources=[Source(path="clip.mp4", kind="video")],
               segments=segs, output=Output(path="reassembled.mp4")))
```

分析层答「这是什么、怎么复刻」，渲染层答「按方案真干」，
视觉/生成类缺口挂到 `CloudProvider` 上，整条链不用把 PyTorch 塞进 Rust。

各版细节与完整诚实清单见 `rea-video-py/README.md` / `rea-video-rs/README.md`；
零浏览器依赖审计见 `技术方案-12-零浏览器看录层.md`，闭环实现见 `技术方案-分析渲染闭环.md`，
全部设想与完成状态见 `待办清单.md`。

## 一键复现

```bash
python3 demo_pipeline.py            # 造素材 → 两版全命令 → 对等比对 → 真渲染 → verify
```

以生成时的 Plan 为参考答案，与拆出的 VIDEO.md 包做「意图 vs 实际」闭环 diff——
这是 rea-video 面对别人视频做不了、我们天然能做的自动回归。

## 关于 Chrome 依赖

REA 只在 `pdf`（把 report.html 打印成 PDF，用本机 Chrome/Chromium/Edge）和给代码渲染镜头
规划的 Remotion 重建路线里需要浏览器；`tiles`/`frames`/`compare` 本来就是 ffmpeg + CV。
Remotion 又需 Chromium 逐帧截图（默认下载 Chrome Headless Shell），而 REA 自认
「代码层只给出文字轨和版式，还不生成 Remotion 工程」。因此本包把「看」与「录」剥成
零浏览器层：借用已有浏览器打开本地 HTML 不算依赖，程序级 headless 渲染一律不引入。
