#!/usr/bin/env python3
"""端到端演示：无需 API Key，真调系统 FFmpeg 跑通三十项能力。

    python examples/demo.py
产物落在 examples/demo_output/、demo_output_v2/、demo_output_v3/、demo_output_v4/。
①~⑦ 基础能力，⑧~⑬ 常见操作，⑭~㉓ 本轮补齐的混音/旋转/文字/封面/HLS/多输出等，
㉔ 演示 P0 的「不会就说不会」，㉕~㉚ 演示 v0.4 双模后端与异步任务层
（本地链路桩，不联网 / 不要 Key；产物是本机近似转码，不是真实云端 AI 结果）。
全程自然语言驱动离线规则规划器，换成 OpenAIPlanner 即可接真实 LLM。
"""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from ffmpeg_client import (FFmpegClient, Plan, Source, Output, Overlay, Keyframe,  # noqa: E402
                           mock_cloud_client)
from ffmpeg_client.client import ChatResult  # noqa: E402
from ffmpeg_client.llm import RulePlanner  # noqa: E402
from ffmpeg_client.runner import FFMPEG, keyframe_times  # noqa: E402

WS = ROOT / "demo_output"
WS.mkdir(exist_ok=True)


def sh(*args: str) -> None:
    subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y", *args],
                   shell=False, check=True, capture_output=True)


def make_assets() -> None:
    sh("-f", "lavfi", "-i", "sine=frequency=440:duration=3",
       "-c:a", "libmp3lame", str(WS / "tone.mp3"))
    sh("-f", "lavfi", "-i", "color=c=0x1b3a5c:s=640x360",
       "-frames:v", "1", str(WS / "bg.png"))


def as_result(r, notes: str, keyframes=None) -> ChatResult:
    return ChatResult(
        ok=r.ok, argv=r.argv,
        command=" ".join(str(a) for a in r.argv),
        output_path=r.output_path, notes=notes,
        warnings=r.warnings, stderr_tail=r.stderr_tail, error=r.error,
        keyframes=keyframes or [],
    )


def main() -> int:
    make_assets()
    client = FFmpegClient(WS, planner=RulePlanner())
    client.add_media(WS / "tone.mp3")
    client.add_media(WS / "bg.png")
    passed, total = 0, 0

    def check(title: str, res: ChatResult) -> ChatResult:
        nonlocal passed, total
        total += 1
        passed += 1 if res.ok else 0
        print(f"\n{'=' * 66}\n{title}\n{'=' * 66}")
        print(res.summary())
        cmd = res.command
        print("命令（节选）：", cmd[:420] + (" ..." if len(cmd) > 420 else ""))
        if not res.ok and res.stderr_tail:
            print("FFmpeg 日志尾部：\n" + res.stderr_tail[-1200:])
        return res

    # ① 自然语言 → 命令预览（不落盘）
    check("① 自然语言 → 命令预览（dry-run）",
          client.chat("把 tone.mp3 做成 1080p 黑底视频，在第 1 秒和 2 秒打关键帧",
                      dry_run=True))

    # ② 音频转视频 + 强制编码关键帧，真跑并回读 I 帧时间戳
    r2 = check("② 音频配黑底画面 + 强制 I 帧（真跑）",
               client.chat("把 tone.mp3 做成 720p 黑底视频，在第 1 秒和 2 秒打关键帧"))
    if r2.ok:
        print("ffprobe 实测 I 帧时间点：", keyframe_times(r2.output_path)[:12])

    # ③ 音频 → 波形可视化视频
    check("③ 音频转动态波形视频",
          client.chat("把 tone.mp3 生成动态波形视频，720p，保存为 waves.mp4"))

    # ④ 手写 Plan：动画关键帧（图层从左上滑到右下）
    p4 = Plan(
        sources=[
            Source(path="tone.mp3", kind="audio"),
            Source(kind="color", color="0x102030", size="1280x720", fps=30),
            Source(path="bg.png", kind="image", size="1280x720", fps=30),
        ],
        main_video=1, main_audio=0,
        overlays=[Overlay(source=2, scale="320:180", keyframes=[
            Keyframe(t=0, x=0, y=0),
            Keyframe(t=1.5, x=480, y=270),
            Keyframe(t=3, x=960, y=540),
        ])],
        output=Output(path="motion.mp4", width=1280, height=720,
                      force_keyframes=[0, 1.5, 3], preset="veryfast"),
        notes="图层按 0/1.5/3 秒三个关键帧做位移插值，同时打编码 I 帧",
    )
    r4 = client.execute(p4)
    check("④ 动画关键帧：图层位移插值（真跑）",
          as_result(r4, p4.notes, keyframe_times(r4.output_path) if r4.ok else []))

    # ⑤ 格式转换 mp4 → webm
    p5 = Plan(sources=[Source(path="motion.mp4", kind="video")],
              output=Output(path="motion.webm", format="webm",
                            width=640, height=360, duration=2, mute=True))
    check("⑤ 格式转换 mp4 → webm（真跑）",
          as_result(client.execute(p5), "转码 + 静音 + 截取 2 秒"))

    # ⑥ 拼接 + 0.5s 转场
    if (WS / "out.mp4").is_file() and (WS / "waves.mp4").is_file():
        p6 = Plan(
            sources=[Source(path="out.mp4", kind="video"),
                     Source(path="waves.mp4", kind="video")],
            timeline=[0, 1], transition=0.5,
            output=Output(path="joined.mp4", width=640, height=360,
                          mute=True, preset="veryfast"),
        )
        check("⑥ 两段拼接 + 0.5s 淡入淡出（真跑）",
              as_result(client.execute(p6), "xfade 转场拼接"))
    else:
        print("\n跳过 ⑥：未找到 out.mp4 / waves.mp4")

    # ⑦ 提取音频为 wav（音量减半）
    p7 = Plan(sources=[Source(path="tone.mp3", kind="audio")],
              output=Output(path="tone.wav", format="wav", volume=0.5))
    check("⑦ 音频格式转换 mp3 → wav（真跑）",
          as_result(client.execute(p7), "纯音频输出，音量 0.5"))

    p2, t2 = run_v2()
    passed += p2
    total += t2
    p3, t3 = run_v3()
    passed += p3
    total += t3
    p4, t4 = run_v4()
    passed += p4
    total += t4
    print(f"\n结果：{passed}/{total} 个用例通过")
    print(f"产物目录：{WS}、{ROOT / 'demo_output_v2'}、"
          f"{ROOT / 'demo_output_v3'}、{ROOT / 'demo_output_v4'}")
    return 0 if passed == total else 1


def run_v2() -> tuple[int, int]:
    """方向①补进来的常见操作，全部用自然语言驱动。"""
    import shutil

    WS2 = ROOT / "demo_output_v2"
    if WS2.exists():
        shutil.rmtree(WS2)
    WS2.mkdir()

    def sh2(*args: str) -> None:
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y", *args],
                       shell=False, check=True, capture_output=True)

    sh2("-f", "lavfi", "-i", "testsrc=s=320x240:r=25:d=4",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "28",
        "-c:a", "aac", "-shortest", str(WS2 / "clip.mp4"))
    sh2("-f", "lavfi", "-i", "color=c=green:s=48x48",
        "-frames:v", "1", str(WS2 / "logo.png"))
    (WS2 / "sub.srt").write_text(
        "1\n00:00:01,000 --> 00:00:03,000\nHello\n", encoding="utf-8")

    client = FFmpegClient(WS2, planner=RulePlanner())
    for name in ("clip.mp4", "logo.png", "sub.srt"):
        client.add_media(WS2 / name)

    cases = [
        ("⑧ 裁剪一段 + 同素材多段拼接",
         "把 clip.mp4 的 0~2 秒和 2~4 秒拼起来，输出 cut.mp4"),
        ("⑨ 快进 2 倍", "快进 2 倍，保存为 fast.mp4"),
        ("⑩ 慢放 0.5 倍", "慢放 0.5 倍，保存为 slow.mp4"),
        ("⑪ 字幕整体延后 1 秒（烧录）",
         "字幕 sub.srt 延后 1 秒，静音，保存为 sub.mp4"),
        ("⑫ 半透明水印 + 720p 铺满缩放",
         "右下角加水印，透明度 50%，缩到 720p 铺满不留黑边，保存为 wm.mp4"),
        ("⑬ 画质档 + 体积上限 + 转 avi",
         "高画质，压缩到 2MB，转成 avi，保存为 small.avi"),
    ]
    passed = 0
    for title, text in cases:
        r = client.chat(text)
        passed += 1 if r.ok else 0
        print(f"\n{'=' * 66}\n{title}\n{'=' * 66}")
        print("需求：", text)
        print(r.summary())
        print("命令（节选）：", r.command[:380] + (" ..." if len(r.command) > 380 else ""))
        if not r.ok and r.stderr_tail:
            print("FFmpeg 日志尾部：\n" + r.stderr_tail[-800:])
    return passed, len(cases)


def run_v3() -> tuple[int, int]:
    """本轮补齐的能力，全部用上一轮那 15 句「原本零识别」的说法驱动。"""
    import shutil

    WS3 = ROOT / "demo_output_v3"
    if WS3.exists():
        shutil.rmtree(WS3)
    WS3.mkdir()

    def sh3(*args: str) -> None:
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y", *args],
                       shell=False, check=True, capture_output=True)

    sh3("-f", "lavfi", "-i", "testsrc=s=320x240:r=25:d=2",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "28",
        "-c:a", "aac", "-shortest", str(WS3 / "clip.mp4"))
    sh3("-f", "lavfi", "-i", "sine=frequency=220:duration=2",
        "-c:a", "libmp3lame", str(WS3 / "bgm.mp3"))
    sh3("-f", "lavfi", "-i", "color=c=green:s=48x48",
        "-frames:v", "1", str(WS3 / "logo.png"))
    (WS3 / "sub.srt").write_text(
        "1\n00:00:00,500 --> 00:00:01,500\nHi\n", encoding="utf-8")

    client = FFmpegClient(WS3, planner=RulePlanner())
    for name in ("clip.mp4", "bgm.mp3", "logo.png", "sub.srt"):
        client.add_media(WS3 / name)

    cases = [
        ("⑭ 背景音乐混音 + 响度归一化",
         "加个背景音乐 bgm.mp3，声音小一点，音量归一化到 -16 LUFS，保存为 mix.mp4"),
        ("⑮ 旋转 + 翻转", "画面旋转 90 度，保存为 rot.mp4"),
        ("⑯ 基础调色 + 画面文字",
         "画面调亮一点，加点对比度，在画面上写一行标题文字，保存为 title.mp4"),
        ("⑰ 黑场淡入淡出", "开头淡入，结尾淡出黑场，保存为 fade.mp4"),
        ("⑱ 倒放", "倒放这个视频，保存为 rev.mp4"),
        ("⑲ 提取封面帧", "提取第 1 秒的封面图"),
        ("⑳ 竖屏模糊背景", "做成 9:16 竖屏，两边加模糊背景，保存为 vert.mp4"),
        ("㉑ 多输出 / 多码率", "导出 1080p 和 720p 两个版本"),
        ("㉒ HLS 切片", "切成 HLS 切片用于网页播放"),
        ("㉓ 降噪（自定义滤镜逃生口）", "给视频降噪，保存为 denoise.mp4"),
    ]
    passed = 0
    for title, text in cases:
        r = client.chat(text)
        passed += 1 if r.ok else 0
        print(f"\n{'=' * 66}\n{title}\n{'=' * 66}")
        print("需求：", text)
        print(r.summary())
        print("命令（节选）：", r.command[:360] + (" ..." if len(r.command) > 360 else ""))
        if not r.ok and r.stderr_tail:
            print("FFmpeg 日志尾部：\n" + r.stderr_tail[-700:])

    # P0：明确不支持 / 零识别，两种都不该假装成功
    print(f"\n{'=' * 66}\n㉔ P0 诚实性：不会就说不会\n{'=' * 66}")
    for text, want in (("给视频做个实时推流到 RTMP", "unsupported"),
                       ("把 GOP 调成 30", "unrecognized")):
        r = client.chat(text, dry_run=True)
        good = r.status == want and not r.ok
        passed += 1 if good else 0
        print(f"  {text}\n    status={r.status} ok={r.ok} → {'✅ 正确拒绝' if good else '❌ 不该通过'}")
        print("   ", r.summary().replace("\n", "\n    "))
    return passed, len(cases) + 2


def run_v4() -> tuple[int, int]:
    """v0.4 双模后端 + 异步任务层（本地链路桩，不联网 / 不要 Key）。"""
    WS4 = ROOT / "demo_output_v4"
    WS4.mkdir(exist_ok=True)
    sh("-f", "lavfi", "-i", "testsrc=s=160x120:r=10:d=1",
       "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
       "-c:v", "libx264", "-preset", "ultrafast", "-crf", "35",
       "-c:a", "aac", "-shortest", str(WS4 / "clip.mp4"))

    cc = mock_cloud_client(WS4, delay=0.15)
    cc.add_media(WS4 / "clip.mp4")
    passed = 0
    cases = [
        ("㉕ 云端超分（submit→poll→fetch 真跑）", "把这个视频超分增强到 1080p"),
        ("㉖ 云端语音转字幕", "语音转字幕，生成 SRT"),
        ("㉗ 云端人声分离", "把人声和背景音分离"),
    ]
    print(f"\n{'=' * 66}\nD. 双模后端（本地链路桩，不联网 / 不要 Key）\n{'=' * 66}")
    for title, text in cases:
        r = cc.chat(text)
        good = (r.ok and r.backend == "cloud" and r.task is not None
                and r.task.get("state") == "succeeded" and bool(r.outputs))
        passed += 1 if good else 0
        print(f"\n{'=' * 66}\n{title}\n{'=' * 66}")
        print("需求：", text)
        print(r.summary())
        print("任务：", {k: r.task.get(k) for k in
                       ("task_id", "op", "state", "poll_count")} if r.task else "无")

    # 没配 provider：明确拒绝，绝不静默降级成本地近似
    local = FFmpegClient(WS4, planner=RulePlanner())
    local.add_media(WS4 / "clip.mp4")
    r = local.chat("把这个视频超分增强到 1080p")
    good = r.status == "cloud_unavailable" and not r.ok
    passed += 1 if good else 0
    print(f"\n{'=' * 66}\n㉘ 无 provider 显式拒绝（不静默降级）\n{'=' * 66}")
    print(r.summary())
    print(f"  → {'✅ 正确拒绝' if good else '❌ 不该通过'}")

    # backend 覆盖回本地
    r = local.chat("把这个视频超分增强到 1080p", dry_run=True,
                   backend_override="local")
    good = r.ok and r.backend == "local" and "ffmpeg" in r.command
    passed += 1 if good else 0
    print(f"\n{'=' * 66}\n㉙ backend 强制本地（退回本机 FFmpeg）\n{'=' * 66}")
    print(r.summary())
    print(f"  → {'✅ 已退回本地' if good else '❌ 失败'}")

    # dry-run 不提交
    r = cc.chat("做一段高光智剪", dry_run=True)
    good = r.ok and (r.task or {}).get("task_id") == "task_dry_run"
    passed += 1 if good else 0
    print(f"\n{'=' * 66}\n㉚ 云端 dry-run（只出任务契约，不提交）\n{'=' * 66}")
    print(r.summary())
    print(f"  → {'✅ 未提交' if good else '❌ 失败'}")

    # v0.4.1：原文与语义细节要随任务透传给 provider
    print(f"\n{'=' * 66}\nE. 云端语义透传（原话 / 条数 / 时长 / 风格）\n{'=' * 66}")
    text = "剪 3 个 15 秒高光，偏燃向，做成竖屏"
    r = cc.chat(text)
    params = (r.task or {}).get("params", {})
    good = (r.ok and params.get("prompt") == text
            and params.get("clip_count") == 3
            and params.get("clip_duration_s") == 15.0
            and params.get("style") == "energetic"
            and params.get("aspect_ratio") == "9:16"
            and "notes" in params)
    passed += 1 if good else 0
    print("需求：", text)
    print("透传参数：", {k: params.get(k) for k in
          ("prompt", "notes", "clip_count", "clip_duration_s", "style", "aspect_ratio")})
    print(f"  → {'✅ 语义完整送达' if good else '❌ 语义丢失'}")

    # 手写 Plan 没原文时至少带 notes，不编造 prompt
    plan = Plan(sources=[Source(path="clip.mp4", kind="video")],
                backend="cloud", cloud_op="highlights",
                cloud_params={"clip_count": 2},
                output=Output(path="hl.mp4"), notes="手写计划说明")
    rec = cc.submit_task(plan)
    good = (rec.params.get("clip_count") == 2
            and rec.params.get("notes") == "手写计划说明"
            and "prompt" not in rec.params)
    passed += 1 if good else 0
    print("\n手写 Plan 分步提交：", {k: rec.params.get(k) for k in
          ("clip_count", "notes", "prompt")})
    print(f"  → {'✅ 不编造原文' if good else '❌ 失败'}")

    return passed, len(cases) + 5


if __name__ == "__main__":
    sys.exit(main())
