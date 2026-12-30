"""ffprobe 探测 + 受控执行 + 产物校验。全程 shell=False，不把任何字符串交给 shell。"""
from __future__ import annotations

import json
import os
import subprocess
from dataclasses import dataclass, field
from functools import lru_cache
from pathlib import Path

def ffmpeg_bin() -> str:
    return os.environ.get("FFMPEG_BIN", "ffmpeg")


def ffprobe_bin() -> str:
    return os.environ.get("FFPROBE_BIN", "ffprobe")


# 兼容旧测试与示例：模块导入时的默认名。运行时请走 ffmpeg_bin() / ffprobe_bin()。
FFMPEG = ffmpeg_bin()
FFPROBE = ffprobe_bin()


@dataclass
class MediaInfo:
    path: str
    duration: float | None = None
    width: int | None = None
    height: int | None = None
    vcodec: str = ""
    acodec: str = ""
    has_video: bool = False
    has_audio: bool = False
    has_subtitle: bool = False
    fps: float | None = None
    bit_rate: int | None = None
    sample_rate: int | None = None
    channels: int | None = None
    # 下面这些是给 LLM 判断「要不要旋转 / 是否有内嵌字幕 / HDR」用的
    rotation: float = 0.0
    pix_fmt: str = ""
    color_space: str = ""
    color_transfer: str = ""
    color_primaries: str = ""
    time_base: str = ""
    sar: str = ""
    nb_frames: int | None = None
    container: str = ""
    subtitle_langs: list[str] = field(default_factory=list)

    @property
    def is_hdr(self) -> bool:
        return any(k in (self.color_transfer + self.color_primaries).lower()
                   for k in ("smpte2084", "arib-std-b67", "bt2020"))

    def summary(self) -> dict:
        d = {
            "path": os.path.basename(self.path),
            "duration_s": round(self.duration, 2) if self.duration else None,
            "resolution": f"{self.width}x{self.height}" if self.width else None,
            "fps": round(self.fps, 2) if self.fps else None,
            "video": self.vcodec or None,
            "audio": self.acodec or None,
            "sample_rate": self.sample_rate,
            "channels": self.channels,
            "bit_rate_kbps": round(self.bit_rate / 1000) if self.bit_rate else None,
            "container": self.container or None,
            "rotation": self.rotation or None,
            "pix_fmt": self.pix_fmt or None,
            "hdr": self.is_hdr or None,
            "nb_frames": self.nb_frames,
            "time_base": self.time_base or None,
            "subtitle_langs": self.subtitle_langs or None,
        }
        return {k: v for k, v in d.items() if v is not None}


def _f(v) -> float | None:
    try:
        return float(v)
    except (TypeError, ValueError):
        return None


def _i(v) -> int | None:
    try:
        return int(v)
    except (TypeError, ValueError):
        return None


def probe(path: str | Path, timeout: int = 20) -> MediaInfo:
    p = str(path)
    if not os.path.isfile(p):
        return MediaInfo(path=p)
    argv = [ffprobe_bin(), "-v", "error", "-show_format", "-show_streams", "-of", "json", p]
    try:
        r = subprocess.run(argv, shell=False, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            return MediaInfo(path=p)
        data = json.loads(r.stdout)
    except (subprocess.TimeoutExpired, json.JSONDecodeError, OSError):
        return MediaInfo(path=p)

    info = MediaInfo(path=p)
    fmt = data.get("format", {}) or {}
    info.duration = _f(fmt.get("duration"))
    info.bit_rate = _i(fmt.get("bit_rate"))
    info.container = fmt.get("format_name", "")

    for st in data.get("streams", []):
        ctype = st.get("codec_type")
        if ctype == "video" and not info.has_video:
            info.has_video = True
            info.vcodec = st.get("codec_name", "")
            info.width = _i(st.get("width"))
            info.height = _i(st.get("height"))
            info.pix_fmt = st.get("pix_fmt", "") or ""
            info.color_space = st.get("color_space", "") or ""
            info.color_transfer = st.get("color_transfer", "") or ""
            info.color_primaries = st.get("color_primaries", "") or ""
            info.time_base = st.get("time_base", "") or ""
            info.sar = st.get("sample_aspect_ratio", "") or ""
            info.nb_frames = _i(st.get("nb_frames"))
            try:
                num, den = st.get("avg_frame_rate", "0/1").split("/")
                if float(den):
                    info.fps = float(num) / float(den)
            except (ValueError, ZeroDivisionError, AttributeError):
                pass
            # 手机竖拍素材的旋转信息在 side_data_list / tags 里，不读会转错方向
            for sd in st.get("side_data_list", []) or []:
                if "rotation" in sd:
                    info.rotation = _f(sd["rotation"]) or 0.0
            if not info.rotation:
                info.rotation = _f((st.get("tags") or {}).get("rotate")) or 0.0
        elif ctype == "audio" and not info.has_audio:
            info.has_audio = True
            info.acodec = st.get("codec_name", "")
            info.sample_rate = _i(st.get("sample_rate"))
            info.channels = _i(st.get("channels"))
        elif ctype == "subtitle":
            info.has_subtitle = True
            lang = (st.get("tags") or {}).get("language")
            if lang:
                info.subtitle_langs.append(lang)

    if info.duration is None:
        for st in data.get("streams", []):
            info.duration = _f(st.get("duration"))
            if info.duration:
                break
    return info


@lru_cache(maxsize=1)
def available_encoders() -> frozenset[str]:
    """一次探测本机可用编码器，用于硬件编码不可用时的自动回退。"""
    try:
        r = subprocess.run([ffmpeg_bin(), "-hide_banner", "-encoders"],
                           shell=False, capture_output=True, text=True, timeout=15)
        names = set()
        for line in r.stdout.splitlines():
            parts = line.split()
            if len(parts) >= 2 and parts[0][:1] in ("V", "A"):
                names.add(parts[1])
        return frozenset(names)
    except (OSError, subprocess.TimeoutExpired):
        return frozenset()


@lru_cache(maxsize=16)
def hw_encoder_usable(enc: str) -> bool:
    """注册表里有 h264_nvenc 不代表机器有 GPU。真编一帧才知道。"""
    argv = [ffmpeg_bin(), "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "color=c=black:s=64x64:r=1:d=1",
            "-frames:v", "1", "-c:v", enc, "-f", "null", "-"]
    try:
        r = subprocess.run(argv, shell=False, capture_output=True,
                           text=True, timeout=12)
        return r.returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


@dataclass
class RunResult:
    ok: bool
    argv: list[str] = field(default_factory=list)
    output_path: str = ""
    returncode: int = -1
    stderr_tail: str = ""
    error: str = ""

    @property
    def command(self) -> str:
        """仅用于展示/打印，绝不用于执行。"""
        import shlex
        return " ".join(shlex.quote(a) for a in self.argv)


def _run_one(argv: list[str], output_path: str, timeout: int) -> RunResult:
    if not argv or argv[0] != ffmpeg_bin():
        return RunResult(ok=False, argv=argv, error="拒绝执行非 FFmpeg 命令")
    try:
        r = subprocess.run(
            argv, shell=False, capture_output=True, text=True,
            timeout=timeout, check=False,
        )
    except FileNotFoundError:
        return RunResult(ok=False, argv=argv, error=f"找不到 {ffmpeg_bin()}，请先安装 FFmpeg")
    except subprocess.TimeoutExpired:
        return RunResult(ok=False, argv=argv, error=f"执行超时（>{timeout}s）")
    except OSError as e:
        return RunResult(ok=False, argv=argv, error=f"执行失败：{e}")

    tail = "\n".join(r.stderr.strip().splitlines()[-25:])
    paths = list(output_path) if isinstance(output_path, (list, tuple)) else [output_path]
    paths = [p for p in paths if p]
    import glob as _glob

    def _exists(p: str) -> bool:
        if "%" in p or "*" in p:
            # 图片序列 / HLS 切片：路径是模板，按 glob 判断有没有真的产出文件
            return bool(_glob.glob(p.replace("%04d", "*").replace("%03d", "*")))
        return os.path.exists(p)

    ok = r.returncode == 0 and (not paths or all(_exists(p) for p in paths))
    return RunResult(
        ok=ok, argv=argv,
        output_path=(paths[0] if paths else "") if ok else "",
        returncode=r.returncode, stderr_tail=tail,
        error="" if ok else (f"FFmpeg 退出码 {r.returncode}" if r.returncode else "未生成产物文件"),
    )


def run(argv: list[str], output_path: str = "", timeout: int = 900) -> RunResult:
    """执行编译好的单条 argv。返回结构化结果，不抛裸异常。"""
    return _run_one(argv, output_path, timeout)


def run_commands(commands: list[list[str]], output_paths: list[str],
                 timeout: int = 900) -> list[RunResult]:
    """按序执行多条 argv（2-pass 编码用），前一条失败就不再跑后面的。"""
    results: list[RunResult] = []
    for i, cmd in enumerate(commands):
        # 中间 pass 的产物是日志/空文件，不校验；最后一条校验全部产物
        expect = list(output_paths) if i == len(commands) - 1 else ""
        r = _run_one(cmd, expect, timeout)
        results.append(r)
        if not r.ok:
            break
    return results


def keyframe_times(path: str | Path, timeout: int = 20) -> list[float]:
    """读取视频里真正落下的 I 帧时间戳，用来验证强制关键帧是否生效。"""
    argv = [ffprobe_bin(), "-v", "error", "-select_streams", "v:0",
            "-skip_frame", "nokey", "-show_entries", "frame=best_effort_timestamp_time",
            "-of", "csv=p=0", str(path)]
    try:
        r = subprocess.run(argv, shell=False, capture_output=True, text=True, timeout=timeout)
        if r.returncode != 0:
            return []
        out = []
        for line in r.stdout.splitlines():
            line = line.strip().rstrip(",")
            v = _f(line)
            if v is not None:
                out.append(round(v, 3))
        return sorted(set(out))[:50]
    except (OSError, subprocess.TimeoutExpired):
        return []


@dataclass
class Verification:
    """产物回读校验：把「看起来成功了」变成「确实符合要求」。"""
    path: str
    duration: float | None = None
    width: int | None = None
    height: int | None = None
    fps: float | None = None
    has_audio: bool = False
    size_bytes: int = 0
    issues: list[str] = field(default_factory=list)

    def summary(self) -> dict:
        return {
            "path": os.path.basename(self.path),
            "duration_s": round(self.duration, 2) if self.duration else None,
            "resolution": f"{self.width}x{self.height}" if self.width else None,
            "fps": round(self.fps, 2) if self.fps else None,
            "has_audio": self.has_audio,
            "size_bytes": self.size_bytes,
            "issues": self.issues,
        }


def verify_output(path: str | Path, expected: dict | None = None,
                  tolerance: float = 0.35) -> Verification:
    """回读产物，和 Plan 的预期对比。偏差超阈值写进 issues，不静默通过。"""
    expected = expected or {}
    p = str(path)
    info = probe(p)
    v = Verification(path=p, duration=info.duration, width=info.width,
                     height=info.height, fps=info.fps, has_audio=info.has_audio)
    try:
        v.size_bytes = os.path.getsize(p)
    except OSError:
        pass
    if not os.path.isfile(p):
        v.issues.append("产物文件不存在")
        return v

    exp_d = expected.get("duration")
    if exp_d and info.duration is not None:
        # -fs 截断、变速、xfade 最容易让成片变短；用相对偏差而不是绝对值
        if abs(info.duration - float(exp_d)) > max(tolerance, float(exp_d) * 0.12):
            v.issues.append(
                f"时长偏差：期望 {float(exp_d):.2f}s，实测 {info.duration:.2f}s")
    if expected.get("width") and info.width and info.width != int(expected["width"]):
        v.issues.append(f"宽度不符：期望 {expected['width']}，实测 {info.width}")
    if expected.get("height") and info.height and info.height != int(expected["height"]):
        v.issues.append(f"高度不符：期望 {expected['height']}，实测 {info.height}")
    if expected.get("fps") and info.fps and abs(info.fps - float(expected["fps"])) > 1.0:
        v.issues.append(f"帧率偏差：期望 {expected['fps']}，实测 {info.fps:.2f}")
    if expected.get("has_audio") is True and not info.has_audio:
        v.issues.append("预期有音轨，实测没有")
    if expected.get("has_audio") is False and info.has_audio:
        v.issues.append("预期静音，实测仍有音轨")
    return v


def parse_silence_intervals(stderr_text: str,
                            total_duration: float | None = None) -> list[tuple[float, float]]:
    """解析 FFmpeg silencedetect stderr 输出，返回静音区间 [(start, end), ...]。"""
    import re
    starts = [float(m.group(1)) for m in re.finditer(r"silence_start:\s*([0-9.]+)", stderr_text)]
    ends = [float(m.group(1)) for m in re.finditer(r"silence_end:\s*([0-9.]+)", stderr_text)]
    intervals: list[tuple[float, float]] = []
    for i, s in enumerate(starts):
        if i < len(ends):
            e = ends[i]
            if e > s:
                intervals.append((s, e))
        elif total_duration is not None and total_duration > s:
            intervals.append((s, total_duration))
    return intervals


def detect_silence(path: str | Path, noise_db: float = -35.0,
                   min_duration: float = 0.5, timeout: int = 120) -> list[tuple[float, float]]:
    """调用 FFmpeg silencedetect 探测静音区间，零第三方依赖。"""
    p = str(path)
    if not os.path.isfile(p):
        return []
    info = probe(p)
    argv = [ffmpeg_bin(), "-hide_banner", "-i", p,
            "-af", f"silencedetect=noise={noise_db}dB:d={min_duration}",
            "-f", "null", "-"]
    try:
        r = subprocess.run(argv, shell=False, capture_output=True, text=True,
                           timeout=timeout, check=False)
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
        return []
    return parse_silence_intervals(r.stderr, info.duration)


def run_with_progress(argv: list[str], output_path: str = "",
                      timeout: int = 900, on_progress=None) -> RunResult:
    """使用 -progress pipe:1 执行 FFmpeg，并按行回调进度字典。"""
    if not argv or argv[0] != ffmpeg_bin():
        return RunResult(ok=False, argv=argv, error="拒绝执行非 FFmpeg 命令")
    cmd = list(argv)
    if "-progress" not in cmd:
        cmd[1:1] = ["-nostats", "-progress", "pipe:1"]
    try:
        proc = subprocess.Popen(
            cmd, shell=False, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
        )
    except FileNotFoundError:
        return RunResult(ok=False, argv=cmd, error=f"找不到 {ffmpeg_bin()}，请先安装 FFmpeg")
    except OSError as e:
        return RunResult(ok=False, argv=cmd, error=f"执行失败：{e}")

    progress: dict[str, str] = {}
    try:
        if proc.stdout:
            for line in proc.stdout:
                line = line.strip()
                if "=" in line:
                    k, v = line.split("=", 1)
                    progress[k] = v
                    if k == "progress" and on_progress is not None:
                        on_progress(dict(progress))
                        progress.clear()
        stderr = proc.stderr.read() if proc.stderr else ""
        rc = proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()
        return RunResult(ok=False, argv=cmd, error=f"执行超时（>{timeout}s）")

    tail = "\n".join(stderr.strip().splitlines()[-25:])
    ok = rc == 0 and (not output_path or os.path.exists(output_path))
    return RunResult(
        ok=ok, argv=cmd, output_path=output_path if ok else "",
        returncode=rc, stderr_tail=tail,
        error="" if ok else (f"FFmpeg 退出码 {rc}" if rc else "未生成产物文件"),
    )


def parse_black_intervals(stderr_text: str) -> list[tuple[float, float]]:
    """解析 FFmpeg blackdetect stderr 输出，返回黑屏区间 [(start, end), ...]。"""
    import re
    out: list[tuple[float, float]] = []
    for m in re.finditer(r"black_start:([0-9.]+)\s+black_end:([0-9.]+)", stderr_text):
        s, e = float(m.group(1)), float(m.group(2))
        if e > s:
            out.append((s, e))
    return out


def detect_black(path: str | Path, min_duration: float = 0.5,
                 pic_th: float = 0.98, timeout: int = 120) -> list[tuple[float, float]]:
    """调用 FFmpeg blackdetect 探测黑屏区间，零第三方依赖。"""
    p = str(path)
    if not os.path.isfile(p):
        return []
    argv = [ffmpeg_bin(), "-hide_banner", "-i", p,
            "-vf", f"blackdetect=d={min_duration}:pic_th={pic_th}",
            "-an", "-f", "null", "-"]
    try:
        r = subprocess.run(argv, shell=False, capture_output=True, text=True,
                           timeout=timeout, check=False)
    except (FileNotFoundError, subprocess.TimeoutExpired, OSError):
        return []
    return parse_black_intervals(r.stderr)


def extract_subtitles(src: str | Path, dst: str | Path,
                      stream_index: int = 0, timeout: int = 120) -> RunResult:
    """提取内嵌字幕轨到 .srt / .ass 文件。"""
    argv = [ffmpeg_bin(), "-hide_banner", "-y", "-i", str(src),
            "-map", f"0:s:{stream_index}", str(dst)]
    return _run_one(argv, str(dst), timeout)


def extract_speech_audio(src: str | Path, dst: str | Path,
                         sample_rate: int = 16000, channels: int = 1,
                         enhance: bool = False, timeout: int = 180) -> RunResult:
    """从视频抽取适合 ASR（如 FunASR / MNN / Whisper）的单声道 16kHz PCM S16LE WAV 语音音频。"""
    argv = [ffmpeg_bin(), "-hide_banner", "-y", "-i", str(src), "-vn"]
    if enhance:
        argv += ["-af", "highpass=f=80,afftdn=nf=-25"]
    argv += ["-ac", str(channels), "-ar", str(sample_rate), "-c:a", "pcm_s16le", str(dst)]
    return _run_one(argv, str(dst), timeout)


def diagnose_ffmpeg_error(stderr_text: str) -> str | None:
    """识别用户自装 FFmpeg 的常见命令行/缺失库报错，给出可操作的修复提示。"""
    low = (stderr_text or "").lower()
    if "unknown encoder" in low or ("encoder" in low and "not found" in low):
        return "当前 FFmpeg 缺少对应编码器（如 libx264/libx265/libvpx/libmp3lame）。请改用完整版 FFmpeg、使用带 --with-ffmpeg 的构建产物，或设置 FFMPEG_BIN。"
    if "no such filter" in low or ("filter" in low and "not found" in low):
        return "当前 FFmpeg 缺少对应滤镜（如 subtitles/drawtext/delogo/arnndn）。精简版通常未编入 libass/libfreetype，请改用完整版 FFmpeg 或设置 FFMPEG_BIN。"
    if "unrecognized option" in low or "option not found" in low:
        return "当前 FFmpeg 版本过旧或不支持该参数。请升级 FFmpeg 到较新版本，或改用随附的完整版二进制。"
    if "permission denied" in low:
        return "执行 FFmpeg 或写入产物时权限不足，请检查文件/目录权限或更换 --workspace 目录。"
    if "invalid data found" in low or "could not find codec parameters" in low:
        return "输入素材可能损坏，或当前 FFmpeg 无法解码该容器/编码格式。请用 ffprobe 检查输入文件。"
    return None




