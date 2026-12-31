"""持久化用户配置（`<workspace>/config.json`），零第三方依赖。

支持通过本地模型输出部分 JSON patch 增量合并：一次配置持续生效，直到再次被修改。
"""
from __future__ import annotations

import json
from dataclasses import asdict, dataclass
import os
from pathlib import Path
from typing import Any


@dataclass
class UserConfig:
    llm_base_url: str = ""
    llm_model: str = ""
    llm_api_key: str = ""
    asr_bin: str = ""
    asr_model_dir: str = ""
    asr_language: str = ""
    audio_device: str = ""  # --voice 使用的麦克风，空则自动选择
    default_preset: str = ""
    default_loudnorm: float | None = None
    default_subtitle_font: str = ""
    ffmpeg_bin: str = ""
    ffprobe_bin: str = ""
    denoise_model: str = ""

    @staticmethod
    def config_path(workspace: str | Path) -> Path:
        return Path(workspace) / "config.json"

    @classmethod
    def load(cls, workspace: str | Path) -> "UserConfig":
        p = cls.config_path(workspace)
        if not p.is_file():
            return cls()
        try:
            data = json.loads(p.read_text(encoding="utf-8-sig"))
        except Exception:
            return cls()
        cfg = cls()
        cfg.apply_patch(data)
        return cfg

    def save(self, workspace: str | Path) -> Path:
        d = Path(workspace)
        d.mkdir(parents=True, exist_ok=True)
        p = self.config_path(d)
        p.write_text(json.dumps(self.to_dict(), ensure_ascii=False, indent=2), encoding="utf-8")
        return p

    def apply_patch(self, patch: dict[str, Any]) -> None:
        if not isinstance(patch, dict):
            raise ValueError("配置 patch 必须是 JSON 对象")
        allowed = set(self.__dataclass_fields__.keys())
        for k, v in patch.items():
            if k in allowed:
                setattr(self, k, v)

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)


def resolve_workspace_path(workspace: str | Path, configured: str, *, expect_dir: bool = False) -> str:
    """把配置里的相对路径解析到工作区或完整包根目录。"""
    raw = (configured or "").strip()
    if not raw:
        return ""
    path = Path(raw)
    if path.exists():
        return str(path.resolve())
    ws = Path(workspace).resolve()
    for base in (ws, ws.parent):
        cand = (base / raw).resolve()
        if expect_dir and cand.is_dir():
            return str(cand)
        if not expect_dir and cand.is_file():
            return str(cand)
        if cand.exists():
            return str(cand)
    return raw


def apply_packaged_runtime(workspace: str | Path) -> None:
    """完整包解压后，把包内 ffmpeg / ffprobe / funasr-mnn 接到当前进程。"""
    ws = Path(workspace).resolve()
    pkg = ws.parent
    bin_dir = pkg / "bin"
    if bin_dir.is_dir():
        current = os.environ.get("PATH", "")
        prefix = str(bin_dir)
        if prefix not in current.split(os.pathsep):
            os.environ["PATH"] = prefix + os.pathsep + current

    cfg = UserConfig.load(ws)
    ffmpeg = resolve_workspace_path(ws, cfg.ffmpeg_bin)
    ffprobe = resolve_workspace_path(ws, cfg.ffprobe_bin)
    if ffmpeg and Path(ffmpeg).is_file():
        os.environ["FFMPEG_BIN"] = ffmpeg
    elif (bin_dir / ("ffmpeg.exe" if os.name == "nt" else "ffmpeg")).is_file():
        os.environ["FFMPEG_BIN"] = str(bin_dir / ("ffmpeg.exe" if os.name == "nt" else "ffmpeg"))
    if ffprobe and Path(ffprobe).is_file():
        os.environ["FFPROBE_BIN"] = ffprobe
    elif (bin_dir / ("ffprobe.exe" if os.name == "nt" else "ffprobe")).is_file():
        os.environ["FFPROBE_BIN"] = str(bin_dir / ("ffprobe.exe" if os.name == "nt" else "ffprobe"))

    try:
        from .runner import available_encoders, hw_encoder_usable
        available_encoders.cache_clear()
        hw_encoder_usable.cache_clear()
    except Exception:
        pass
