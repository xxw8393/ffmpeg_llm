"""v0.4 异步任务层：把「云端能力」抽象成 submit → poll → fetch 三段式。

设计取舍（对齐文章里那套 AI MediaKit 的架构，但不接任何第三方）：
- CloudProvider 是接口，真实 provider（火山 / 自建服务）以后实现同一个 ABC 即可插进来；
- 核心 Client 不依赖任何账号、Key、网络，零依赖属性不变；
- 没配 provider 时显式拒绝（status=cloud_unavailable），**绝不静默降级**成
  一个看起来成功的本地结果 —— 这正是文章里 cloud-first 缺 Key 静默降级踩的坑；
- MockCloudProvider 是时间戳驱动的本地桩，用来真跑通 submit→poll→fetch 链路。
  它产出的只是本地近似转码，不是真实 AI 结果，warning 里会写明。

任务状态落在 workspace/_tasks/<task_id>/task.json，可重启后继续轮询。
"""
from __future__ import annotations

import json
import shutil
import subprocess
import time
import uuid
from abc import ABC, abstractmethod
from dataclasses import dataclass, field, asdict
from pathlib import Path
from typing import Any

from .runner import ffmpeg_bin, probe
from .schema import CLOUD_CAPABILITIES, cloud_output_suffix

TASK_STATES = ("pending", "running", "succeeded", "failed")


@dataclass
class TaskRecord:
    """一个云端异步任务的可序列化快照。给上层 Agent 看的就是这个对象。"""
    task_id: str
    op: str
    provider: str
    backend: str = "cloud"
    state: str = "pending"
    poll_count: int = 0
    submitted_at: float = 0.0
    due_at: float = 0.0
    inputs: list[str] = field(default_factory=list)
    output: str = ""
    params: dict[str, Any] = field(default_factory=dict)
    outputs: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    error: str = ""

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> "TaskRecord":
        allowed = {f for f in cls.__dataclass_fields__}
        return cls(**{k: v for k, v in d.items() if k in allowed})

    @property
    def done(self) -> bool:
        return self.state in ("succeeded", "failed")


class CloudProvider(ABC):
    """可插拔云端后端。真实 provider 只需要实现这四个方法。"""

    name: str = "abstract"

    @abstractmethod
    def available(self) -> bool:
        """是否可用（有 Key / 服务可达）。不可用由 Client 显式报 cloud_unavailable。"""

    @abstractmethod
    def submit(self, op: str, params: dict[str, Any],
               inputs: list[str], output: str) -> TaskRecord:
        """提交异步任务，立刻返回 pending 的 TaskRecord（不阻塞）。"""

    @abstractmethod
    def poll(self, task_id: str) -> TaskRecord:
        """查询一次状态。真实 provider 这里是 HTTP 查询；本地桩靠时间戳推进。"""

    @abstractmethod
    def fetch(self, task_id: str, target: str | None = None) -> TaskRecord:
        """把云端产物落到 workspace 的目标路径。"""


class MockCloudProvider(CloudProvider):
    """零依赖的链路验证桩。

    submit 只写任务文件；第一次 poll 若还没到 due_at 就返回 running；
    到点后调用本机 FFmpeg 生成一个「近似产物」并标记 succeeded；fetch 复制到目标。
    这样 demo / 测试能真跑完 submit→poll→fetch 全链路，且完全不需要网络与 Key。
    """

    name = "mock"

    def __init__(self, workspace: str | Path, delay: float = 0.4):
        self.workspace = Path(workspace).resolve()
        self.delay = max(0.0, float(delay))
        self.root = self.workspace / "_tasks"
        self.root.mkdir(parents=True, exist_ok=True)

    def available(self) -> bool:
        return True

    # ------------------------------------------------------------ 任务文件
    def _dir(self, task_id: str) -> Path:
        # task_id 只由本模块生成，仍校验一次，避免路径穿越
        if not task_id.startswith("task_") or "/" in task_id or "\\" in task_id:
            raise ValueError(f"非法 task_id：{task_id}")
        return self.root / task_id

    def _load(self, task_id: str) -> TaskRecord:
        p = self._dir(task_id) / "task.json"
        if not p.is_file():
            raise FileNotFoundError(f"任务不存在：{task_id}")
        return TaskRecord.from_dict(json.loads(p.read_text(encoding="utf-8")))

    def _save(self, rec: TaskRecord) -> TaskRecord:
        d = self._dir(rec.task_id)
        d.mkdir(parents=True, exist_ok=True)
        (d / "task.json").write_text(
            json.dumps(rec.to_dict(), ensure_ascii=False, indent=2), encoding="utf-8")
        return rec

    # ------------------------------------------------------------ 三段式
    def submit(self, op: str, params: dict[str, Any],
               inputs: list[str], output: str) -> TaskRecord:
        if op not in CLOUD_CAPABILITIES:
            raise ValueError(f"未知的 cloud_op：{op}")
        now = time.time()
        rec = TaskRecord(
            task_id="task_" + uuid.uuid4().hex[:12],
            op=op, provider=self.name, state="pending",
            submitted_at=now, due_at=now + self.delay,
            inputs=list(inputs), output=output, params=dict(params or {}),
            warnings=[
                "mock provider 仅验证 submit→poll→fetch 链路；产物是本机 FFmpeg 近似转码，"
                "不是真实云端 AI 结果",
            ],
        )
        return self._save(rec)

    def poll(self, task_id: str) -> TaskRecord:
        rec = self._load(task_id)
        rec.poll_count += 1
        if rec.done:
            return self._save(rec)
        if time.time() < rec.due_at:
            rec.state = "running"
            return self._save(rec)
        try:
            produced = self._materialize(rec)
            rec.outputs = [str(p) for p in produced]
            rec.state = "succeeded"
        except Exception as e:  # 桩也要诚实报错，不吞异常
            rec.state = "failed"
            rec.error = f"{type(e).__name__}: {e}"
        return self._save(rec)

    def _materialize(self, rec: TaskRecord) -> list[Path]:
        """到点后生成近似产物。所有路径都在 _tasks/<id>/ 内。"""
        d = self._dir(rec.task_id)
        ext = cloud_output_suffix(rec.op)
        dst = d / f"result.{ext}"
        src = Path(rec.inputs[0]) if rec.inputs else None

        if ext == "srt":
            dst.write_text(
                "1\n00:00:00,000 --> 00:00:03,000\n[mock] 云端 ASR 占位字幕\n",
                encoding="utf-8")
            return [dst]
        if src is None or not src.is_file():
            raise FileNotFoundError(f"云端任务的输入素材不存在：{src}")

        info = probe(src)
        cmd: list[str] = [ffmpeg_bin(), "-hide_banner", "-loglevel", "error", "-y",
                          "-i", str(src)]
        if ext in ("png", "jpg", "jpeg"):
            cmd += ["-frames:v", "1", "-update", "1"]
        elif ext in ("mp3", "wav", "m4a", "flac", "ogg", "opus"):
            if not info.has_audio and not info.has_video:
                raise ValueError("素材里没有可提取的音轨")
            cmd += ["-vn", "-t", "3", "-c:a",
                    "libmp3lame" if ext == "mp3" else "pcm_s16le"]
        elif info.has_video:
            vf = {
                "super_resolution": "scale=iw*1.5:ih*1.5:flags=lanczos,unsharp=5:5:0.5",
            }.get(rec.op, "scale=iw:ih")
            cmd += ["-t", "3", "-vf", vf, "-an", "-c:v", "libx264",
                    "-preset", "ultrafast", "-crf", "32", "-pix_fmt", "yuv420p"]
        else:
            # 纯音频素材要视频类产物：造一帧黑底，保证链路仍能走完
            cmd = [ffmpeg_bin(), "-hide_banner", "-loglevel", "error", "-y",
                   "-f", "lavfi", "-i", "color=c=black:s=320x240:r=25:d=1",
                   "-frames:v", "1", "-c:v", "libx264", "-preset", "ultrafast",
                   "-crf", "32", "-pix_fmt", "yuv420p"]
        cmd.append(str(dst))
        r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           text=True, timeout=120)
        if r.returncode != 0 or not dst.is_file():
            raise RuntimeError("mock 产物生成失败：" + (r.stderr or "")[-300:])
        return [dst]

    def fetch(self, task_id: str, target: str | None = None) -> TaskRecord:
        rec = self._load(task_id)
        if rec.state != "succeeded":
            rec.error = rec.error or f"任务尚未成功（state={rec.state}），不能 fetch"
            return rec
        if not rec.outputs:
            rec.error = "任务成功但没有产物"
            rec.state = "failed"
            return self._save(rec)
        name = target or rec.output
        # 输出路径锁在 workspace 内（与编译器同一条安全边界）
        dst = (self.workspace / Path(name).name).resolve()
        if dst.parent != self.workspace:
            raise ValueError("云端产物路径不能含子目录")
        src = Path(rec.outputs[0])
        if not src.is_file():
            rec.state, rec.error = "failed", "内部产物已丢失"
            return self._save(rec)
        # 用 copyfile 而不是 copy2：受限沙箱里 copystat(utime) 可能被拒
        shutil.copyfile(src, dst)
        rec.outputs = [str(dst)]
        rec.warnings.append(f"已落盘：{dst.name}")
        return self._save(rec)


class TaskRunner:
    """把 CloudProvider 的三段式包装成一次可等待的执行，也支持分步调用。"""

    def __init__(self, provider: CloudProvider, poll_interval: float = 0.15,
                 timeout: float = 900.0):
        self.provider = provider
        self.poll_interval = max(0.01, float(poll_interval))
        self.timeout = max(1.0, float(timeout))

    def submit(self, op: str, params: dict[str, Any],
               inputs: list[str], output: str) -> TaskRecord:
        return self.provider.submit(op, params, inputs, output)

    def poll(self, task_id: str) -> TaskRecord:
        return self.provider.poll(task_id)

    def fetch(self, task_id: str, target: str | None = None) -> TaskRecord:
        return self.provider.fetch(task_id, target)

    def run(self, op: str, params: dict[str, Any],
            inputs: list[str], output: str) -> TaskRecord:
        """submit → 轮询 → fetch 一次跑完。轮询上限到了就明确 failed，不假装成功。"""
        if not self.provider.available():
            rec = TaskRecord(task_id="task_unavailable", op=op,
                             provider=self.provider.name, state="failed",
                             error="云端 provider 不可用")
            return rec
        rec = self.provider.submit(op, params, inputs, output)
        deadline = time.time() + self.timeout
        while not rec.done:
            if time.time() > deadline:
                rec.state = "failed"
                rec.error = f"轮询超时（>{self.timeout:.0f}s），任务可能仍在云端运行"
                break
            time.sleep(self.poll_interval)
            rec = self.provider.poll(rec.task_id)
        if rec.state == "succeeded":
            rec = self.provider.fetch(rec.task_id, output)
        return rec


def task_inputs(plan: Any, workspace: str | Path) -> list[str]:
    """从 Plan 里挑出云端任务的输入素材（实体文件，跳过 color/testsrc）。"""
    ws = Path(workspace).resolve()
    out: list[str] = []
    for s in plan.sources:
        if s.kind in ("color", "testsrc") or not s.path:
            continue
        p = (ws / Path(s.path).name).resolve()
        if p.parent == ws and p.is_file():
            out.append(str(p))
    return out


def task_output(plan: Any) -> str:
    """云端任务的目标产物名：优先 cloud_params.output，否则 Plan 的 output.path。"""
    params = getattr(plan, "cloud_params", None) or {}
    name = str(params.get("output") or "")
    if not name:
        outs = plan.all_outputs
        name = outs[0].path if outs else "out.mp4"
    suffix = cloud_output_suffix(plan.cloud_op)
    stem = Path(name).stem or "cloud"
    return f"{stem}.{suffix}"
