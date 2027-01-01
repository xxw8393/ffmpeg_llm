#!/usr/bin/env python3
"""rea-video-py：VIDEO.md 工具层拆解的 Python 对等实现（标准库 + ffmpeg CLI）。

与 rea-video-rs 共用同一份 evidence / breakdown / VIDEO.md 契约，逐字段可比。
只做可测的工具层证据；视觉判定、反向提示词、声音分离与视频生成不编造。

    python rea_video.py decompose <video> -o <out> [--scene 0.35] [--json]
    python rea_video.py probe     <video> --json
    python rea_video.py videomd   <out> [--check] [--json]
"""
from __future__ import annotations

import hashlib
import json
import math
import re
import subprocess
import sys
from pathlib import Path

GENERATOR = "rea-video-py"
VERSION = "0.1.0"

FFMPEG = "ffmpeg"
FFPROBE = "ffprobe"


def run(cmd, args):
    try:
        o = subprocess.run([cmd, *args], capture_output=True, text=True, errors="replace")
        return o.stdout, o.stderr
    except OSError as e:
        return "", str(e)


def rate(s):
    if "/" in s:
        a, b = s.split("/", 1)
        try:
            d = float(b)
            if d:
                return float(a) / d
        except ValueError:
            return 0.0
    try:
        return float(s)
    except ValueError:
        return 0.0


def gcd(a, b):
    while b:
        a, b = b, a % b
    return a


# ---------------------------------------------------------------- 证据层

def source_info(path: Path):
    out, err = run(FFPROBE, ["-v", "error", "-show_format", "-show_streams",
                             "-of", "json", str(path)])
    if not out.strip():
        raise ValueError("ffprobe 失败：" + err.strip())
    j = json.loads(out)
    fmt = j.get("format", {})
    streams = j.get("streams", [])
    v = next((s for s in streams if s.get("codec_type") == "video"), None)
    a = next((s for s in streams if s.get("codec_type") == "audio"), None)
    dur = float(fmt.get("duration") or (v or {}).get("duration") or 0)
    w, h = int((v or {}).get("width") or 0), int((v or {}).get("height") or 0)
    fps = rate((v or {}).get("r_frame_rate", "0"))
    g = gcd(w, h) if w > 0 and h > 0 else 1
    aspect = f"{w // g}:{h // g}" if w > 0 and h > 0 else ""
    tags = []
    keep = ("aigc", "ai_generated", "generator", "model", "comment", "encoder")
    for holder in [fmt] + streams:
        for k, val in (holder.get("tags") or {}).items():
            if k.lower() in keep and str(val).strip():
                tags.append(f"{k.lower()}={val}")
    tags = sorted(set(tags))
    sha = hashlib.sha256(path.read_bytes()).hexdigest()
    return {"file": path.name, "duration": dur, "size": f"{w}x{h}", "fps": fps,
            "aspect": aspect, "sha256": sha, "has_audio": a is not None,
            "codec": (v or {}).get("codec_name", ""), "aigc_tags": tags}


def scene_cuts(path: Path, threshold=0.35):
    vf = f"select='gt(scene,{threshold})',showinfo"
    _, err = run(FFMPEG, ["-hide_banner", "-i", str(path), "-vf", vf,
                          "-an", "-f", "null", "-"])
    cuts = [0.0]
    for line in err.splitlines():
        i = line.find("pts_time:")
        if i < 0:
            continue
        tok = line[i + 9:].split()
        if not tok:
            continue
        try:
            t = float(tok[0])
        except ValueError:
            continue
        if t > 0.06 and (not cuts or t - cuts[-1] > 0.12):
            cuts.append(t)
    return cuts


def cadence(path: Path):
    vf = "fps=2,signalstats,metadata=print:file=-"
    out, err = run(FFMPEG, ["-hide_banner", "-i", str(path), "-vf", vf,
                            "-an", "-f", "null", "-"])
    ys = []
    for line in (out + "\n" + err).splitlines():
        i = line.find("lavfi.signalstats.YAVG=")
        if i >= 0:
            try:
                ys.append(float(line[i + 24:].strip()))
            except ValueError:
                pass
    diffs = [abs(ys[i + 1] - ys[i]) for i in range(len(ys) - 1)][:240]
    mx = max(diffs) if diffs else 0.0
    if mx < 1e-6:
        return [0] * len(diffs)
    return [round(d / mx * 9) for d in diffs]


def noise_psnr(path: Path):
    vf = "split=2[a][b];[a]hqdn3d=4:3:6:4.5[dn];[dn][b]psnr"
    _, err = run(FFMPEG, ["-hide_banner", "-i", str(path), "-vf", vf,
                          "-an", "-f", "null", "-"])
    for line in reversed(err.splitlines()):
        i = line.find("average:")
        if i >= 0:
            try:
                v = float(line[i + 8:].split()[0])
                if math.isfinite(v):
                    return v
            except (ValueError, IndexError):
                pass
    return None


def audio_evidence(path: Path):
    out, _ = run(FFMPEG, ["-hide_banner", "-i", str(path), "-af",
                          "astats=metadata=1:reset=1,ametadata=print:file=-",
                          "-vn", "-f", "null", "-"])
    rms = []
    for line in out.splitlines():
        i = line.find(".RMS_level=")
        if i >= 0:
            try:
                v = float(line[i + 11:].strip())
                if math.isfinite(v):
                    rms.append(v)
            except ValueError:
                pass
    return {"rms_mean_db": round(sum(rms) / len(rms), 6) if rms else 0.0,
            "windows": len(rms), "bpm_est": None,
            "note": "纯工具层不做 BPM/调性/唱说判定，需视觉或音频模型"}


def evidence(path: Path, threshold=0.35):
    return {"source": source_info(path), "cuts": scene_cuts(path, threshold),
            "cadence": cadence(path), "noise_psnr": noise_psnr(path),
            "audio": audio_evidence(path), "stems": "unavailable",
            "readers": ["tools"]}


# ---------------------------------------------------------------- 判定层

def cadence_std(c):
    if not c:
        return 0.0
    m = sum(c) / len(c)
    return math.sqrt(sum((x - m) ** 2 for x in c) / len(c))


def decide(aigc, noise, cstd):
    hard = list(aigc)
    ai_tag = any(("aigc=true" in t.lower() or "aigc=1" in t.lower()
                  or "ai_generated=true" in t.lower() or "ai_generated=1" in t.lower())
                 for t in hard)
    ev = []
    if hard:
        ev.append("metadata_tags=" + ",".join(hard))
    if noise is not None:
        ev.append(f"noise_psnr={noise:.2f}")
    ev.append(f"cadence_std={cstd:.2f}")
    flags = []
    noisy = (noise < 38.0) if noise is not None else None
    flat = cstd < 1.0
    if ai_tag:
        if noisy is True:
            flags.append("AIGC 标识与噪声证据冲突，需看图复核")
        return "ai_generated", 0.90, "live_action", ev, flags
    if noisy is True and not flat:
        return "live_action", 0.78, "ai_generated", ev, flags
    if noisy is True and flat:
        flags.append("噪声证据指向实拍，但画面几乎不变，需确认是否静态机位/代码动效")
        return "live_action", 0.62, "code_render", ev, flags
    if noisy is False and flat:
        return "code_render", 0.66, "ai_generated", ev, flags
    if noisy is False and not flat:
        return "ai_generated", 0.60, "code_render", ev, flags
    flags.append("缺少噪声证据（平台转码可能已抹掉），工具层不下强结论")
    return "unknown", 0.40, "live_action", ev, flags


def remake_route(made):
    return {
        "live_action": "按拍摄方案实拍（机位/景别/布光清单需视觉模型补齐）",
        "ai_generated": "用视频模型生成（反向提示词需视觉模型；按目标模型分批）",
        "code_render": "写成 Remotion 工程重建文字/布局/动效",
        "3d_render": "3D 渲染或视频模型二选一",
        "screen_capture": "自己录屏准备真实素材",
    }.get(made, "证据不足，先由 agent 看图复核再定路线")


def breakdown(ev):
    src = ev["source"]
    dur = src["duration"]
    cuts = ev["cuts"] or [0.0]
    cad = ev["cadence"]
    cstd = cadence_std(cad)
    aigc = src["aigc_tags"]
    noise = ev["noise_psnr"]
    bounds = list(cuts) + [dur]
    shots = []
    for i in range(len(bounds) - 1):
        st, en = bounds[i], max(bounds[i + 1], bounds[i])
        made, p, runner, evs, flags = decide(aigc, noise, cstd)
        n = i + 1
        shots.append({"shot": n, "start": st, "end": en, "duration": en - st,
                      "inferred": {"made": made, "p": p, "runner_up": runner,
                                   "by": "tools", "real_material": made == "live_action"},
                      "evidence": evs, "flags": flags,
                      "keyframes": [{"t": st, "kind": "first_frame"}],
                      "frames": [f"frames/{n:02d}.jpg"]})
    mix = {}
    for sh in shots:
        m = sh["inferred"]["made"]
        mix[m] = mix.get(m, 0.0) + sh["duration"]
    total = sum(mix.values())
    mix_j = {k: (v / total if total > 0 else 0.0) for k, v in mix.items()}
    conf = sum(s["inferred"]["p"] for s in shots) / max(len(shots), 1)
    oq = sum(1 for s in shots if s["flags"])
    return {"meta": src, "shots": shots, "made_mix": mix_j,
            "confidence": math.floor(conf * 100 + 0.5) / 100,
            "open_questions": oq, "readers": ["tools"], "cadence": cad,
            "cadence_std": math.floor(cstd * 100 + 0.5) / 100,
            "noise_psnr": noise, "audio": ev["audio"], "stems": "unavailable",
            "generator": {"name": GENERATOR, "version": VERSION}, "lang": "zh"}


# ---------------------------------------------------------------- VIDEO.md 包

def tokens(body):
    v = sum(0.25 if ord(ch) < 128 else 0.75 for ch in body)
    return max(int(math.ceil(v)), 1)


def fm(pairs):
    s = "---\nvideomd: 1\n"
    for k, v in pairs:
        s += f"{k}: {v}\n"
    return s + "---\n"


def write_md(p, front, body):
    p.write_text(front + "\n" + body, encoding="utf-8")


def sound_body(bd):
    a = bd["audio"]
    return (f"## 声音（工具层）\n\n- RMS 均值 {a['rms_mean_db']:.2f} dB，采样窗口 {a['windows']} 个\n"
            f"- 人声 / 音乐 / 音效分离：{bd['stems']}\n"
            "- BPM、调性、唱 vs 说、曲库来源：需音频或视觉模型，工具层不判定\n")


def rhythm_body(bd):
    line = "".join(str(x) for x in bd["cadence"])
    cuts = " ".join(f"{s['start']:.2f}" for s in bd["shots"])
    return (f"## 节奏\n\n每 0.5 秒一位数字（0=画面几乎不变，9=变化最大）：\n\n```\n{line}\n```\n\n"
            f"标准差 {bd['cadence_std']:.2f}；切点：{cuts}。\n")


def remake_body(bd):
    b = "## 复刻路线\n\n| 镜 | 制作方式（推断） | 路线 |\n|---|---|---|\n"
    for sh in bd["shots"]:
        m = sh["inferred"]["made"]
        b += f"| {sh['shot']:02d} | {m} | {remake_route(m)} |\n"
    b += ("\n生成类任务走 `CloudProvider`（先 dry-run 看调用次数/费用，确认后才付费）；"
          "工具层不生成视频。\n")
    return b


def render_package(bd, out: Path):
    (out / "video/shots").mkdir(parents=True, exist_ok=True)
    (out / "frames").mkdir(parents=True, exist_ok=True)
    shots = bd["shots"]
    n = len(shots)
    meta = bd["meta"]
    name = re.sub(r"\.(mp4|mov)$", "", meta["file"])
    dur = meta["duration"]
    written, map_lines = [], []

    tl = ""
    for sh in shots:
        i, st, en = sh["shot"], sh["start"], sh["end"]
        made = sh["inferred"]["made"]
        flag = sh["flags"]
        tl += (f"#S{i:02d} {st:.2f}-{en:.2f} | story 镜头 {i:02d} | "
               f"seen 抽帧见 frames/{i:02d}.jpg | made~ {made} | "
               f"material~ {'real' if made == 'live_action' else 'generated'} | "
               f"remake {remake_route(made)} | flag {'需复核' if flag else '-'}\n")
    tl_body = ("每镜一行；键名带 `~` 的是工具推断，不带的是画面里看得到或测得的。\n\n"
               f"```videomd-timeline\n{tl}```\n")
    write_md(out / "video/timeline.md",
             fm([("part", "timeline"), ("tokens", tokens(tl)), ("shots", n)]), tl_body)
    written.append(str(out / "video/timeline.md"))
    map_lines.append(("video/timeline.md", tokens(tl_body),
                      "Timeline: 一行一镜 · 哪镜做什么、哪些要复核"))

    for part, body, about in [
        ("sound", sound_body(bd), "Sound · 人声/音乐/音效与节拍（工具层只测包络）"),
        ("x-rhythm", rhythm_body(bd), "节奏与画面变化曲线 · 每 0.5 秒一位数字"),
        ("remake", remake_body(bd), "复刻路线 · 哪些要拍、哪些要生成、哪些要代码"),
    ]:
        write_md(out / f"video/{part}.md", fm([("part", part), ("tokens", tokens(body))]), body)
        written.append(str(out / f"video/{part}.md"))
        map_lines.append((f"video/{part}.md", tokens(body), about))

    shot_tk = []
    for sh in shots:
        i, st, en = sh["shot"], sh["start"], sh["end"]
        inf = sh["inferred"]
        body = "## 看得到的 / 测得的\n\n"
        body += f"- 时间 {st:.2f}–{en:.2f}s（{en - st:.2f}s）\n- 首帧 `frames/{i:02d}.jpg`\n"
        body += "\n## 推断和依据\n\n"
        body += f"- `made~` {inf['made']}（p={inf['p']:.2f}，次选 {inf['runner_up']}，由 tools 判定）\n"
        for e in sh["evidence"]:
            body += f"- 证据：{e}\n"
        for x in sh["flags"]:
            body += f"- ⚠ {x}\n"
        body += "\n## 复刻\n\n"
        body += f"- {remake_route(inf['made'])}\n"
        body += "- 反向提示词需要视觉模型（Gemini / 豆包）或能看图的 agent；工具层不编造画面描述。\n"
        write_md(out / f"video/shots/{i:02d}.md",
                 fm([("part", "shot"), ("tokens", tokens(body)), ("shot", i),
                     ("start", f"{st:.2f}"), ("end", f"{en:.2f}"),
                     ("duration", f"{en - st:.2f}")]), body)
        written.append(str(out / f"video/shots/{i:02d}.md"))
        shot_tk.append(tokens(body))
    avg = sum(shot_tk) // len(shot_tk) if shot_tk else 0
    map_lines.append(("video/shots/*.md", avg,
                      "每镜详情，每文件 token 见 front matter · 核实某一镜才打开"))
    raw = json.dumps(bd, ensure_ascii=False, indent=2)
    (out / "breakdown.json").write_text(raw, encoding="utf-8")
    written.append(str(out / "breakdown.json"))
    compact = json.dumps(bd, ensure_ascii=False, separators=(",", ":"))
    map_lines.append(("breakdown.json", tokens(compact), "完整原始数据 · 给程序读"))
    map_lines.append(("frames/", -1, "抽帧 · 人工看图复核"))

    mix_s = "{" + ", ".join(f"{k}: {v:.2f}" for k, v in bd["made_mix"].items()) + "}"
    card = fm([
        ("name", json.dumps(name, ensure_ascii=False)),
        ("description", ">-\n  " + f"{dur:.1f} 秒、{n} 个镜头的工具层拆解；制作方式判定来自可测证据，未接视觉模型。"),
        ("source", "{file: %s, duration: %.2f, size: %s, fps: %.2f, aspect: '%s', sha256: %s}"
         % (meta["file"], dur, meta["size"], meta["fps"], meta["aspect"], meta["sha256"])),
        ("shots", n), ("lang", "zh"), ("made_mix", mix_s),
        ("confidence", f"{bd['confidence']:.2f}"), ("readers", "[tools]"),
        ("open_questions", bd["open_questions"]),
        ("generator", "{name: %s, version: %s}" % (GENERATOR, VERSION)),
    ])
    m = "```videomd-map\n"
    for p, t, a in map_lines:
        m += f"{p} | {'-' if t < 0 else t} | {a}\n"
    m += "```\n"
    nps = f"{bd['noise_psnr']:.2f}" if bd["noise_psnr"] is not None else "n/a"
    body = (
        f"## 结论\n\n工具层拆出 **{n} 个镜头**，按时长的制作方式占比见卡片 `made_mix`。"
        f"噪声证据代理 `noise_psnr={nps}`，画面变化曲线标准差 {bd['cadence_std']:.2f}。"
        "AIGC 标识等硬证据优先于「看起来像」；证据冲突的镜头已在时间线标 `flag`。\n\n"
        f"## 开放问题\n\n{bd['open_questions']} 个镜头需要看图复核。工具层不接视觉模型，"
        "不编造画面描述、反向提示词、BPM/调性与唱说分类。\n\n"
        f"## 地图\n\n{m}\n从 L0 卡片读起，只在问题需要时打开下一层；`video/shots/*.md` 核实单镜才读。\n")
    write_md(out / "VIDEO.md", card, body)
    written.insert(0, str(out / "VIDEO.md"))
    return written


def extract_frames(input_path: Path, bd, out: Path):
    made = []
    for sh in bd["shots"]:
        i, st = sh["shot"], sh["start"]
        dst = out / f"frames/{i:02d}.jpg"
        _, err = run(FFMPEG, ["-hide_banner", "-loglevel", "error", "-y",
                              "-ss", f"{st + 0.02:.3f}", "-i", str(input_path),
                              "-frames:v", "1", "-q:v", "3", str(dst)])
        if dst.is_file():
            made.append(f"frames/{i:02d}.jpg")
        elif err.strip():
            print(f"[frames] 镜 {i} 抽帧失败：{err.strip().splitlines()[-1]}", file=sys.stderr)
    return made


def check_package(out: Path):
    issues = []
    root = out / "VIDEO.md"
    if not root.is_file():
        return ["缺少 VIDEO.md（L0 卡片 + L1 地图）"]
    text = root.read_text(encoding="utf-8")
    if not text.startswith("---\nvideomd: 1\n"):
        issues.append("VIDEO.md front matter 缺 videomd: 1")
    m = re.search(r"^shots: (\d+)$", text, re.M)
    n_card = int(m.group(1)) if m else 0
    mb = re.search(r"```videomd-map\n(.*?)```", text, re.S)
    map_lines = [l for l in (mb.group(1).splitlines() if mb else []) if " | " in l]
    if not map_lines:
        issues.append("缺 videomd-map 块或块内无条目")
    covered = []
    for line in map_lines:
        parts = line.split(" | ", 2)
        if len(parts) != 3:
            issues.append(f"地图行格式错：{line}")
            continue
        p, t = parts[0].strip(), parts[1]
        if p.startswith("/") or ".." in p:
            issues.append(f"地图路径非相对：{p}")
        if t != "-" and not re.fullmatch(r"-?\d+", t):
            issues.append(f"地图 token 非整数或 -：{line}")
        covered.append(p)
        if not any(c in p for c in "*?[") and not (out / p).exists():
            issues.append(f"地图路径不存在：{p}")
    for p in sorted((out / "video").glob("*.md")):
        rel = f"video/{p.name}"
        if not any(c == rel or "*" in c for c in covered):
            issues.append(f"地图未覆盖 {rel}")
        t = p.read_text(encoding="utf-8")
        if not t.startswith("---\nvideomd: 1\n"):
            issues.append(f"{rel} 缺 videomd: 1")
        for key in ("part: ", "tokens: "):
            if key not in t:
                issues.append(f"{rel} 缺 {key.strip()}")
    tl = (out / "video/timeline.md").read_text(encoding="utf-8")
    tb = re.search(r"```videomd-timeline\n(.*?)```", tl, re.S)
    lines = [l for l in (tb.group(1).splitlines() if tb else []) if l.startswith("#S")]
    if len(lines) != n_card:
        issues.append(f"时间线 {len(lines)} 行 ≠ 卡片 shots {n_card}")
    prev = 0
    for i, l in enumerate(lines):
        head = l.split(" | ")[0]
        num = int(head[2:].split()[0])
        if num <= prev:
            issues.append(f"镜号未严格递增：{head}")
        prev = num
        rng = head.split()[1]
        a, b = (float(x) for x in rng.split("-", 1))
        if b < a:
            issues.append(f"镜 {i + 1} 结束早于开始：{rng}")
        sf = out / f"video/shots/{num:02d}.md"
        if not sf.is_file():
            issues.append(f"镜 {num} 缺 shot 文件")
        else:
            t = sf.read_text(encoding="utf-8")
            sm = re.search(r"^start: ([\d.]+)$", t, re.M)
            em = re.search(r"^end: ([\d.]+)$", t, re.M)
            if sm and em and (abs(float(sm.group(1)) - a) > 0.06 or abs(float(em.group(1)) - b) > 0.06):
                issues.append(f"镜 {num} 的 shot 文件与时间线时间不一致")
            for fr in re.findall(r"`(frames/[^`]+)`", t):
                if not (out / fr).exists():
                    issues.append(f"镜 {num} 引用了不存在的帧 {fr}")
    for p in sorted((out / "video/shots").glob("*.md")):
        num = int(p.stem)
        if not any(l[2:].startswith(f"{num:02d}") for l in lines):
            issues.append(f"shot {num:02d}.md 没有时间线行")
    return issues


def decompose(input_path: Path, out: Path, threshold=0.35):
    ev = evidence(input_path, threshold)
    bd = breakdown(ev)
    files = render_package(bd, out)
    extract_frames(input_path, bd, out)
    issues = check_package(out)
    if issues:
        raise ValueError("生成的包未通过校验：" + "；".join(issues))
    return bd, files


# ---------------------------------------------------------------- CLI

USAGE = f"""rea-video-py {VERSION} — 工具层视频拆解 → VIDEO.md 包（标准库 + ffmpeg）

用法：
  python rea_video.py decompose <video> -o <out> [--scene 0.35] [--json]
  python rea_video.py probe     <video> --json
  python rea_video.py videomd   <out> [--check] [--json]

说明：只做可测的工具层证据（切镜/帧节奏/噪声代理/AIGC 元数据/音频包络）。
     视觉判定、反向提示词、声音分离与视频生成走 CloudProvider / Python 侧，不编造。"""


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print(USAGE)
        return 0
    cmd, pos, out, scene, as_json, check = argv[0], [], Path("out/ref"), 0.35, False, False
    i = 1
    while i < len(argv):
        x = argv[i]
        if x in ("-o", "--out"):
            i += 1
            out = Path(argv[i])
        elif x == "--scene":
            i += 1
            scene = float(argv[i])
        elif x == "--json":
            as_json = True
        elif x == "--check":
            check = True
        elif x.startswith("-"):
            print("未知选项：" + x, file=sys.stderr)
            return 1
        else:
            pos.append(x)
        i += 1
    try:
        if cmd == "probe":
            print(json.dumps(evidence(Path(pos[0]), scene), ensure_ascii=False, indent=2))
        elif cmd == "decompose":
            bd, files = decompose(Path(pos[0]), out, scene)
            if as_json:
                print(json.dumps({"ok": True, "package": str(out), "shots": len(bd["shots"]),
                                  "confidence": bd["confidence"], "files": files},
                                 ensure_ascii=False, indent=2))
            else:
                print(f"拆解完成：{len(bd['shots'])} 个镜头 → {out}\n写出的文件：\n  " + "\n  ".join(files))
        elif cmd == "videomd":
            pkg = Path(pos[0])
            if check:
                issues = check_package(pkg)
                if as_json:
                    print(json.dumps({"ok": not issues, "issues": issues}, ensure_ascii=False, indent=2))
                elif issues:
                    print(f"❌ {len(issues)} 个问题：\n  " + "\n  ".join(issues))
                    return 1
                else:
                    print("✅ VIDEO.md 包校验通过")
            else:
                bd = json.loads((pkg / "breakdown.json").read_text(encoding="utf-8"))
                files = render_package(bd, pkg)
                if as_json:
                    print(json.dumps({"ok": True, "files": files}, ensure_ascii=False, indent=2))
                else:
                    print(f"已从 breakdown.json 重建 VIDEO.md 包（{len(files)} 个文件）")
        else:
            print("未知命令：" + cmd, file=sys.stderr)
            return 1
    except (OSError, ValueError, KeyError, IndexError) as e:
        print("错误：" + str(e), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
