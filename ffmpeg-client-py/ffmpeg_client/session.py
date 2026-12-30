"""持续剪辑会话：当前成片、对话记录、失败不挪 head、撤销。"""
from __future__ import annotations

import json
import os
import shutil
import sys
from pathlib import Path
from typing import Any

from .client import FFmpegClient
from .config import UserConfig
from .llm import OpenAIPlanner, Planner, RulePlanner
from .runner import probe

OLLAMA_BASE_URL = "http://127.0.0.1:11434/v1"
OLLAMA_MODEL = "qwen2.5:7b"

SESSION_FILE = "session.json"
REPAIR_MARKERS = (
    "不对", "转反", "反了", "再", "改成", "取消刚才", "还是", "太亮", "太暗", "不够",
)
UNDO_MARKERS = ("撤销", "回到上一步", "取消刚才那步", "回到原片")


def _probe_view(path: Path) -> dict[str, Any]:
    if not path.is_file():
        return {"path": path.name, "exists": False}
    info = probe(path)
    summary = info.summary()
    summary["path"] = path.name
    summary["exists"] = True
    summary["has_video"] = info.has_video
    summary["has_audio"] = info.has_audio
    return summary


def planner_for_session(workspace: str | Path) -> Planner:
    """会话规划器：工作区配置 / 环境变量优先；Windows 默认走本机 Ollama。"""
    cfg = UserConfig.load(workspace)
    base = (cfg.llm_base_url or os.environ.get("FFMPEG_LLM_BASE_URL")
            or os.environ.get("OPENAI_BASE_URL") or "").strip()
    model = (cfg.llm_model or os.environ.get("FFMPEG_LLM_MODEL")
             or os.environ.get("OPENAI_MODEL") or "").strip()
    key = (cfg.llm_api_key or os.environ.get("FFMPEG_LLM_API_KEY")
           or os.environ.get("OPENAI_API_KEY") or "").strip()
    if not base and sys.platform == "win32":
        base = OLLAMA_BASE_URL
        model = model or OLLAMA_MODEL
    if base or key:
        return OpenAIPlanner(model=model or None, api_key=key, base_url=base or None)
    return RulePlanner()


class Session:
    """一个工作区就是一段可持续修复的剪辑会话。"""

    def __init__(self, workspace: str | Path, planner: Planner | None = None):
        self.workspace = Path(workspace).resolve()
        self.workspace.mkdir(parents=True, exist_ok=True)
        from .config import apply_packaged_runtime
        apply_packaged_runtime(self.workspace)
        self.planner = planner or planner_for_session(self.workspace)
        self.state = self._load()

    def _empty(self) -> dict[str, Any]:
        return {"originals": [], "head": "", "turns": [], "cursor": -1, "seq": 0}

    def _load(self) -> dict[str, Any]:
        path = self.workspace / SESSION_FILE
        if not path.is_file():
            return self._empty()
        data = json.loads(path.read_text(encoding="utf-8"))
        base = self._empty()
        base.update(data)
        return base

    def _save(self) -> None:
        (self.workspace / SESSION_FILE).write_text(
            json.dumps(self.state, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )

    def snapshot(self) -> dict[str, Any]:
        files = []
        names = []
        for name in list(self.state["originals"]) + [
            t.get("output") for t in self.state["turns"] if t.get("output")
        ]:
            if name and name not in names:
                names.append(name)
        if self.state["head"] and self.state["head"] not in names:
            names.append(self.state["head"])
        for name in names:
            view = _probe_view(self.workspace / name)
            view["role"] = "original" if name in self.state["originals"] else "output"
            view["current"] = name == self.state["head"]
            files.append(view)
        return {
            "originals": list(self.state["originals"]),
            "head": self.state["head"],
            "turns": list(self.state["turns"]),
            "cursor": self.state["cursor"],
            "files": files,
        }

    def add_original(self, src: str | Path) -> dict[str, Any]:
        src_p = Path(src).expanduser().resolve()
        if not src_p.is_file():
            raise FileNotFoundError(f"素材不存在：{src_p}")
        dst = (self.workspace / src_p.name).resolve()
        if dst.parent != self.workspace:
            raise ValueError("素材名不能含子目录")
        if src_p != dst:
            shutil.copy2(src_p, dst)
        if dst.name not in self.state["originals"]:
            self.state["originals"].append(dst.name)
        if not self.state["head"]:
            self.state["head"] = dst.name
            self.state["cursor"] = 0
        self._save()
        info = _probe_view(dst)
        info["ok"] = True
        return info

    def set_head(self, name: str) -> dict[str, Any]:
        target = Path(name).name
        if not (self.workspace / target).is_file():
            raise FileNotFoundError(f"找不到文件：{target}")
        self.state["head"] = target
        self._save()
        return self.snapshot()

    def _heads(self) -> list[str]:
        heads: list[str] = []
        if self.state["originals"]:
            heads.append(self.state["originals"][0])
        for turn in self.state["turns"]:
            if turn.get("ok") and turn.get("output"):
                heads.append(turn["output"])
        return heads

    def undo(self) -> dict[str, Any]:
        heads = self._heads()
        if not heads:
            return self.snapshot()
        try:
            idx = heads.index(self.state["head"])
        except ValueError:
            idx = len(heads) - 1
        if idx > 0:
            self.state["head"] = heads[idx - 1]
            self.state["cursor"] = idx - 1
            self._save()
        return self.snapshot()

    def _kind(self, text: str) -> str:
        compact = text.replace(" ", "")
        if any(marker in compact for marker in UNDO_MARKERS):
            return "undo"
        if self.state["turns"] and any(marker in compact for marker in REPAIR_MARKERS):
            return "repair"
        return "edit"

    def _mentioned_extras(self, text: str) -> list[str]:
        extras = []
        head = self.state["head"]
        for path in sorted(self.workspace.iterdir()):
            if not path.is_file() or path.name.startswith("_") or path.name == SESSION_FILE:
                continue
            if path.name == head:
                continue
            if path.name in text:
                extras.append(path.name)
        return extras

    def _next_output_name(self, suffix: str) -> str:
        self.state["seq"] = int(self.state.get("seq") or 0) + 1
        return f"head_{self.state['seq']:03d}{suffix or '.mp4'}"

    def _last_success(self) -> dict[str, Any] | None:
        for turn in reversed(self.state["turns"]):
            if turn.get("ok"):
                return turn
        return None

    def say(self, text: str, voice_raw: str | None = None) -> dict[str, Any]:
        prompt = (text or "").strip()
        if not prompt:
            raise ValueError("指令为空")
        kind = self._kind(prompt)
        if kind == "undo":
            snap = self.undo()
            turn = {
                "kind": "undo",
                "text": prompt,
                "voice_raw": voice_raw or "",
                "ok": True,
                "status": "ok",
                "input": "",
                "output": snap["head"],
                "recognized": [],
                "warnings": [],
                "unsupported": [],
                "command": "",
                "before": {},
                "after": _probe_view(self.workspace / snap["head"]) if snap["head"] else {},
                "validation": [],
                "error": "",
            }
            self.state["turns"].append(turn)
            self._save()
            return turn

        head = self.state["head"]
        if not head:
            raise RuntimeError("请先拖入或选择素材")
        before = _probe_view(self.workspace / head)
        extras = self._mentioned_extras(prompt)
        client = FFmpegClient(self.workspace, planner=self.planner)
        client.add_media(self.workspace / head)
        for extra in extras:
            client.add_media(self.workspace / extra)

        revision = ""
        last = self._last_success()
        if kind == "repair" and last:
            revision = json.dumps(
                {
                    "previous_text": last.get("text"),
                    "previous_plan": last.get("plan"),
                    "previous_output": last.get("output"),
                    "user_fix": prompt,
                },
                ensure_ascii=False,
            )

        result = client.chat(prompt, dry_run=False, revision=revision)
        output_name = ""
        after: dict[str, Any] = {}
        if result.ok and result.output_path:
            produced = Path(result.output_path)
            if not produced.is_absolute():
                produced = self.workspace / produced
            suffix = produced.suffix or Path(head).suffix or ".mp4"
            output_name = self._next_output_name(suffix)
            dest = self.workspace / output_name
            if produced.resolve() != dest.resolve():
                shutil.copy2(produced, dest)
                if produced.parent.resolve() == self.workspace and produced.name not in self.state["originals"]:
                    produced.unlink(missing_ok=True)
            self.state["head"] = output_name
            after = _probe_view(dest)

        turn = {
            "kind": kind,
            "text": prompt,
            "voice_raw": voice_raw or "",
            "ok": bool(result.ok),
            "status": result.status,
            "input": head,
            "output": output_name,
            "recognized": list(result.recognized),
            "warnings": list(result.warnings),
            "unsupported": list(result.unsupported),
            "command": result.command,
            "before": before,
            "after": after,
            "validation": list(result.validation),
            "error": result.error,
            "plan": result.plan.to_dict() if result.plan else None,
        }
        self.state["turns"].append(turn)
        self._save()
        return turn
