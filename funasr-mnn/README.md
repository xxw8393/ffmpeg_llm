# funasr-mnn — 本地 FunASR → MNN 量化推理二进制（独立子项目）

本目录与核心 `ffmpeg-client-rs` / `ffmpeg-client-py` **完全解耦**，不向主程序引入任何 ML 依赖。
编译出的 `funasr-mnn` 二进制遵守 `SubprocessAsrProvider` 的 CLI 契约：

```bash
funasr-mnn --input speech.wav --output out.srt --model ./models
```

## 完整流水线

```text
1. 导出 ONNX      python scripts/export_funasr_onnx.py --model iic/speech_paraformer-large_asr_nat-zh-cn-16k-common-vocab8404-pytorch --out ./onnx
2. 转换 MNN       bash scripts/convert_to_mnn.sh ./onnx ./models [--fp16 | --weight-quant-bits 8]
3. 编译二进制     cmake -S . -B build -DMNN_ROOT=/path/to/MNN && cmake --build build -j
4. 接入主程序     extract_speech_audio("in.mp4", "speech.wav", 16000, 1, true)
                  -> funasr-mnn --input speech.wav --output out.srt --model ./models
```

## 环境要求（仅本子项目需要）
- **导出阶段（Python）**：`pip install funasr modelscope torch onnx`
- **转换阶段**：MNN 源码编译出的 `MNNConvert`（或 `pip install MNN` 自带的 `mnnconvert`）。Linux / glibc 2.41+ 上若报 `cannot enable executable stack`，先跑 `python scripts/clear_mnn_execstack.py`（会清掉 `_tools*.so` 等 MNN 轮子里的可执行栈标记）。
- **编译阶段**：`cmake >= 3.16`、`g++` / `clang++` / MSVC（C++17）；传入 `-DMNN_ROOT=/path/to/MNN` 时启用真实 MNN 推理。

> 量化参考：Paraformer / SenseVoice INT8/FP16 量化后模型体积约 100~200MB，输入为 `extract_speech_audio` 导出的 **16kHz 单声道 PCM S16LE WAV**。
