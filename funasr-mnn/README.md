# funasr-mnn — 本地 FunASR → MNN 量化推理二进制（独立子项目）

本目录与核心 `ffmpeg-client-rs` / `ffmpeg-client-py` **完全解耦**，不向主程序引入任何 ML 依赖。
编译出的 `funasr-mnn` 二进制遵守 `SubprocessAsrProvider` 的 CLI 契约：

```bash
funasr-mnn --input speech.wav --output out.srt --model ./models
```

## 完整流水线

```text
1. 导出 ONNX      python scripts/export_funasr_onnx.py --model /path/to/local/paraformer --out ./onnx
                  # 仅当明确允许下载时追加 --allow-download
2. 转换 MNN       bash scripts/convert_to_mnn.sh ./onnx ./models [--fp16 | --weight-quant-bits 8]
3. 编译二进制     cmake -S . -B build -DMNN_ROOT=/path/to/MNN && cmake --build build -j
                  # 本机可指向 photo_restore 的 MNN 头文件与 libMNN
4. 接入主程序     extract_speech_audio("in.mp4", "speech.wav", 16000, 1, true)
                  -> funasr-mnn --input speech.wav --output out.srt --model ./models
                  模型目录需同时放入 am.mvn 与 tokens.json。
5. 回归识别       python3 scripts/test_funasr_mnn_infer.py
                  # testdata/cmd.wav 应识别出含「画面旋转」的 SRT
```

## 环境要求（仅本子项目需要）
- **导出阶段（Python）**：`pip install funasr modelscope torch onnx`。默认只加载本地 `model.pt`，不会自动下载权重。
- **转换阶段**：MNN 源码编译出的 `MNNConvert`（或 `pip install MNN` 自带的 `mnnconvert`）。本机 PATH 没有转换器时，`scripts/convert_to_mnn.sh` 会使用同级目录 `photo_restore/backend/.venv/bin/mnnconvert`；也可用 `MNNCONVERT_BIN` 或 `PHOTO_RESTORE_ROOT` 指定。Linux / glibc 2.41+ 上若报 `cannot enable executable stack`，先跑 `python scripts/clear_mnn_execstack.py`（会清掉 `_tools*.so` 等 MNN 轮子里的可执行栈标记）。
- **编译阶段**：`cmake >= 3.16`、`g++` / `clang++` / MSVC（C++17）；传入 `-DMNN_ROOT=/path/to/MNN` 时启用真实 MNN 推理。本机也可用 `bash scripts/build_with_local_mnn.sh` 复用 `photo_restore` 的 MNN 头文件和 `libMNN.a`。
- **推理阶段**：转换后的 Paraformer 图含 subgraph，需用 MNN Express `Module` 加载；模型目录默认 `./models`，也可由 `--model` 指定。

> 默认模型是 Paraformer-small（`iic/speech_paraformer_asr_nat-zh-cn-16k-common-vocab8358-tensorflow1`）。输入为 `extract_speech_audio` 导出的 **16kHz 单声道 PCM S16LE WAV**。本机 INT8 `model.mnn` 约 69MB。
>
> GitHub Actions 会自己完成 FunASR → ONNX → MNN 转换，并把 `model.mnn` / `tokens.json` / `am.mvn` 存到备用 Release `asr-paraformer-small`。仓库只跟踪小文件，不把 69MB 的 `model.mnn` 放进 git。本机可用 `bash scripts/fetch_asr_models_backup.sh` 取回这份备用包。
