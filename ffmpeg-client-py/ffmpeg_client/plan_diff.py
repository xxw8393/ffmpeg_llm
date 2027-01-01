"""plan-diff：对比生成时的 Plan JSON 与 rea-video 拆出的 breakdown.json。

输出镜头数 / 时长 / 切点偏差与 issues。零模型、零联网、零第三方依赖。
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any


@dataclass
class PlanDiffReport:
    ok: bool = True
    shot_count_plan: int = 0
    shot_count_actual: int = 0
    duration_plan_s: float | None = None
    duration_actual_s: float | None = None
    duration_diff_s: float | None = None
    cut_diffs_s: list[float] = field(default_factory=list)
    issues: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        return {
            "ok": self.ok,
            "shot_count_plan": self.shot_count_plan,
            "shot_count_actual": self.shot_count_actual,
            "duration_plan_s": self.duration_plan_s,
            "duration_actual_s": self.duration_actual_s,
            "duration_diff_s": self.duration_diff_s,
            "cut_diffs_s": list(self.cut_diffs_s),
            "issues": list(self.issues),
            "warnings": list(self.warnings),
        }


def _round3(v: float) -> float:
    return round(float(v), 3)


def diff_plan_and_breakdown(
    plan: dict[str, Any],
    breakdown: dict[str, Any],
    tol_s: float = 0.25,
) -> PlanDiffReport:
    rep = PlanDiffReport()

    # 1) 从 Plan 提取预期切点与总时长
    plan_cuts: list[float] = []
    plan_total: float | None = None
    segs = plan.get("segments")
    if isinstance(segs, list):
        rep.shot_count_plan = len(segs)
        cur = 0.0
        for i, seg in enumerate(segs):
            dur = float((seg or {}).get("duration") or 0.0)
            cur += max(0.0, dur)
            if i + 1 < len(segs):
                plan_cuts.append(_round3(cur))
        if cur > 0.0:
            plan_total = _round3(cur)
    if plan_total is None:
        out_dur = (plan.get("output") or {}).get("duration")
        if out_dur is not None:
            plan_total = float(out_dur)
    rep.duration_plan_s = plan_total

    # 2) 从 breakdown.json 提取实际镜头与切点
    actual_cuts: list[float] = []
    actual_total: float | None = None
    shots = breakdown.get("shots")
    if isinstance(shots, list):
        rep.shot_count_actual = len(shots)
        end_max = 0.0
        for i, sh in enumerate(shots):
            sh = sh or {}
            end = float(sh.get("end") if sh.get("end") is not None else (sh.get("end_s") or 0.0))
            if end > end_max:
                end_max = end
            if i + 1 < len(shots):
                actual_cuts.append(_round3(end))
        if end_max > 0.0:
            actual_total = _round3(end_max)
    if actual_total is None:
        raw_dur = breakdown.get("duration") if breakdown.get("duration") is not None else breakdown.get("duration_s")
        if raw_dur is not None:
            actual_total = float(raw_dur)
    rep.duration_actual_s = actual_total

    # 3) 镜头数对比
    if rep.shot_count_plan > 0 and rep.shot_count_actual != rep.shot_count_plan:
        rep.issues.append(
            f"镜头数偏差：计划 {rep.shot_count_plan} 镜，实测 {rep.shot_count_actual} 镜"
        )

    # 4) 时长对比
    if rep.duration_plan_s is not None and rep.duration_actual_s is not None:
        diff = _round3(rep.duration_actual_s - rep.duration_plan_s)
        rep.duration_diff_s = diff
        if abs(diff) > tol_s:
            rep.issues.append(
                f"时长偏差：计划 {rep.duration_plan_s:.2f}s，实测 {rep.duration_actual_s:.2f}s（差值 {diff:+.2f}s）"
            )

    # 5) 切点逐一对比
    for i, (pc, ac) in enumerate(zip(plan_cuts, actual_cuts), 1):
        d = _round3(ac - pc)
        rep.cut_diffs_s.append(d)
        if abs(d) > tol_s:
            rep.issues.append(
                f"第 {i} 处切点偏差：计划 {pc:.2f}s，实测 {ac:.2f}s（差值 {d:+.2f}s）"
            )

    rep.ok = len(rep.issues) == 0
    return rep


def render_audit_markdown(
    plan: dict[str, Any],
    breakdown: dict[str, Any],
    tol_s: float = 0.25,
) -> str:
    """生成三段式分层质检报告（Markdown）：工程事实层 + 工程合理性 + 语义层诚实标注。"""
    rep = diff_plan_and_breakdown(plan, breakdown, tol_s=tol_s)
    lines = ["# 成片三段式质检报告", ""]

    # 1. 工程事实层
    lines.append("## 1. 工程事实层（工具测得）")
    lines.append(f"- 镜头数：计划 {rep.shot_count_plan} 镜 / 实测 {rep.shot_count_actual} 镜")
    if rep.duration_plan_s is not None and rep.duration_actual_s is not None:
        d = rep.duration_diff_s or 0.0
        lines.append(f"- 总时长：计划 {rep.duration_plan_s:.2f}s / 实测 {rep.duration_actual_s:.2f}s（差值 {d:+.2f}s）")
    ev = breakdown.get("evidence") or {}
    if isinstance(ev, dict):
        if ev.get("fps") is not None:
            lines.append(f"- 实测帧率：{float(ev['fps']):.2f} fps")
        if ev.get("codec"):
            lines.append(f"- 实测编码：{ev['codec']}")
    lines.append("")

    # 2. 工程合理性判据
    lines.append("## 2. 工程合理性判据")
    if not rep.issues:
        lines.append(f"- 结论：✅ 未发现切点、镜头数或时长超差（容差 ±{tol_s:.2f}s）")
    else:
        lines.append("- 结论：⚠ 发现以下偏差，建议复核 Plan 或重渲染：")
        for iss in rep.issues:
            lines.append(f"  - {iss}")
    crf = (plan.get("output") or {}).get("crf")
    if crf is not None:
        crf_v = float(crf)
        if crf_v > 32:
            lines.append(f"  - 注意：Plan 设定 crf={crf_v:.0f} 偏高，可能出现明显压缩伪影")
        elif crf_v < 14:
            lines.append(f"  - 注意：Plan 设定 crf={crf_v:.0f} 偏低，成片体积可能过大")
    lines.append("")

    # 3. 语义层诚实标注
    lines.append("## 3. 语义层诚实标注")
    readers = breakdown.get("readers")
    if isinstance(readers, list) and readers:
        lines.append("- 来源（readers）：")
        for r in readers:
            lines.append(f"  - {r}")
    else:
        lines.append("- 来源（readers）：tool-only（工具层未代答剧本与镜头语言）")
    if breakdown.get("confidence") is not None:
        lines.append(f"- 置信度（confidence）：{float(breakdown['confidence']):.2f}")
    qs = breakdown.get("open_questions")
    if isinstance(qs, list) and qs:
        lines.append("- 待模型/人工复核（open_questions）：")
        for q in qs:
            lines.append(f"  - {q}")
    lines.append("")
    return "\n".join(lines)

