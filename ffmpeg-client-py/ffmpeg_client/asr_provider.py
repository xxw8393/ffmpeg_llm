"""零依赖本地 ASR 子进程适配器（可插拔 CloudProvider）。

把视频先通过 FFmpeg 抽取为 16kHz 单声道 PCM S16LE WAV，再调用任意本地
FunASR / MNN / Whisper 命令行二进制生成 .srt 字幕，全程 shell=False。

用法示例：
    from ffmpeg_client import FFmpegClient
    from ffmpeg_client.asr_provider import SubprocessAsrProvider

    provider = SubprocessAsrProvider(
        workspace="./ws",
        cmd_template=["/opt/funasr-mnn/asr", "--input", "{wav}", "--output", "{srt}"],
        enhance_audio=True,
    )
    client = FFmpegClient("./ws", cloud_provider=provider)
"""
from __future__ import annotations

import json
import shutil
import subprocess
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .runner import extract_speech_audio
from .tasks import CloudProvider, TaskRecord


@dataclass
class LocalAsrConfig:
    """与 Rust `LocalAsrConfig` 对等：本地 CLI 把 16kHz WAV 转成 `.srt`。"""

    bin: str
    model_dir: str = ""
    language: str = "auto"
    enhance_audio: bool = False

    def build_args(self, wav: str | Path, srt: str | Path) -> list[str]:
        args = ["--input", str(wav), "--output", str(srt)]
        if self.model_dir:
            args += ["--model", self.model_dir]
        if self.language and self.language != "auto":
            args += ["--language", self.language]
        return args

    def transcribe_wav(self, wav: str | Path, out_srt: str | Path, timeout: int = 300) -> Path:
        wav_p, srt_p = Path(wav), Path(out_srt)
        if not wav_p.is_file():
            raise FileNotFoundError(f"找不到语音文件：{wav_p}")
        srt_p.parent.mkdir(parents=True, exist_ok=True)
        cmd = [self.bin, *self.build_args(wav_p, srt_p)]
        try:
            proc = subprocess.run(cmd, shell=False, capture_output=True, text=True,
                                  timeout=timeout, check=False)
        except FileNotFoundError as e:
            raise RuntimeError(f"启动本地 ASR（{self.bin}）失败：{e}") from e
        except Exception as e:
            raise RuntimeError(f"启动本地 ASR（{self.bin}）失败：{e}") from e
        if proc.returncode != 0 or not srt_p.is_file():
            raise RuntimeError(f"本地 ASR 失败（退出码 {proc.returncode}）或未生成字幕文件")
        return srt_p


class SubprocessAsrProvider(CloudProvider):
    """通过本地 CLI 二进制执行 asr_subtitles 的零依赖 CloudProvider。"""

    name = "subprocess_asr"

    def __init__(self, workspace: str | Path, cmd_template: list[str],
                 enhance_audio: bool = False, timeout: int = 300):
        self.workspace = Path(workspace).resolve()
        self.cmd_template = list(cmd_template)
        self.enhance_audio = enhance_audio
        self.timeout = timeout
        self.root = self.workspace / "_tasks"
        self.root.mkdir(parents=True, exist_ok=True)

    def available(self) -> bool:
        return bool(self.cmd_template) and (
            Path(self.cmd_template[0]).is_file() or shutil.which(self.cmd_template[0]) is not None
        )

    def _task_dir(self, task_id: str) -> Path:
        return self.root / task_id

    def _save(self, rec: TaskRecord) -> None:
        d = self._task_dir(rec.task_id)
        d.mkdir(parents=True, exist_ok=True)
        (d / "task.json").write_text(
            json.dumps(rec.to_dict(), ensure_ascii=False, indent=2), encoding="utf-8"
        )

    def _load(self, task_id: str) -> TaskRecord:
        p = self._task_dir(task_id) / "task.json"
        if not p.is_file():
            raise FileNotFoundError(f"任务不存在：{task_id}")
        return TaskRecord.from_dict(json.loads(p.read_text(encoding="utf-8")))

    def submit(self, op: str, params: dict[str, Any],
               inputs: list[str], output: str) -> TaskRecord:
        task_id = f"task_{uuid.uuid4().hex[:10]}"
        rec = TaskRecord(
            task_id=task_id, op=op, provider=self.name, state="pending",
            inputs=list(inputs), output=output, params=dict(params),
        )
        if op != "asr_subtitles":
            rec.state = "failed"
            rec.error = f"SubprocessAsrProvider 仅支持 asr_subtitles，不支持 {op}"
        elif not inputs:
            rec.state = "failed"
            rec.error = "缺少输入视频/音频文件"
        self._save(rec)
        return rec

    def poll(self, task_id: str) -> TaskRecord:
        rec = self._load(task_id)
        if rec.done:
            return rec
        d = self._task_dir(task_id)
        src = Path(rec.inputs[0])
        wav = d / "speech.wav"
        srt = d / "out.srt"

        # 1) FFmpeg 抽取 16kHz 单声道 PCM S16LE WAV
        ext_res = extract_speech_audio(src, wav, sample_rate=16000, channels=1,
                                       enhance=self.enhance_audio, timeout=self.timeout)
        if not ext_res.ok:
            rec.state = "failed"
            rec.error = f"语音抽取失败：{ext_res.error}"
            self._save(rec)
            return rec

        # 2) 调用本地 ASR 二进制（全程 shell=False）
        cmd = [
            tok.replace("{wav}", str(wav)).replace("{srt}", str(srt))
            for tok in self.cmd_template
        ]
        try:
            proc = subprocess.run(cmd, shell=False, capture_output=True, text=True,
                                  timeout=self.timeout, check=False)
        except Exception as e:
            rec.state = "failed"
            rec.error = f"ASR 执行失败：{e}"
            self._save(rec)
            return rec

        if proc.returncode != 0 or not srt.is_file():
            rec.state = "failed"
            rec.error = f"ASR 退出码 {proc.returncode} 或未生成字幕文件"
            self._save(rec)
            return rec

        rec.state = "succeeded"
        rec.outputs = [str(srt)]
        self._save(rec)
        return rec

    def fetch(self, task_id: str, target: str | None = None) -> TaskRecord:
        rec = self._load(task_id)
        if rec.state != "succeeded" or not rec.outputs:
            return rec
        dst_name = Path(target or rec.output or "out.srt").name
        dst = (self.workspace / dst_name).resolve()
        shutil.copy2(rec.outputs[0], dst)
        rec.outputs = [dst.name]
        self._save(rec)
        return rec
