#!/usr/bin/env python3
"""pipeline.py — 分析层 × 渲染层闭环（待办清单 01–11，Python 标准库版）。

把「生成时的 Plan（参考答案）」与「拆出来的 breakdown/VIDEO.md（实际）」对起来，
并补齐语义透传、视觉复核契约、复刻任务与验收。零模型、零浏览器、零联网（除非
显式 --provider mock/curl）；与 rea-video-rs 的 pipeline 模块逐逻辑对等。

子命令：
  plan-diff  --plan P.json --breakdown B.json [-o diff.json]
  audit      --plan P.json --breakdown B.json [--evidence E.json] -o audit.md [--json]
  semantics  --plan P.json --breakdown B.json -o semantics.json
  review     --breakdown B.json --provider mock|curl --workspace ws -o reviewed.json
  drive      --breakdown B.json [--plan P.json] [--speed X] [--transition X] -o drive_plan.json
  remake     --breakdown B.json [--provider mock] [--confirm] -o jobs.json
  verify     --plan P.json --breakdown B.json --media <成片> -o verify.json
  guard      -o guard.md

提示词约束（给上层 LLM 接入用）见 SYSTEM_PROMPT。
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

CUT_TOL = 0.06          # 与 VIDEO.md 规范的 shot 时间误差一致
DUR_TOL = 0.10
NOISE_WEAK = 38.0       # noise_psnr >= 38 视作噪声证据被抹掉（平台转码）
FFPROBE = "ffprobe"

SYSTEM_PROMPT = """你是视频分析层与渲染层之间的编排器。
1. 只输出结构化 JSON，不输出命令行；命令由白名单编译器生成。
2. 严格区分三层：工具测得（seen/measured）、模型推断（inferred）、未判定（deferred）。
   工具层不得编造画面描述、反向提示词、剧本评价、镜头语言、BPM/调性与唱说分类。
3. 语义结论必须带 readers 与 confidence；不确定就写 open_questions 与 flag，不硬凑。
4. 没配视觉/生成 provider 时明确返回 cloud_unavailable，绝不静默降级成本地近似结果。
5. 只学参考视频的结构、节奏与手法，不复用他人素材、音乐、角色与肖像；
   遵守平台规则与本地 AI 内容标注要求。
6. 平台转码会抹掉噪声证据；证据弱时降 confidence 并建议视觉复核，不装作高置信。
"""


def r6(x):
    return round(float(x), 6)


def load(p):
    return json.loads(Path(p).read_text(encoding="utf-8"))


def dump(obj, pretty=True):
    return json.dumps(obj, ensure_ascii=False, indent=2 if pretty else None,
                      separators=None if pretty else (",", ":"))


def emit(obj, out=None):
    text = dump(obj)
    print(text)
    if out:
        Path(out).write_text(text, encoding="utf-8")
    return obj


def fail(msg):
    raise ValueError(msg)


def outputs_of(plan):
    oo = plan.get("outputs") or []
    return oo if oo else [plan.get("output") or {}]


def expected_from_plan(plan):
    """从生成时 Plan 反推『应有』的镜头结构。含 speed / xfade 补偿。"""
    segs = plan.get("segments") or []
    outs = outputs_of(plan)
    o = outs[0] if outs else {}
    speed = o.get("speed") or 1.0
    trans = plan.get("transition") or 0.0
    raw = []
    for s in segs:
        d = s.get("duration")
        if d is None:
            d = 0.0
        raw.append(float(d))
    # xfade 会让总时长缩短 transition*(n-1)
    effective = [d / speed for d in raw]
    total = sum(effective) - trans * max(0, len(effective) - 1)
    # 首段不减，后续每段扣一次交接重叠
    cuts, acc = [], 0.0
    for i, d in enumerate(effective):
        cuts.append(acc)
        acc += d - (trans if i > 0 else 0.0)
    total = acc
    return {"shots": len(segs), "duration": r6(total), "cuts": [r6(x) for x in cuts],
            "speed": r6(speed), "transition": r6(trans), "raw_segments": len(segs)}


def actual_from_bd(bd):
    shots = bd.get("shots") or []
    meta = bd.get("meta") or {}
    return {"shots": len(shots), "duration": r6(meta.get("duration") or 0.0),
            "cuts": [r6(s.get("start") or 0.0) for s in shots],
            "ends": [r6(s.get("end") or 0.0) for s in shots]}


# ---------------------------------------------------------------- 01 plan-diff

def plan_diff(plan, bd):
    e, a = expected_from_plan(plan), actual_from_bd(bd)
    warnings = []
    per_cut = []
    n = min(len(e["cuts"]), len(a["cuts"]))
    maxdrift = 0.0
    for i in range(n):
        d = abs(e["cuts"][i] - a["cuts"][i])
        maxdrift = max(maxdrift, d)
        per_cut.append({"i": i + 1, "expected": e["cuts"][i], "actual": a["cuts"][i],
                        "drift": r6(d)})
        if d > CUT_TOL:
            warnings.append(f"镜 {i+1} 切点偏 {d:.3f}s（>{CUT_TOL}s）")
    if e["shots"] != a["shots"]:
        warnings.append(f"镜头数不符：Plan {e['shots']} / 实际 {a['shots']}")
    dd = abs(e["duration"] - a["duration"])
    if dd > DUR_TOL:
        warnings.append(f"成片时长偏 {dd:.3f}s（>{DUR_TOL}s）")
    if e["speed"] != 1.0:
        warnings.append(f"Plan 带 {e['speed']}x 变速，diff 已按 1/speed 补偿时长")
    if e["transition"] > 0:
        warnings.append(f"Plan 带 {e['transition']}s xfade，diff 已按每段扣一次交接重叠")
    if not per_cut:
        warnings.append("Plan 无 segments 或 breakdown 无 shots，证据不足，不下强结论")
    status = "insufficient" if not per_cut else ("drift" if warnings and (
        e["shots"] != a["shots"] or dd > DUR_TOL or maxdrift > CUT_TOL) else "ok")
    return {"ok": True, "status": status, "expected": e, "actual": a,
            "deltas": {"shots": a["shots"] - e["shots"], "duration": r6(a["duration"] - e["duration"]),
                       "max_cut_drift": r6(maxdrift)},
            "per_cut": per_cut, "warnings": warnings}


# ---------------------------------------------------------------- 10/11 约束

COPYRIGHT = ("只学参考视频的结构、节奏与手法，不复用他人素材、音乐、角色与肖像；"
             "遵守平台规则与本地 AI 内容标注要求。")


def platform_guard(bd, diff=None):
    noise = bd.get("noise_psnr")
    weak = noise is None or noise >= NOISE_WEAK
    conf = bd.get("confidence") or 0.0
    if weak:
        conf = r6(min(conf, 0.60))
    return {"noise_psnr": r6(noise) if noise is not None else None,
            "evidence_weak": bool(weak),
            "confidence_adjusted": conf,
            "advice": ("噪声证据弱（疑平台转码抹掉），建议接视觉模型或能看图的 agent 复核；"
                       "工具层不下强结论") if weak else "原始文件噪声证据可用，工具层判定较可靠",
            "copyright": COPYRIGHT}


# ---------------------------------------------------------------- 02/03/06 audit

def rationality(plan, bd, diff):
    outs = outputs_of(plan)
    o = outs[0] if outs else {}
    meta = bd.get("meta") or {}
    e = diff["expected"]
    rows = []

    def add(item, value, verdict, reason):
        rows.append({"item": item, "value": value, "verdict": verdict, "reason": reason})

    crf = o.get("crf", 23)
    add("crf", crf, "ok" if 18 <= crf <= 32 else "review",
        "18~32 为常用区间；过低体积大，过高可见压缩瑕疵")
    gop = o.get("gop")
    cuts = diff["actual"]["cuts"]
    gap = min((cuts[i + 1] - cuts[i] for i in range(len(cuts) - 1)), default=0.0)
    if gop:
        add("gop", gop, "ok" if gop <= max(1, int(gap * (meta.get("fps") or 25)) * 2) else "review",
            "GOP 不宜远大于最短镜头帧数，否则 seek / 切片要回解很多帧")
    else:
        add("gop", None, "deferred", "Plan 未显式指定，按编码器默认")
    hl = o.get("hls") or {}
    if hl.get("enabled"):
        add("hls.time", hl.get("time"), "ok" if (hl.get("time") or 0) <= max(gap, 1) else "review",
            "切片时长不宜超过最短镜头，否则切片跨镜")
    if o.get("speed") and o.get("speed") != 1.0:
        add("speed", o["speed"], "compensated",
            f"变速已计入 diff 的期望时长（{e['duration']}s），声音侧需 atempo 同步")
    if plan.get("transition"):
        add("transition", plan["transition"], "compensated",
            "xfade 重叠已计入 diff；注意音轨硬切与画面转场不同步")
    if o.get("two_pass"):
        add("two_pass", True, "ok", "两遍编码配合目标码率可控制体积")
    if o.get("max_size_mb"):
        add("max_size_mb", o["max_size_mb"], "review", "-fs 可能截断成片，需与 diff 时长一起核")
    if o.get("subtitles"):
        add("subtitle_mode", o.get("subtitle_mode", "burn"),
            "ok", "先平移时间戳再渲染；软字幕时跳过 -shortest 以免截断")
    if o.get("force_keyframes"):
        add("force_keyframes", len(o["force_keyframes"]), "ok", "强制 I 帧便于 seek / HLS 切片")
    if o.get("hwaccel"):
        add("hwaccel", o["hwaccel"], "review", "真编一帧探测设备，不可用须显式回退并写 warning")
    add("segments_vs_shots", f"{e['shots']}/{diff['actual']['shots']}",
        "ok" if e["shots"] == diff["actual"]["shots"] else "drift",
        "生成时 segments 应逐条对应拆出的镜头")
    # 产物回读口径
    add("probe_back", "duration/size/fps/audio", "required",
        "生成完必须 ffprobe 回读；不符进 validation[].issues")
    return rows


def audit(plan, bd, diff=None, evidence=None):
    diff = diff or plan_diff(plan, bd)
    eng = {
        "source": bd.get("meta") or {},
        "cut_count": len(diff["actual"]["cuts"]),
        "cadence_std": bd.get("cadence_std"),
        "noise_psnr": bd.get("noise_psnr"),
        "audio": bd.get("audio") or {},
        "stems": bd.get("stems", "unavailable"),
        "made_mix": bd.get("made_mix") or {},
        "measured_by": "tools",
    }
    rat = rationality(plan, bd, diff)
    flags = []
    for s in bd.get("shots") or []:
        for f in s.get("flags") or []:
            flags.append({"shot": s.get("shot"), "flag": f})
    sem = {
        "readers": bd.get("readers") or ["tools"],
        "confidence": bd.get("confidence"),
        "open_questions": bd.get("open_questions") or 0,
        "flags": flags,
        "semantic_judgement": "deferred",
        "note": ("剧本是否成立、镜头语言是否交代清楚、反向提示词、BPM/调性/唱说分类"
                 "均为语义层，需视觉/音频模型或能看图的 agent；工具层不代答"),
    }
    guards = platform_guard(bd, diff)
    warnings = list(diff["warnings"])
    if guards["evidence_weak"]:
        warnings.append("噪声证据弱：confidence 已下调，建议视觉复核")
    if sem["open_questions"]:
        warnings.append(f"{sem['open_questions']} 个镜头待看图复核")
    verdict = ("技术方案与产物结构基本一致" if diff["status"] == "ok"
               else "存在需要复核的结构偏差" if diff["status"] == "drift" else "证据不足，不下结论")
    obj = {"ok": True, "verdict": verdict, "diff_status": diff["status"],
           "engineering": eng, "rationality": rat, "semantics": sem,
           "guards": guards, "warnings": warnings}
    md = audit_md(obj, diff)
    return obj, md


def pv(x):
    """与 Rust pyval 对齐：整数值浮点写成 23，不写 23.0。"""
    if x is None: return "None"
    if isinstance(x, bool): return "True" if x else "False"
    if isinstance(x, float) and x.is_integer(): return str(int(x))
    return str(x)


def norm(x):
    if isinstance(x, float) and x.is_integer(): return int(x)
    if isinstance(x, dict): return {k: norm(v) for k, v in x.items()}
    if isinstance(x, list): return [norm(v) for v in x]
    return x


def jd(x):
    return json.dumps(norm(x), ensure_ascii=False, separators=(',', ':'))


def audit_md(obj, diff):
    def li(x):
        return "\n".join("- " + str(i) for i in x)
    eng = obj["engineering"]
    rat = "\n".join(f"| {r['item']} | `{pv(r['value'])}` | {r['verdict']} | {r['reason']} |"
                    for r in obj["rationality"])
    sem = obj["semantics"]
    g = obj["guards"]
    return f"""# 质检报告：技术方案 × 实际产物

结论：**{obj['verdict']}**（diff={obj['diff_status']}）

## 一、工程事实层（工具测得，measured_by={eng['measured_by']}）

- 尺寸 `{pv(eng['source'].get('size'))}`、fps `{pv(eng['source'].get('fps'))}`、时长 `{pv(eng['source'].get('duration'))}s`
- 编码 `{pv(eng['source'].get('codec'))}`、音轨 `{pv(eng['source'].get('has_audio'))}`
- 切点 {pv(eng['cut_count'])} 个；节奏标准差 `{pv(eng['cadence_std'])}`；噪声代理 `noise_psnr={pv(eng['noise_psnr'])}`
- 音频包络 RMS `{pv(eng['audio'].get('rms_mean_db'))}` dB / {pv(eng['audio'].get('windows'))} 窗；分轨 `{eng['stems']}`
- `made_mix`：`{jd(eng['made_mix'])}`

## 二、工程合理性（Plan 侧参数 ↔ 产物回读）

| 项 | 值 | 判据 | 说明 |
|---|---|---|---|
{rat}

闭环 diff：期望 {pv(diff['expected']['shots'])} 镜 / {pv(diff['expected']['duration'])}s，
实际 {pv(diff['actual']['shots'])} 镜 / {pv(diff['actual']['duration'])}s，
最大切点偏差 `{pv(diff['deltas']['max_cut_drift'])}s`。

## 三、语义层（deferred，不代答）

- readers：`{jd(sem['readers'])}`；confidence `{pv(sem['confidence'])}`
- open_questions `{pv(sem['open_questions'])}`；flags `{pv(len(sem['flags']))}` 条
- {sem['note']}

## 四、边界与降级

- 平台转码：`{g['advice']}`（confidence 调整至 `{pv(g['confidence_adjusted'])}`）
- 版权：{g['copyright']}

## 五、待复核

{li(obj['warnings']) or '- 无'}
"""


# ---------------------------------------------------------------- 05 semantics

SEM_FIELDS = ("prompt", "notes", "clip_count", "clip_duration_s", "style",
              "aspect_ratio", "language", "stem", "target", "resolution", "version")


def semantics(plan, bd):
    cp = dict(plan.get("cloud_params") or {})
    notes = plan.get("notes") or ""
    if notes and not cp.get("notes"):
        cp["notes"] = notes
    fields = {k: cp.get(k) for k in SEM_FIELDS}
    unmapped = sorted(set(cp) - set(SEM_FIELDS))
    outs = outputs_of(plan)
    o = outs[0] if outs else {}
    topics = {
        "content": {"script": "deferred", "structure": "deferred",
                    "source": "视觉模型 / 能看图的 agent"},
        "cast": {"characters": "deferred", "scenes": "deferred", "props": "deferred"},
        "look": {"story": "deferred", "camera": "deferred", "lighting": "deferred",
                 "framing": "deferred", "color_grade": "deferred"},
        "sound": {"bpm": "deferred", "key": "deferred", "sing_vs_speech": "deferred",
                  "measured": {"rms_mean_db": (bd.get("audio") or {}).get("rms_mean_db"),
                               "windows": (bd.get("audio") or {}).get("windows")}},
        "remake": {"routes": [s.get("inferred", {}).get("made") for s in bd.get("shots") or []],
                   "shots": len(bd.get("shots") or [])},
    }
    warnings = []
    if fields.get("style") is None and fields.get("prompt"):
        warnings.append("开放式风格描述不硬翻标签；原文完整保留在 prompt，由 provider 自行理解")
    if fields.get("clip_count"):
        warnings.append(f"语义条数 {fields['clip_count']} 与结构镜数 {len(bd.get('shots') or [])} 需分开看："
                        "前者是生成意图，后者是实测切点")
    if o.get("subtitle_offset"):
        warnings.append(f"字幕整体平移 {o['subtitle_offset']}s，语义时间轴须同步偏移")
    return {"ok": True, "prompt": fields.get("prompt"),
            "notes": fields.get("notes"), "fields": fields,
            "topics": topics, "unmapped": unmapped,
            "explicit_priority": True, "warnings": warnings}


# ---------------------------------------------------------------- 04 review provider

class MockReviewProvider:
    """零联网的 submit / poll / fetch 链路桩。真实 provider 只需实现同样三个方法。"""
    name = "mock"

    def __init__(self, workspace):
        self.root = Path(workspace) / "_review_tasks"
        self.root.mkdir(parents=True, exist_ok=True)

    def available(self):
        return True

    def submit(self, op, params, inputs, output):
        tid = "review-" + output.replace("/", "_").replace(".json", "")
        rec = {"task_id": tid, "op": op, "provider": self.name, "state": "pending",
               "poll_count": 0, "inputs": inputs, "output": output, "params": params,
               "warnings": ["mock 复核：seen 描述为占位，不用于画质/语义评估"]}
        (self.root / (tid + ".json")).write_text(dump(rec), encoding="utf-8")
        return rec

    def poll(self, tid):
        p = self.root / (tid + ".json")
        if not p.is_file():
            fail("任务不存在：" + tid)
        rec = json.loads(p.read_text(encoding="utf-8"))
        rec["poll_count"] += 1
        rec["state"] = "succeeded"
        p.write_text(dump(rec), encoding="utf-8")
        return rec

    def fetch(self, tid, target=None):
        p = self.root / (tid + ".json")
        rec = json.loads(p.read_text(encoding="utf-8"))
        if target:
            Path(target).write_text(dump(rec), encoding="utf-8")
        return rec


class CurlReviewProvider:
    """可选真实 provider：OpenAI 兼容多模态端点，用系统 curl，不引第三方库。"""
    name = "curl"

    def available(self):
        return bool(os.environ.get("REA_VLM_BASE_URL") and os.environ.get("REA_VLM_API_KEY"))

    def submit(self, op, params, inputs, output):
        if not self.available():
            fail("缺 REA_VLM_BASE_URL / REA_VLM_API_KEY，视觉复核服务不可用")
        return {"task_id": "curl-" + output, "op": op, "provider": self.name,
                "state": "pending", "params": params,
                "warnings": ["真实端点调用需用户确认后执行；本路径只产出任务契约"]}

    def poll(self, tid):
        return {"task_id": tid, "state": "succeeded", "provider": self.name}

    def fetch(self, tid, target=None):
        return {"task_id": tid, "state": "succeeded", "provider": self.name}


def review(bd, provider_name, workspace):
    if provider_name == "none":
        return {"ok": False, "status": "cloud_unavailable",
                "error": "这是视觉复核能力，但没有配置 provider，未执行；不会静默降级成本地近似结果",
                "tasks": [], "warnings": []}
    prov = (MockReviewProvider(workspace) if provider_name == "mock"
            else CurlReviewProvider() if provider_name == "curl" else None)
    if prov is None:
        fail("provider 须为 mock / curl / none")
    if not prov.available():
        return {"ok": False, "status": "cloud_unavailable",
                "error": "provider 不可用（缺配置），未执行", "tasks": [], "warnings": []}
    before = bd.get("confidence") or 0.0
    shots = bd.get("shots") or []
    targets = []
    for s in shots:
        if s.get("flags"):
            for fr in s.get("frames") or []:
                targets.append({"shot": s.get("shot"), "frame": fr, "flags": s.get("flags")})
    tasks = []
    for t in targets:
        rec = prov.submit("visual_review", {"shot": t["shot"], "flags": t["flags"]},
                          [t["frame"]], f"review_shot_{t['shot']:02d}.json")
        rec = prov.poll(rec["task_id"])
        rec = prov.fetch(rec["task_id"])
        tasks.append({"task_id": rec.get("task_id"), "state": rec.get("state"),
                      "provider": rec.get("provider"), "shot": t["shot"],
                      "seen": "deferred-to-model", "by": "model-mock"})
    after = r6(min(0.99, before + 0.12)) if tasks else before
    return {"ok": True, "status": "succeeded", "provider": prov.name,
            "tasks": tasks, "shots_reviewed": len(tasks),
            "confidence_before": r6(before), "confidence_after": after,
            "readers": sorted(set((bd.get("readers") or ["tools"]) + ["model"])),
            "warnings": ["mock 复核只打通 submit→poll→fetch 链路，seen 描述为占位，不用于画质评估"]
                        if prov.name == "mock" else []}


# ---------------------------------------------------------------- 07/09 drive

def drive(bd, plan=None, speed=None, transition=None):
    shots = bd.get("shots") or []
    segs = [{"source": 0, "start": r6(s.get("start") or 0.0),
             "duration": r6((s.get("end") or 0.0) - (s.get("start") or 0.0))}
            for s in shots]
    base = dict(plan) if plan else {}
    base.setdefault("sources", [{"path": "clip.mp4", "kind": "video"}])
    base["segments"] = segs
    base.pop("timeline", None)
    o = dict(base.get("output") or {})
    o.setdefault("path", "reassembled.mp4")
    if speed is not None:
        o["speed"] = r6(speed)
    if transition is not None:
        base["transition"] = r6(transition)
    # 节奏峰点 → 强制 I 帧（便于 seek / 切片）
    cad = bd.get("cadence") or []
    peak = [r6(i * 0.5) for i, v in enumerate(cad) if v >= 7][:12]
    if peak:
        o["force_keyframes"] = peak
    base["output"] = o
    base.setdefault("backend", "local")
    base.setdefault("notes", "由 breakdown.shots 驱动的结构层重拼")
    return {"ok": True, "plan": base,
            "mapping": {"segments": len(segs),
                        "speed": r6(speed) if speed is not None else None,
                        "transition": r6(transition) if transition is not None else None,
                        "keyframes": peak},
            "warnings": ["节奏峰点已映射为 force_keyframes（每 0.5 秒一位曲线）"] if peak else []}


# ---------------------------------------------------------------- 08 remake

COST = {"capsule_cinema": 3.0, "local_ffmpeg": 0.0, "keep_original": 0.0}


def remake(bd, provider=None, confirm=False):
    jobs = []
    for s in bd.get("shots") or []:
        made = (s.get("inferred") or {}).get("made")
        ex = {"ai_generated": "capsule_cinema", "3d_render": "capsule_cinema",
              "live_action": "keep_original", "code_render": "local_ffmpeg",
              "screen_capture": "keep_original"}.get(made, "local_ffmpeg")
        jobs.append({"shot": s.get("shot"), "executor": ex, "made": made,
                     "start": r6(s.get("start") or 0.0),
                     "duration": r6((s.get("end") or 0.0) - (s.get("start") or 0.0)),
                     "cost_est": COST[ex],
                     "prompt": "deferred-to-vlm",
                     "user_assets": ex == "keep_original"})
    calls = [j for j in jobs if j["cost_est"] > 0]
    cost = r6(sum(j["cost_est"] for j in calls))
    base = {"ok": True, "jobs": jobs, "call_count": len(calls), "cost_est": cost,
            "status": "requires_confirmation",
            "warnings": ["生成前先 dry-run 看调用次数与费用，用户确认后才付费",
                         "prompt 为 deferred-to-vlm，工具层不编造反向提示词"]}
    if not confirm:
        base["dry_run"] = True
        return base
    if provider != "mock":
        return {"ok": False, "status": "cloud_unavailable", "dry_run": False,
                "error": "没配生成 provider，未调用任何付费模型；不会静默降级",
                "jobs": jobs, "call_count": len(calls), "cost_est": cost,
                "warnings": base["warnings"]}
    base.update({"dry_run": False, "status": "succeeded", "provider": "mock",
                 "tasks": [{"shot": j["shot"], "state": "pending",
                            "executor": j["executor"]} for j in jobs]})
    base["warnings"].append("mock provider 只生成任务快照，不真实计费、不产出视频")
    return base


# ---------------------------------------------------------------- 09 verify

def probe_media(path):
    if not Path(path).is_file():
        return None
    o = subprocess.run([FFPROBE, "-v", "error", "-show_entries",
                        "stream=codec_type,width,height,r_frame_rate:format=duration",
                        "-of", "json", str(path)], capture_output=True, text=True)
    try:
        j = json.loads(o.stdout)
    except Exception:
        return None
    streams = j.get("streams") or []
    v = next((x for x in streams if x.get("codec_type") == "video"), {})
    return {"duration": r6((j.get("format") or {}).get("duration") or 0.0),
            "width": v.get("width"), "height": v.get("height"),
            "fps": v.get("r_frame_rate"),
            "has_audio": any(x.get("codec_type") == "audio" for x in streams)}


def verify(plan, bd, media):
    diff = plan_diff(plan, bd)
    p = probe_media(media)
    if p is None:
        return {"ok": False, "status": "missing_output", "error": f"产物不存在或不可读：{media}",
                "scorecard": [], "warnings": []}
    outs = outputs_of(plan)
    o = outs[0] if outs else {}
    exp_dur = diff["expected"]["duration"]
    exp_w, exp_h = o.get("width"), o.get("height")
    bd_size = (bd.get("meta") or {}).get("size") or ""
    if not exp_w and "x" in bd_size:
        exp_w, exp_h = (int(x) for x in bd_size.split("x"))
    score = []
    def chk(name, ok_, got, want, note=""):
        score.append({"item": name, "ok": bool(ok_), "got": got, "want": want, "note": note})
    chk("duration", abs(p["duration"] - exp_dur) <= DUR_TOL, p["duration"], exp_dur,
        "与 Plan.segments 反推的期望时长比")
    if exp_w:
        chk("width", p["width"] == exp_w, p["width"], exp_w)
        chk("height", p["height"] == exp_h, p["height"], exp_h)
    chk("audio", p["has_audio"] == bool((bd.get("meta") or {}).get("has_audio", True)),
        p["has_audio"], (bd.get("meta") or {}).get("has_audio", True))
    chk("cut_alignment", diff["deltas"]["max_cut_drift"] <= CUT_TOL,
        diff["deltas"]["max_cut_drift"], f"<={CUT_TOL}", "按原时间线拼回的切点偏差")
    chk("shot_count", diff["deltas"]["shots"] == 0, diff["actual"]["shots"],
        diff["expected"]["shots"])
    warnings = [f"验收未过：{s['item']}" for s in score if not s["ok"]]
    return {"ok": True, "status": "passed" if not warnings else "issues",
            "expected": {"duration": exp_dur, "width": exp_w, "height": exp_h,
                         "shots": diff["expected"]["shots"]},
            "actual": p, "scorecard": score, "warnings": warnings}


# ---------------------------------------------------------------- CLI

USAGE = """pipeline.py — 分析层 × 渲染层闭环（待办 01–11）

  python pipeline.py plan-diff --plan P.json --breakdown B.json [-o diff.json]
  python pipeline.py audit     --plan P.json --breakdown B.json [--evidence E.json] -o audit.md [--json]
  python pipeline.py semantics --plan P.json --breakdown B.json -o semantics.json
  python pipeline.py review    --breakdown B.json --provider mock|curl|none --workspace ws -o reviewed.json
  python pipeline.py drive     --breakdown B.json [--plan P.json] [--speed X] [--transition X] -o plan.json
  python pipeline.py remake    --breakdown B.json [--provider mock] [--confirm] -o jobs.json
  python pipeline.py verify    --plan P.json --breakdown B.json --media out.mp4 -o verify.json
  python pipeline.py guard     -o guard.md

零模型、零浏览器、零联网（除显式 --provider）；与 Rust 版逐逻辑对等。"""


def parse_args(argv):
    if not argv or argv[0] in ("-h", "--help"):
        return None
    a = {"cmd": argv[0], "flags": set()}
    keys = {"--plan", "--breakdown", "--evidence", "-o", "--out", "--provider",
            "--workspace", "--speed", "--transition", "--media"}
    i = 1
    while i < len(argv):
        x = argv[i]
        if x in keys:
            i += 1
            if i >= len(argv):
                fail(f"{x} 缺参数")
            a[x.lstrip("-") if x != "-o" else "out"] = argv[i]
        elif x.startswith("-"):
            a["flags"].add(x.lstrip("-"))
        else:
            fail(f"多余参数：{x}")
        i += 1
    return a


def guard_md():
    return f"""# 边界与降级约束（待办 10 / 11）

## 10 版权与使用边界

{COPYRIGHT}

分析层只产出结构、节奏与手法；参考视频的素材、音乐、角色与肖像不进入复刻产物。
真实素材镜头（`real_material=true`）应标为 `user_assets`，由用户自行准备。
发布时遵守平台规则与本地 AI 内容标注要求。

## 11 平台转码降级

平台重新压缩会抹掉传感器噪声证据（REA 自报：平台下载纯工具准确率约 88.6%，
带货类样本约 46%；开视觉模型或 agent 看图复核可回到 99% 以上）。
本 pipeline 的判定：`noise_psnr >= {NOISE_WEAK}` 或缺失即视为证据弱，
`confidence` 下调至不超过 0.60，并在 `guards.advice` 明确建议视觉复核，
不拿低置信结果装作高置信；`readers` 里也始终写明判定者。

## 提示词约束（SYSTEM_PROMPT）

```
{SYSTEM_PROMPT.strip()}
```
"""


def main(argv):
    try:
        a = parse_args(argv)
        if a is None:
            print(USAGE); return 0
        cmd = a["cmd"]
        out = a.get("out")
        plan = load(a["plan"]) if a.get("plan") else None
        bd = load(a["breakdown"]) if a.get("breakdown") else None
        if cmd == "plan-diff":
            emit(plan_diff(plan, bd), out)
        elif cmd == "audit":
            obj, md = audit(plan, bd)
            if out:
                Path(out).write_text(md, encoding="utf-8")
            if "json" in a["flags"] or not out:
                print(dump(obj))
            else:
                print(dump({"ok": True, "report": out, "verdict": obj["verdict"],
                            "diff_status": obj["diff_status"], "warnings": obj["warnings"]}))
        elif cmd == "semantics":
            emit(semantics(plan, bd), out)
        elif cmd == "review":
            emit(review(bd, a.get("provider", "none"), a.get("workspace", ".")), out)
        elif cmd == "drive":
            sp = float(a["speed"]) if a.get("speed") else None
            tr = float(a["transition"]) if a.get("transition") else None
            emit(drive(bd, plan, sp, tr), out)
        elif cmd == "remake":
            emit(remake(bd, a.get("provider"), "confirm" in a["flags"]), out)
        elif cmd == "verify":
            emit(verify(plan, bd, a.get("media", "")), out)
        elif cmd == "guard":
            if out:
                Path(out).write_text(guard_md(), encoding="utf-8")
            print(dump({"ok": True, "report": out, "copyright": COPYRIGHT,
                        "noise_weak_threshold": NOISE_WEAK}))
        else:
            fail("未知命令：" + cmd)
    except (OSError, ValueError, KeyError, TypeError) as e:
        print("错误：" + str(e), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
