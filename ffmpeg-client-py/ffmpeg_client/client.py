"""统一门面：一句话进，产物出；不会就说不会。"""
from __future__ import annotations

import shutil
from dataclasses import dataclass, field
from pathlib import Path

from .compiler import compile_plan
from .llm import Planner, planner_from_env, RulePlanner
from .runner import (probe, run_commands, keyframe_times, verify_output,
                     Verification, MediaInfo)
from .schema import (Plan, UnsupportedIntent, CLOUD_CAPABILITIES,
                     capture_cloud_context, merge_cloud_params)
from .tasks import (CloudProvider, MockCloudProvider, TaskRunner, TaskRecord,
                    task_inputs, task_output)

MEDIA_EXT = (".mp3", ".wav", ".m4a", ".flac", ".aac", ".ogg", ".opus", ".wma",
             ".png", ".jpg", ".jpeg", ".webp", ".bmp", ".gif",
             ".mp4", ".mov", ".mkv", ".webm", ".avi", ".flv", ".m4v", ".ts",
             ".srt", ".ass", ".vtt", ".txt", ".m3u8")
# 这些产物 ffprobe 读不出流信息，只确认文件存在，不做时长/音轨对比
_NO_VERIFY_EXT = (".m3u8", ".png", ".jpg", ".jpeg", ".gif", ".ts")


@dataclass
class ChatResult:
    ok: bool
    status: str = "ok"                 # ok | unsupported | unrecognized | cloud_unavailable | error
    backend: str = "local"             # local | cloud
    task: dict | None = None           # 云端任务的 TaskRecord 快照
    plan: Plan | None = None
    argv: list[str] = field(default_factory=list)
    command: str = ""
    commands: list[str] = field(default_factory=list)
    output_path: str = ""              # 第一个产物（兼容旧接口）
    outputs: list[str] = field(default_factory=list)
    notes: str = ""
    warnings: list[str] = field(default_factory=list)
    unsupported: list[str] = field(default_factory=list)
    recognized: list[str] = field(default_factory=list)
    keyframes: list[float] = field(default_factory=list)
    validation: list[dict] = field(default_factory=list)
    stderr_tail: str = ""
    error: str = ""

    def summary(self) -> str:
        if self.status == "unsupported":
            return ("⛔ 明确不支持：" + "、".join(self.unsupported) +
                    "\n   这些需求建议交给 MLT / Remotion / 专业 NLE 或专门服务；"
                    "本 Client 不会生成看似成功的产物。")
        if self.status == "unrecognized":
            return ("⚠ 没识别到具体编辑意图，未执行。\n   " +
                    (self.error or "请换更明确的说法，或用 --llm 接真实模型。"))
        if self.status == "cloud_unavailable":
            return ("⛔ 这是云端专属能力，但没有配置云端 provider，未执行。\n   " +
                    (self.error or "") +
                    "\n   本 Client 不会静默降级成本地近似结果；请注入 CloudProvider，"
                    "或改用本机 FFmpeg 能做的说法。")
        if not self.ok:
            return f"❌ {self.error}"
        if self.backend == "cloud" and self.task:
            state = self.task.get("state", "")
            tid = self.task.get("task_id", "")
            return (f"☁ 云端任务 {state}（{tid}，轮询 {self.task.get('poll_count', 0)} 次）"
                    f"\n   产物：{'、'.join(self.outputs) or '无'}"
                    + (f"\n   识别能力：{'、'.join(self.recognized)}" if self.recognized else "")
                    + ("\n   ⚠ " + "；".join(self.warnings[:4]) if self.warnings else ""))
        if self.outputs:
            head = "✅ 产物：" + "、".join(self.outputs)
        else:
            head = "✅ 已生成命令（dry-run，未执行）"
        if self.keyframes:
            kfs = self.keyframes[:12]
            more = f" ...（共 {len(self.keyframes)} 个）" if len(self.keyframes) > 12 else ""
            head += f"\n   实测关键帧时间点：{kfs}{more}"
        if self.validation:
            bad = [v["issues"] for v in self.validation if v["issues"]]
            head += f"\n   产物校验：{len(self.validation)} 个" + (
                f"，{len(bad)} 个有偏差" if bad else "，全部符合预期")
        if self.recognized:
            head += f"\n   识别能力：{'、'.join(self.recognized)}"
        if self.notes:
            head += f"\n   {self.notes}"
        if self.warnings:
            head += "\n   ⚠ " + "；".join(self.warnings[:6])
        return head


class FFmpegClient:
    """自然语言驱动的 FFmpeg 客户端。

    client = FFmpegClient("./ws")
    client.add_media("voice.mp3")
    r = client.chat("把音频做成 1080p 黑底视频，第 5 秒打关键帧")
    print(r.status, r.outputs, r.command)
    """

    def __init__(self, workspace: str | Path = "./workspace",
                 planner: Planner | None = None,
                 cloud_provider: CloudProvider | None = None,
                 poll_interval: float = 0.15, task_timeout: float = 900.0):
        self.workspace = Path(workspace).resolve()
        self.workspace.mkdir(parents=True, exist_ok=True)
        self.planner = planner or planner_from_env()
        # 云端后端是可插拔的；不注入就保持纯本地、零依赖、零网络
        self.cloud_provider = cloud_provider
        self.task_runner = (TaskRunner(cloud_provider, poll_interval, task_timeout)
                            if cloud_provider else None)
        self._registered: list[str] = []

    # ------------------------------------------------------------ 素材管理

    def add_media(self, src: str | Path, name: str | None = None) -> MediaInfo:
        src = Path(src).resolve()
        if not src.is_file():
            raise FileNotFoundError(f"素材不存在：{src}")
        dst = (self.workspace / Path(name or src.name).name).resolve()
        if dst.parent != self.workspace:
            raise ValueError("素材名不能含子目录")
        if src != dst:
            shutil.copy2(src, dst)
        if dst.name not in self._registered:
            self._registered.append(dst.name)
        return probe(dst)

    def discover(self) -> list[dict]:
        """给 LLM 的素材上下文：时长/分辨率/帧率/旋转/HDR/字幕流等。"""
        names = self._registered or sorted(
            p.name for p in self.workspace.iterdir()
            if p.is_file() and p.suffix.lower() in MEDIA_EXT
            and not p.name.startswith("_")   # 跳过内部生成的字幕/文字/日志
        )
        out = []
        for n in names:
            p = self.workspace / n
            if not p.is_file():
                continue
            info = probe(p)
            d = info.summary()
            d["has_video"] = info.has_video
            d["has_audio"] = info.has_audio
            d["has_subtitle"] = info.has_subtitle
            out.append(d)
        return out

    def capabilities(self) -> list[dict]:
        from .schema import capability_list
        return capability_list()

    # ------------------------------------------------------------ 主流程

    def plan_only(self, text: str, revision: str = "") -> Plan:
        return self.planner.plan(text, self.discover(), revision)

    def chat(self, text: str, dry_run: bool = False, revision: str = "",
             backend_override: str | None = None) -> ChatResult:
        """自然语言 -> 计划 -> argv / 云端任务 -> 执行 -> 产物校验。"""
        media = self.discover()
        try:
            plan = self.planner.plan(text, media, revision)
        except UnsupportedIntent as e:
            return ChatResult(ok=False, status="unsupported",
                              unsupported=e.reasons, error=str(e))
        except Exception as e:
            return ChatResult(ok=False, status="error",
                              error=f"{type(e).__name__}: {e}")

        # 显式覆盖后端：local 会连带清掉 cloud_op，绝不留下「半云端」Plan
        if backend_override in ("local", "cloud", "auto"):
            plan.backend = backend_override
            if backend_override == "local":
                plan.cloud_op = None
                plan.cloud_params = {}
        common = dict(plan=plan, notes=plan.notes,
                      recognized=plan.recognized,
                      warnings=list(plan.warnings))
        needs_cloud = bool(plan.cloud_op) and plan.backend != "local"

        if plan.unsupported:
            return ChatResult(ok=False, status="unsupported",
                              unsupported=plan.unsupported, **common,
                              error="明确不支持：" + "、".join(plan.unsupported))
        unrec = [w for w in plan.warnings if "没识别到" in w or "未识别" in w]
        if unrec:
            # 先给命令预览，但明确标记「没听懂」，绝不返回 ok=True
            try:
                compiled = compile_plan(plan, self.workspace, self._probe_map(plan))
            except Exception:
                compiled = None
            return ChatResult(
                ok=False, status="unrecognized", **common,
                argv=compiled.argv if compiled else [],
                command=_pretty(compiled.argv) if compiled else "",
                commands=[_pretty(c) for c in compiled.commands] if compiled else [],
                error="；".join(unrec),
            )

        if needs_cloud:
            self._ensure_cloud_context(plan, text)
            return self._run_cloud(plan, dry_run, common)

        try:
            compiled = self.execute(plan, dry_run=dry_run)
        except UnsupportedIntent as e:
            return ChatResult(ok=False, status="unsupported", **common,
                              unsupported=e.reasons, error=str(e))
        except Exception as e:
            return ChatResult(ok=False, status="error", **common,
                              error=f"{type(e).__name__}: {e}")

        base = ChatResult(
            ok=compiled.ok if not dry_run else True,
            status="ok" if (dry_run or compiled.ok) else "error",
            plan=plan, notes=plan.notes, recognized=plan.recognized,
            argv=compiled.argv, command=_pretty(compiled.argv),
            commands=[_pretty(c) for c in compiled.commands],
            output_path="" if dry_run else (compiled.outputs[0] if compiled.outputs else ""),
            outputs=[] if dry_run else compiled.outputs,
            warnings=common["warnings"] + compiled.warnings,
            stderr_tail=compiled.stderr_tail, error=compiled.error,
        )
        if dry_run or not compiled.ok:
            return base

        # 产物回读校验 + 关键帧回读
        for i, p in enumerate(compiled.outputs):
            if p.lower().endswith(_NO_VERIFY_EXT) or "%" in p:
                base.validation.append({"path": Path(p).name,
                                        "size_bytes": _size_of(p), "issues": []})
                continue
            exp = dict(compiled.expected)
            if i < len(plan.all_outputs):
                o = plan.all_outputs[i]
                if o.width:
                    exp["width"] = o.width
                if o.height:
                    exp["height"] = o.height
                if o.fps:
                    exp["fps"] = o.fps
                if o.mute:
                    exp["has_audio"] = False
            v: Verification = verify_output(p, exp)
            base.validation.append(v.summary())
            if v.issues:
                base.warnings.append(
                    f"产物校验[{Path(p).name}]：" + "；".join(v.issues))
        first = compiled.outputs[0] if compiled.outputs else ""
        if first.lower().endswith((".mp4", ".mkv", ".mov", ".webm", ".avi")):
            base.keyframes = keyframe_times(first)
        return base

    # ------------------------------------------------------------ 云端后端

    def cloud_capabilities(self) -> list[dict]:
        from .schema import cloud_capability_list
        return cloud_capability_list()

    def _require_runner(self) -> TaskRunner:
        if self.task_runner is None or not self.cloud_provider.available():
            raise RuntimeError("未配置可用的 CloudProvider；"
                               "请用 FFmpegClient(cloud_provider=...) 注入，或走本地 backend")
        return self.task_runner

    def _ensure_cloud_context(self, plan: Plan, text: str = "") -> None:
        """v0.4.1：把原文 / 计划说明 / 可确定的语义补进 cloud_params。

        规划器已经做过一次；这里是兜底，保证 chat_with_plan、submit_task、
        run_task 这些没有原文的路径也至少带上 notes，且不会让 provider 只拿到
        一个光秃秃的 op。显式填的 cloud_params 始终优先，重复调用幂等。
        """
        if not plan.cloud_op:
            return
        plan.cloud_params = merge_cloud_params(
            capture_cloud_context(text, plan.notes, plan.cloud_op),
            plan.cloud_params)

    def _run_cloud(self, plan: Plan, dry_run: bool, common: dict) -> ChatResult:
        # common 含 plan/notes/recognized/warnings；这里显式拼装，避免重复关键字
        kw = dict(plan=common["plan"], notes=common["notes"],
                  recognized=common["recognized"], backend="cloud")
        warns = list(common["warnings"])
        self._ensure_cloud_context(plan)   # 幂等：手写 Plan 路径也带 notes
        op = plan.cloud_op or ""
        if op not in CLOUD_CAPABILITIES:
            return ChatResult(ok=False, status="error", **kw, warnings=warns,
                              error=f"未知的 cloud_op：{op}")

        if self.task_runner is None or not self.cloud_provider.available():
            # 关键：不静默降级成本地近似，也不生成一个看似成功的产物
            desc = CLOUD_CAPABILITIES[op][1]
            msg = f"「{desc}」是云端专属能力，本机 FFmpeg 做不了；当前未配置 CloudProvider"
            warns.append("未静默降级为本地：云端能力需要注入 CloudProvider 才会执行")
            return ChatResult(ok=False, status="cloud_unavailable", **kw,
                              warnings=warns, error=msg)

        inputs = task_inputs(plan, self.workspace)
        if not inputs:
            return ChatResult(ok=False, status="error", **kw, warnings=warns,
                              error="云端任务找不到可用的输入素材（请先 add_media）")
        output = task_output(plan)
        if dry_run:
            rec = TaskRecord(task_id="task_dry_run", op=op,
                             provider=self.cloud_provider.name, state="pending",
                             inputs=inputs, output=output, params=plan.cloud_params,
                             warnings=["dry-run：只生成任务契约，未提交"])
            return ChatResult(ok=True, status="ok", **kw, warnings=warns,
                              task=rec.to_dict())

        rec = self.task_runner.run(op, plan.cloud_params, inputs, output)
        ok = rec.state == "succeeded" and bool(rec.outputs)
        return ChatResult(
            ok=ok, status="ok" if ok else "error", **kw,
            task=rec.to_dict(),
            outputs=rec.outputs if ok else [],
            output_path=rec.outputs[0] if ok and rec.outputs else "",
            warnings=warns + rec.warnings,
            error=rec.error)

    # 分步入口：上层 Agent 可以自己轮询，不必阻塞在 run_task 里
    def submit_task(self, plan: Plan) -> TaskRecord:
        if not plan.cloud_op:
            raise ValueError("这个 Plan 不是云端任务（cloud_op 为空）")
        self._ensure_cloud_context(plan)
        return self._require_runner().submit(
            plan.cloud_op, plan.cloud_params, task_inputs(plan, self.workspace),
            task_output(plan))

    def poll_task(self, task_id: str) -> TaskRecord:
        return self._require_runner().poll(task_id)

    def fetch_task(self, task_id: str, target: str | None = None) -> TaskRecord:
        return self._require_runner().fetch(task_id, target)

    def run_task(self, plan: Plan) -> TaskRecord:
        if not plan.cloud_op:
            raise ValueError("这个 Plan 不是云端任务（cloud_op 为空）")
        self._ensure_cloud_context(plan)
        return self._require_runner().run(
            plan.cloud_op, plan.cloud_params, task_inputs(plan, self.workspace),
            task_output(plan))

    def _probe_map(self, plan: Plan) -> dict[int, MediaInfo]:
        info: dict[int, MediaInfo] = {}
        for i, s in enumerate(plan.sources):
            if s.path and s.kind not in ("color", "testsrc"):
                info[i] = probe(self.workspace / s.path)
        return info

    def execute(self, plan: Plan, dry_run: bool = False) -> "ExecuteResult":
        """编译并执行一个已有 Plan（LLM 两阶段确认后用这个）。"""
        compiled = compile_plan(plan, self.workspace, self._probe_map(plan))
        if dry_run:
            return ExecuteResult(ok=True, argv=compiled.argv,
                                 commands=compiled.commands,
                                 outputs=[], expected=compiled.expected,
                                 warnings=compiled.warnings)
        results = run_commands(compiled.commands, compiled.output_paths)
        last = results[-1]
        return ExecuteResult(
            ok=all(r.ok for r in results),
            argv=compiled.argv, commands=compiled.commands,
            output_path=compiled.output_path if all(r.ok for r in results) else "",
            outputs=compiled.output_paths if all(r.ok for r in results) else [],
            expected=compiled.expected, warnings=compiled.warnings,
            stderr_tail="\n".join(r.stderr_tail for r in results if r.stderr_tail),
            error=next((r.error for r in results if r.error), ""),
            commands_run=len(results),
        )

    def run_pipeline(self, steps: list[Plan], dry_run: bool = False,
                     use_cache: bool = False) -> "PipelineResult":
        """借鉴 Concat 的多步 JSON 流程驱动：按顺序执行一组 Plan，
        当后续步骤的 sources[0].path 为空、"$prev" 或 "$step_id" 时，自动衔接对应产物。"""
        import hashlib as _hashlib
        import json as _json
        if not steps:
            return PipelineResult(ok=False, status="error", error="pipeline 没有任何步骤")

        step_results: list[ChatResult] = []
        outputs: list[str] = []
        named_outputs: dict[str, str] = {}
        prev_output = ""
        cache_dir = self.workspace / "_cache"

        for idx, raw_step in enumerate(steps):
            step = Plan.from_dict(raw_step.to_dict())
            if step.sources:
                for src in step.sources:
                    if src.path.startswith("$") and src.path != "$prev":
                        ref = src.path[1:]
                        if ref not in named_outputs:
                            return PipelineResult(
                                ok=False,
                                status="error",
                                steps_completed=idx,
                                step_results=step_results,
                                outputs=outputs,
                                error=f"第 {idx + 1} 步引用了未知步骤 ${ref}",
                            )
                        src.path = named_outputs[ref]
                first = step.sources[0]
                if first.path == "$prev" or (not first.path and prev_output):
                    if not prev_output:
                        return PipelineResult(
                            ok=False,
                            status="error",
                            steps_completed=idx,
                            step_results=step_results,
                            outputs=outputs,
                            error=f"第 {idx + 1} 步引用了 $prev，但上一步没有可用产物",
                        )
                    first.path = prev_output
            elif prev_output:
                step.sources.append(Source(path=prev_output))

            cache_key = ""
            if use_cache and not dry_run:
                payload = _json.dumps(step.to_dict(), sort_keys=True, ensure_ascii=False)
                cache_key = _hashlib.sha256(payload.encode("utf-8")).hexdigest()[:16]
                cache_file = cache_dir / f"{cache_key}.json"
                if cache_file.is_file():
                    try:
                        cached = _json.loads(cache_file.read_text(encoding="utf-8"))
                        cached_out = cached.get("output_path", "")
                        if cached_out and (self.workspace / cached_out).exists():
                            res = ChatResult(
                                ok=True, status="ok", plan=step,
                                notes=step.notes or f"命中缓存 {cache_key}",
                                recognized=step.recognized,
                                output_path=cached_out,
                                outputs=[cached_out],
                            )
                            prev_output = cached_out
                            outputs.append(cached_out)
                            if step.step_id:
                                named_outputs[step.step_id] = cached_out
                            step_results.append(res)
                            continue
                    except Exception:
                        pass

            needs_cloud = bool(step.cloud_op) and step.backend != "local"
            common = {
                "plan": step, "notes": step.notes, "recognized": step.recognized,
                "unsupported": step.unsupported, "warnings": step.warnings,
                "backend": "cloud" if needs_cloud else "local",
            }
            if step.unsupported:
                res = ChatResult(ok=False, status="unsupported",
                                 error="明确不支持：" + "、".join(step.unsupported),
                                 **common)
            elif needs_cloud:
                self._ensure_cloud_context(step)
                res = self._run_cloud(step, dry_run=dry_run, common=common)
            else:
                try:
                    executed = self.execute(step, dry_run=dry_run)
                    res = ChatResult(
                        ok=executed.ok,
                        status="ok" if executed.ok else "error",
                        argv=executed.argv,
                        command=_pretty(executed.argv) if executed.argv else "",
                        commands=[_pretty(c) for c in executed.commands],
                        output_path=executed.output_path,
                        outputs=executed.outputs,
                        stderr_tail=executed.stderr_tail,
                        error=executed.error,
                        **common,
                    )
                except Exception as e:
                    res = ChatResult(ok=False, status="error", error=str(e), **common)
            if not res.ok:
                status = res.status or "error"
                step_results.append(res)
                return PipelineResult(
                    ok=False,
                    status=status,
                    steps_completed=idx,
                    step_results=step_results,
                    outputs=outputs,
                    error=f"第 {idx + 1} 步失败：{res.error}",
                )
            step_out = ""
            if res.output_path:
                step_out = res.output_path
                outputs.append(res.output_path)
            elif res.outputs:
                step_out = res.outputs[0]
                outputs.append(res.outputs[0])
            elif dry_run and step.output and step.output.path:
                step_out = step.output.path
            if step_out:
                prev_output = step_out
                if step.step_id:
                    named_outputs[step.step_id] = step_out
                if use_cache and cache_key and not dry_run:
                    cache_dir.mkdir(parents=True, exist_ok=True)
                    (cache_dir / f"{cache_key}.json").write_text(
                        _json.dumps({"output_path": step_out}, ensure_ascii=False),
                        encoding="utf-8",
                    )
            step_results.append(res)

        return PipelineResult(
            ok=True,
            status="ok",
            steps_completed=len(steps),
            step_results=step_results,
            outputs=outputs,
        )

    def run_pipeline_json(self, json_str: str, dry_run: bool = False) -> "PipelineResult":
        """从 JSON 字符串解析并执行多步 pipeline。
        支持两种顶层格式：{ "steps": [ Plan, ... ] } 或直接 [ Plan, ... ]。"""
        import json as _json
        try:
            parsed = _json.loads(json_str)
        except Exception as e:
            return PipelineResult(ok=False, status="error",
                                  error=f"pipeline JSON 解析失败：{e}")
        if isinstance(parsed, list):
            items = parsed
        elif isinstance(parsed, dict) and isinstance(parsed.get("steps"), list):
            items = parsed["steps"]
        else:
            return PipelineResult(
                ok=False, status="error",
                error="pipeline JSON 必须是数组或包含 steps 数组的对象",
            )
        steps: list[Plan] = []
        for idx, item in enumerate(items):
            try:
                steps.append(Plan.from_dict(item))
            except Exception as e:
                return PipelineResult(ok=False, status="error",
                                      error=f"第 {idx + 1} 步 Plan 解析失败：{e}")
        return self.run_pipeline(steps, dry_run=dry_run)

    def run_batch(self, inputs: list[str], plan_template: Plan,
                  dry_run: bool = False, output_suffix: str = "") -> "BatchResult":
        """批量处理模式：用同一份 Plan 模板对多个输入文件顺序渲染，汇总成功/失败。"""
        results: list[ChatResult] = []
        succeeded = 0
        failed = 0
        for item in inputs:
            plan = Plan.from_dict(plan_template.to_dict())
            if plan.sources:
                plan.sources[0].path = item
            else:
                plan.sources.append(Source(path=item))
            stem = Path(item).stem
            ext = Path(plan.output.path).suffix or ".mp4"
            plan.output.path = f"{stem}{output_suffix}{ext}"
            try:
                executed = self.execute(plan, dry_run=dry_run)
                res = ChatResult(
                    ok=executed.ok,
                    status="ok" if executed.ok else "error",
                    plan=plan,
                    argv=executed.argv,
                    command=_pretty(executed.argv) if executed.argv else "",
                    commands=[_pretty(c) for c in executed.commands],
                    output_path=executed.output_path,
                    outputs=executed.outputs,
                    stderr_tail=executed.stderr_tail,
                    error=executed.error,
                )
            except Exception as e:
                res = ChatResult(ok=False, status="error", plan=plan, error=str(e))
            if res.ok:
                succeeded += 1
            else:
                failed += 1
            results.append(res)
        return BatchResult(
            ok=(failed == 0 and len(results) > 0),
            total=len(results),
            succeeded=succeeded,
            failed=failed,
            results=results,
        )


@dataclass
class PipelineResult:
    ok: bool
    status: str = "ok"
    steps_completed: int = 0
    step_results: list[ChatResult] = field(default_factory=list)
    outputs: list[str] = field(default_factory=list)
    error: str = ""

    def summary(self) -> str:
        if self.ok:
            tail = "（dry-run，未执行）" if not self.outputs else f"，产物：{' -> '.join(self.outputs)}"
            return f"✅ pipeline 完成：{self.steps_completed} 步{tail}"
        return f"❌ pipeline 中断（已完成 {self.steps_completed} 步，状态 {self.status}）：{self.error}"

    def to_dict(self) -> dict[str, Any]:
        return {
            "ok": self.ok,
            "status": self.status,
            "steps_completed": self.steps_completed,
            "outputs": list(self.outputs),
            "error": self.error,
            "step_results": [{
                "ok": r.ok, "status": r.status, "backend": r.backend,
                "command": r.command, "commands": r.commands,
                "output_path": r.output_path, "outputs": r.outputs,
                "error": r.error, "warnings": r.warnings,
            } for r in self.step_results],
        }


@dataclass
class ExecuteResult:
    ok: bool
    argv: list[str] = field(default_factory=list)
    commands: list[list[str]] = field(default_factory=list)
    output_path: str = ""
    outputs: list[str] = field(default_factory=list)
    expected: dict = field(default_factory=dict)
    warnings: list[str] = field(default_factory=list)
    stderr_tail: str = ""
    error: str = ""
    commands_run: int = 0


@dataclass
class BatchResult:
    ok: bool
    total: int = 0
    succeeded: int = 0
    failed: int = 0
    results: list[ChatResult] = field(default_factory=list)

    def to_dict(self) -> dict:
        return {
            "ok": self.ok,
            "total": self.total,
            "succeeded": self.succeeded,
            "failed": self.failed,
            "results": [{
                "ok": r.ok, "status": r.status,
                "command": r.command, "output_path": r.output_path,
                "outputs": r.outputs, "error": r.error,
            } for r in self.results],
        }


def _pretty(argv: list[str]) -> str:
    import shlex
    return " ".join(shlex.quote(str(a)) for a in argv)


def _size_of(p: str) -> int:
    try:
        return Path(p).stat().st_size
    except OSError:
        return 0


def demo_client(workspace: str | Path = "./workspace") -> "FFmpegClient":
    return FFmpegClient(workspace, planner=RulePlanner())


def mock_cloud_client(workspace: str | Path = "./workspace",
                      delay: float = 0.4, **kw) -> "FFmpegClient":
    """带本地链路桩的 Client：不联网、不要 Key，就能跑通 submit→poll→fetch。
    **产物是本机近似转码，不是真实云端 AI 结果**，仅用于架构验证与 demo。"""
    ws = Path(workspace).resolve()
    ws.mkdir(parents=True, exist_ok=True)
    return FFmpegClient(ws, planner=RulePlanner(),
                        cloud_provider=MockCloudProvider(ws, delay=delay),
                        poll_interval=0.1, **kw)
