# rea-video-py

VIDEO.md 工具层拆解的 **Python 标准库对等实现**，与 `rea-video-rs/` 共用同一份
evidence / breakdown / VIDEO.md 契约。只依赖 `ffmpeg` / `ffprobe` 与 Python 3.10+，
不装 numpy / librosa / torch，不下载任何模型权重。

```bash
python rea_video.py decompose ref.mp4 -o out/ref --scene 0.35 --json
python rea_video.py probe     ref.mp4 --json
python rea_video.py videomd   out/ref --check --json
python rea_video.py videomd   out/ref          # 从 breakdown.json 重建包
```

## 与 Rust 版的关系

逐逻辑对等，不是「大概像」：

| | Python 版 | Rust 版 |
|---|---|---|
| JSON | 标准库 `json` | 手写 `src/json.rs`（对象保序） |
| 外部调用 | `subprocess.run(list)` | `std::process::Command` argv |
| 证据采集 | 同一组 ffmpeg/ffprobe 命令 | 同左 |
| 判定 | 同一套优先级与阈值 | 同左 |
| 包生成 / 校验 | 同一套分层与 conformance 子集 | 同左 |

已验证：evidence 逐字段一致、breakdown 除 `generator.name` 外逐字段相同、
`video/*.md` 与抽帧逐字节相同、两版 `--check` 均通过。
唯一字节级差异是序列器风格（`6.0` vs `6`）导致的地图 token 估算数，见 Rust 版 README。

## 诚实边界

工具层只给**可测的证据与复刻路线**。视觉判定、反向提示词、声音分离
（UVR MDX-Net / BandIt v2）、BPM/调性、视频生成与报告渲染都不做，
也不假装成功——对应字段写 `null` / `unavailable` / `note` 说明，
需要时走 `CloudProvider` 或 Python 侧模型。

## 接 FFmpeg Client

`breakdown.json` 的 `shots[].start/duration` 可以直接变成 FFmpeg Client 的
`segments`，把分析结果喂回本地渲染层做逐镜切片 / 重拼 / 压制：

```python
import json, sys
sys.path.insert(0, "../ffmpeg-client-py")
from ffmpeg_client import FFmpegClient, Plan, Source, Segment, Output

bd = json.load(open("out/ref/breakdown.json"))
segs = [Segment(source=0, start=s["start"], duration=s["duration"])
        for s in bd["shots"]]
c = FFmpegClient("./ws")
c.add_media("./ws/clip.mp4")
r = c.execute(Plan(sources=[Source(path="clip.mp4", kind="video")],
                   segments=segs, output=Output(path="reassembled.mp4")))
```

分析层出「是什么、怎么复刻」，渲染层出「按这个方案真干」，正好串起来。
