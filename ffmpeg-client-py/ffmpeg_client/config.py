"""持久化用户配置（`<workspace>/config.json`），零第三方依赖。

支持通过本地模型输出部分 JSON patch 增量合并：一次配置持续生效，直到再次被修改。
"""
from __future__ import annotations

import json
from dataclasses import asdict, dataclass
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
            data = json.loads(p.read_text(encoding="utf-8"))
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
