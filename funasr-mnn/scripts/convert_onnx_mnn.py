#!/usr/bin/env python3
"""ONNX → MNN。沿用 photo_restore 的 _tools.mnnconvert 调用方式。

用法:
  python scripts/convert_onnx_mnn.py model.onnx model.mnn [--fp16]
"""
from __future__ import annotations

import argparse
import sys


def convert(onnx_path: str, mnn_path: str, extra: list[str]) -> None:
    import _tools

    argv = [
        "mnnconvert",
        "-f",
        "ONNX",
        "--modelFile",
        onnx_path,
        "--MNNModel",
        mnn_path,
        "--bizCode",
        "funasr",
        *extra,
    ]
    _tools.mnnconvert(argv)


def main() -> int:
    ap = argparse.ArgumentParser(description="Convert one ONNX model to MNN")
    ap.add_argument("onnx")
    ap.add_argument("mnn")
    ap.add_argument("--fp16", action="store_true")
    ap.add_argument("--weight-quant-bits", type=int, default=None)
    args = ap.parse_args()

    extra: list[str] = []
    if args.fp16:
        extra.append("--fp16")
    if args.weight_quant_bits is not None:
        extra.extend(["--weightQuantBits", str(args.weight_quant_bits)])

    convert(args.onnx, args.mnn, extra)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
