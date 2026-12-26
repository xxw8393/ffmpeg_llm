#!/usr/bin/env python3
"""导出 FunASR 模型为 ONNX（独立子项目，仅在转换机上安装 funasr）。

用法示例：
    python scripts/export_funasr_onnx.py \
        --model iic/speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch \
        --out ./onnx \
        --quantize
"""
from __future__ import annotations

import argparse
from pathlib import Path


def main() -> int:
    ap = argparse.ArgumentParser(description="将 FunASR 模型导出为 ONNX")
    ap.add_argument(
        "--model",
        default="iic/speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch",
        help="ModelScope / HuggingFace FunASR 模型 ID 或本地路径",
    )
    ap.add_argument("--out", default="./onnx", help="ONNX 输出目录")
    ap.add_argument("--quantize", action="store_true", help="同时导出 INT8 动态量化 ONNX")
    args = ap.parse_args()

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
    except ImportError:
        pass

    print(f"Loading model: {args.model}")
    model = AutoModel(model=args.model)
    export_dir = model.export(type="onnx", quantize=args.quantize, output_dir=str(out_dir))
    print(f"Done. ONNX exported to: {export_dir or out_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
