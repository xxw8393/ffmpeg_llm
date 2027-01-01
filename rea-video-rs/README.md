# rea-video-rs

VIDEO.md 工具层拆解的 **Rust 零 crate 对等实现**，对标 `rea-video-py/`。
只做「可测的证据」，不编造画面描述、反向提示词、BPM/调性与唱说分类。

```
自然语言 / 视频文件
   ↓ ffprobe + ffmpeg CLI（argv，不拼 shell）
evidence：切镜 / 帧节奏 / 噪声代理 / AIGC 元数据 / 音频包络
   ↓ 硬证据优先、冲突标 flag
breakdown.json → VIDEO.md 分层包（L0 卡片 / L1 地图 / L2 时间线+主题 / L3 每镜 / L4 原始）
   ↓ videomd --check
```

## 构建与运行

需要系统 `ffmpeg` / `ffprobe` / `sha256sum`，Rust 1.99+（零 crate，离线可构建）。

```bash
cargo build --offline --release
./target/release/rea-video-rs decompose ref.mp4 -o out/ref --scene 0.35 --json
./target/release/rea-video-rs probe ref.mp4 --json
./target/release/rea-video-rs videomd out/ref --check --json
./target/release/rea-video-rs videomd out/ref          # 从 breakdown.json 重建包
```

## 工具层做了什么

| 证据 | 做法 |
|---|---|
| 元数据 | `ffprobe -show_format -show_streams -of json`：时长/尺寸/fps/音轨/编码/sha256 |
| AIGC 硬证据 | format/stream tags 里的 `aigc` / `ai_generated` / `generator` 等 |
| 切镜 | `select='gt(scene,0.35)',showinfo` 解析 `pts_time`，带最小间隔去重 |
| 帧节奏 | `fps=2,signalstats,metadata=print` 取 YAVG 差分 → 每 0.5 秒一位 0–9 数字 |
| 噪声证据代理 | `hqdn3d` 去噪前后 `psnr` 的 average；值低＝去噪改动大＝传感器噪声明显 |
| 音频包络 | `astats` 的通道 RMS 均值与窗口数（**不做** BPM/调性/唱说判定） |
| L4 抽帧 | 每镜首帧截图到 `frames/NN.jpg`，供人工 / 视觉模型复核 |

判定优先级与 rea-video 一致：**AIGC 标识、帧节奏这类硬证据压过「看起来像」**；
方向冲突时写 `flags`、`open_questions`，交 agent 看图复核。`stems` 恒为 `unavailable`
（UVR MDX-Net / BandIt v2 是 PyTorch 权重，留在 Python 侧 / provider）。

## VIDEO.md 包

按 [videomd 1 规范](https://videomd.github.io/videomd/) 的分层与主要 conformance 不变量实现：

- `VIDEO.md`：L0 卡片（`made_mix` 按时长占比、`confidence`、`readers`、`open_questions`、
  `source.sha256`、`generator`）+ L1 结论/开放问题/`videomd-map` 地图；
- `video/timeline.md`：L2 `videomd-timeline`，一行一镜，**键名带 `~` 的是推断**；
- `video/sound.md` / `video/x-rhythm.md` / `video/remake.md`：L2 主题；
- `video/shots/NN.md`：L3 每镜文件（看得到的 / 推断和依据 / 复刻，分开写）；
- `breakdown.json`、`frames/`：L4 原始与媒体。

每个 `.md` 都有 `---` front matter 与 `videomd: 1`；`video/` 下另有 `part` 与 `tokens`
（估算用规范的免 tokenizer 公式：ASCII÷4 + 其它×0.75）。

`videomd --check` 覆盖：卡片 `shots` 与时间线行数一致、镜号严格递增、结束不早于开始、
shot 文件与时间线时间误差 ≤0.06s、每个 shot 有时间线行、地图覆盖所有 `video/*.md`、
地图路径相对且存在、token 为整数或 `-`、每个 `.md` 的 front matter 字段齐全、
shot 文件引用的 `frames/` 路径真实存在。
**这是规范 conformance 的子集**，不是官方 `videomd check` 的完整 grammar 校验。

## 明确不做（诚实清单）

- 视觉判定 / 反向提示词（Gemini、豆包或能看图的 agent）；
- 人声、音乐、音效分离（UVR / BandIt 权重）；BPM、调性、唱 vs 说、曲库来源；
- 生成视频 / 复刻执行（capsule-cinema、MiniMax、Wan、Remotion 工程落地）；
- `report.html` / PDF、ReaVideo Bench、多集短剧（rea-toon）、magic reveal 逐帧放大。

这些走 `CloudProvider`（先 dry-run 看调用次数/费用、确认后才付费）或 Python 侧模型；
工具层生成的 `remake.md` 只给路线，不假装已经出片。

## 零浏览器看 / 录层（`src/viewrec.rs`）

技术方案见顶层 `技术方案-12-零浏览器看录层.md`。零 crate、零浏览器二进制。

```bash
./target/release/rea-video-rs storyboard --frames out/ref/frames -o storyboard.jpg --cols 3
./target/release/rea-video-rs compare    --left a.jpg --right b.jpg -o compare.jpg
./target/release/rea-video-rs contact    --frames out/ref/frames -o contact.html
./target/release/rea-video-rs record     --ir scenes.json -o canvas.mp4 --backend filter
./target/release/rea-video-rs record     --ir scenes.json -o canvas.mp4 --backend raw
./target/release/rea-video-rs ir-demo    -o scenes.json
```

`traj_expr()` 把重心轨迹编译成分段线性插值表达式（系数全为数值常量，标识符走 10 词白名单）；
`raw_frame()` 是逐帧 RGBA 像素算法，与 Python 版一致，因此两版首帧 sha256 相同。
`std::process::Command` 全程 argv 列表；raw 后端用 `Stdio::piped()` 把帧写进 ffmpeg stdin。
`sha256_hex` 借系统 `sha256sum`，不引 crypto crate。

## 闭环管线（`src/pipeline.rs`，待办 01–11）

与 `rea-video-py/pipeline.py` 逐逻辑对等：同样 8 个子命令、同样容差（切点 0.06s /
时长 0.10s）、同样三段式报告与 `SYSTEM_PROMPT`。零 crate；`probe_media` 用 ffprobe JSON，
`review` 的 mock provider 用本地任务文件打通 submit→poll→fetch。

```bash
./target/release/rea-video-rs plan-diff --plan P.json --breakdown out/ref/breakdown.json
./target/release/rea-video-rs audit --plan P.json --breakdown out/ref/breakdown.json -o audit.md
./target/release/rea-video-rs drive --breakdown out/ref/breakdown.json -o drive_plan.json
./target/release/rea-video-rs guard -o guard.md
```

两版 `audit.md` / `guard.md` 逐字节相同（用 `pyval` 与紧凑 `dump` 统一数字渲染）；
六个结构化命令解析级完全一致。
## 与 Python 版的对等验证

同一条 3 镜 6 秒合成视频，两版：

- `probe --json` 的 evidence **逐字段完全一致**；
- `breakdown.json` 解析后**除 `generator.name` 外逐字段相同**；
- `video/` 下全部 `.md` 与 `frames/*.jpg` **逐字节相同**；
- `VIDEO.md` 除 `generator` 行、以及地图里 `breakdown.json` 的 token 估算数外一致
  （Rust 紧凑 JSON 把 `6.0` 写成 `6`，Python 写成 `6.0`，属序列化器差异；
   规范允许 producer 自选 tokenizer）；
- 两版 `videomd --check` 均通过。

实现取舍：复用 FFmpeg Client 的 `src/json.rs`（手写迷你 JSON，对象保序）；
`scan` 类解析用标准库子串/字符扫描，不引正则 crate；全部外部调用走 `Command` argv 列表。
