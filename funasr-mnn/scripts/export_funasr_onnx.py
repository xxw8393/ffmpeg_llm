#!/usr/bin/env python3
"""导出 FunASR 模型为 ONNX（独立子项目，仅在转换机上安装 funasr）。

用法示例：
    python scripts/export_funasr_onnx.py \
        --model /path/to/local/paraformer \
        --out ./onnx \
        --quantize
"""
from __future__ import annotations

import argparse
import sys
import time
from pathlib import Path

DEFAULT_MODEL = "iic/speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1"
WEIGHT_NAMES = ("model.pt", "model.pb", "model.bin")


def default_cache_roots() -> list[Path]:
    home = Path.home()
    return [
        home / ".cache" / "modelscope" / "hub",
        home / ".cache" / "modelscope" / "hub" / "models",
        home / ".cache" / "modelscope" / "models",
    ]


def _weight_in_dir(directory: Path) -> Path | None:
    if not directory.is_dir():
        return None
    for name in WEIGHT_NAMES:
        candidate = directory / name
        if candidate.is_file() or candidate.is_symlink():
            return candidate
    return None


def local_weight_file(model: str, cache_roots: list[Path] | None = None) -> Path | None:
    """Return the weight file this export would open, or None if it is not local."""
    direct = Path(model).expanduser()
    if direct.is_file() or direct.is_symlink():
        return direct
    found = _weight_in_dir(direct)
    if found is not None:
        return found

    roots = default_cache_roots() if cache_roots is None else cache_roots
    rel = Path(model)
    dashed_names = (model.replace("/", "___"), model.replace("/", "--"))
    for root in roots:
        found = _weight_in_dir(root / rel)
        if found is not None:
            return found
        for dashed_name in dashed_names:
            dashed = root / dashed_name
            found = _weight_in_dir(dashed)
            if found is not None:
                return found
            snapshots = dashed / "snapshots"
            if snapshots.is_dir():
                for snap in sorted(snapshots.iterdir()):
                    found = _weight_in_dir(snap)
                    if found is not None:
                        return found
    return None


def resolve_export_model(
    model: str,
    allow_download: bool = False,
    cache_roots: list[Path] | None = None,
) -> str:
    weight = local_weight_file(model, cache_roots=cache_roots)
    if weight is not None:
        if weight.is_file() or weight.is_symlink():
            parent = weight.parent
            # Local snapshot / directory: load from disk, never from the hub id.
            if Path(model).expanduser().exists():
                return str(Path(model).expanduser().resolve())
            return str(parent.resolve())
    if allow_download:
        return model
    expected = Path(model).expanduser()
    if expected.exists():
        missing = expected / "model.pt" if expected.is_dir() else expected
    else:
        missing = (default_cache_roots()[0] / model / "model.pt")
    raise FileNotFoundError(
        f"本地 FunASR 权重不存在: {missing}。"
        " 未传入 --allow-download 时不会从网络下载。"
    )


def _modelscope_fetch(model: str) -> str:
    from modelscope.hub.snapshot_download import snapshot_download

    return snapshot_download(model, revision="master")


def download_model_dir(model: str, fetch=_modelscope_fetch, attempts: int = 5, delay: float = 15.0) -> str:
    """Download a hub model ourselves and return its local directory.

    FunASR swallows download errors and then reports a misleading
    "model ... is not registered". ModelScope keeps partial files, so each
    retry resumes instead of starting over.
    """
    last: Exception | None = None
    for attempt in range(1, attempts + 1):
        try:
            model_dir = Path(fetch(model)).resolve()
            weight = _weight_in_dir(model_dir)
            if weight is None or weight.stat().st_size == 0:
                raise FileNotFoundError(f"{model_dir} 缺少 model.pt")
            if not (model_dir / "config.yaml").is_file():
                raise FileNotFoundError(f"{model_dir} 缺少 config.yaml")
            return str(model_dir)
        except Exception as exc:  # ModelScope raises its own error types
            last = exc
            print(f"下载 {model} 失败（第 {attempt}/{attempts} 次）：{exc}", file=sys.stderr, flush=True)
            if attempt < attempts:
                time.sleep(delay * attempt)
    raise RuntimeError(f"从 ModelScope 下载 {model} 失败，已尝试 {attempts} 次：{last}") from last


def main() -> int:
    ap = argparse.ArgumentParser(description="将 FunASR 模型导出为 ONNX")
    ap.add_argument(
        "--model",
        default=DEFAULT_MODEL,
        help="本地模型目录，或 ModelScope / HuggingFace FunASR 模型 ID",
    )
    ap.add_argument("--out", default="./onnx", help="ONNX 输出目录")
    ap.add_argument("--quantize", action="store_true", help="同时导出 INT8 动态量化 ONNX")
    ap.add_argument(
        "--allow-download",
        action="store_true",
        help="本地没有权重时允许 FunASR / ModelScope 下载（默认关闭）",
    )
    args = ap.parse_args()

    try:
        model_ref = resolve_export_model(args.model, allow_download=args.allow_download)
    except FileNotFoundError as exc:
        print(f"错误：{exc}")
        weight = local_weight_file(args.model)
        target = Path(args.model).expanduser()
        probe = target / "model.pt" if target.is_dir() else (
            target if target.suffix else default_cache_roots()[0] / args.model / "model.pt"
        )
        print(f"  目标文件: {probe}")
        print(f"  st_size: {probe.stat().st_size if probe.exists() else 'MISSING'}")
        print("  total_size: unknown（文件不存在，无法对照）")
        print("  是否够用: 否")
        return 1

    out_dir = Path(args.out).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    try:
        from funasr import AutoModel
    except ImportError:
        print("错误：未安装 funasr。请先在独立环境中执行：")
        print("  pip install funasr modelscope torch onnx")
        return 1

    import os
    os.environ.setdefault("TORCH_FORCE_NO_WEIGHTS_ONLY_LOAD", "1")
    try:
        import torch
        _orig_load = torch.load

        def _compat_load(*a, **kw):
            kw.setdefault("weights_only", False)
            return _orig_load(*a, **kw)

        torch.load = _compat_load

        # Torch >= 2.9 defaults to the dynamo exporter, which cannot trace
        # Paraformer CIF's data-dependent `fire_idxs.sum() == 0` branch.
        _orig_onnx_export = torch.onnx.export

        def _compat_onnx_export(*a, **kw):
            kw.setdefault("dynamo", False)
            return _orig_onnx_export(*a, **kw)

        torch.onnx.export = _compat_onnx_export
    except ImportError:
        pass

    if not Path(model_ref).exists():
        print(f"Downloading model: {model_ref}", flush=True)
        try:
            model_ref = download_model_dir(model_ref)
        except RuntimeError as exc:
            print(f"错误：{exc}", file=sys.stderr)
            return 1

    print(f"Loading model: {model_ref}", flush=True)
    model = AutoModel(model=model_ref, disable_update=True)
    export_dir = model.export(type="onnx", quantize=args.quantize, output_dir=str(out_dir))
    print(f"Done. ONNX exported to: {export_dir or out_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
