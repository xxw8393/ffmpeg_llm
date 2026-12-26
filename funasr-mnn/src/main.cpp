// funasr-mnn: 独立 CLI 二进制骨架（对齐 ffmpeg-client 的 SubprocessAsrProvider 契约）
// 用法: funasr-mnn --input speech.wav --output out.srt --model ./models
#include <cstdint>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

#ifdef HAVE_MNN
#include <MNN/Interpreter.hpp>
#endif

struct WavHeader {
    uint32_t sample_rate = 0;
    uint16_t channels = 0;
    uint16_t bits_per_sample = 0;
    uint32_t data_bytes = 0;
};

static bool read_wav_header(const std::string& path, WavHeader& hdr) {
    std::ifstream ifs(path, std::ios::binary);
    if (!ifs) return false;
    char riff[4], wave[4];
    uint32_t riff_size = 0;
    ifs.read(riff, 4);
    ifs.read(reinterpret_cast<char*>(&riff_size), 4);
    ifs.read(wave, 4);
    if (std::string(riff, 4) != "RIFF" || std::string(wave, 4) != "WAVE") return false;

    while (ifs && ifs.good()) {
        char id[4];
        uint32_t size = 0;
        if (!ifs.read(id, 4) || !ifs.read(reinterpret_cast<char*>(&size), 4)) break;
        std::string chunk(id, 4);
        if (chunk == "fmt ") {
            uint16_t audio_fmt = 0;
            uint32_t byte_rate = 0;
            uint16_t block_align = 0;
            ifs.read(reinterpret_cast<char*>(&audio_fmt), 2);
            ifs.read(reinterpret_cast<char*>(&hdr.channels), 2);
            ifs.read(reinterpret_cast<char*>(&hdr.sample_rate), 4);
            ifs.read(reinterpret_cast<char*>(&byte_rate), 4);
            ifs.read(reinterpret_cast<char*>(&block_align), 2);
            ifs.read(reinterpret_cast<char*>(&hdr.bits_per_sample), 2);
            if (size > 16) ifs.seekg(size - 16, std::ios::cur);
        } else if (chunk == "data") {
            hdr.data_bytes = size;
            return true;
        } else {
            ifs.seekg(size, std::ios::cur);
        }
    }
    return false;
}

static void print_usage() {
    std::cout << "funasr-mnn — 本地 FunASR / MNN 语音转 SRT 二进制\n\n"
              << "用法:\n"
              << "  funasr-mnn --input <speech.wav> --output <out.srt> [--model <dir>] [--language auto|zh|en]\n\n"
              << "说明:\n"
              << "  输入要求为 16kHz 单声道 PCM S16LE WAV（可由 ffmpeg-client extract_speech_audio 生成）。\n"
              << "  编译时传入 -DMNN_ROOT=/path/to/MNN 即可链接真实 MNN 推理引擎。\n";
}

int main(int argc, char** argv) {
    std::string input, output, model_dir = "./models", language = "auto";
    for (int i = 1; i < argc; ++i) {
        std::string arg = argv[i];
        if (arg == "-h" || arg == "--help") {
            print_usage();
            return 0;
        } else if (arg == "--input" && i + 1 < argc) {
            input = argv[++i];
        } else if (arg == "--output" && i + 1 < argc) {
            output = argv[++i];
        } else if (arg == "--model" && i + 1 < argc) {
            model_dir = argv[++i];
        } else if (arg == "--language" && i + 1 < argc) {
            language = argv[++i];
        } else {
            std::cerr << "未知或缺少参数的选项: " << arg << "\n";
            return 2;
        }
    }

    if (input.empty() || output.empty()) {
        print_usage();
        return 2;
    }

    WavHeader hdr;
    if (!read_wav_header(input, hdr)) {
        std::cerr << "错误: 无法读取有效 WAV 文件: " << input << "\n";
        return 1;
    }
    if (hdr.sample_rate != 16000 || hdr.channels != 1 || hdr.bits_per_sample != 16) {
        std::cerr << "提示: 建议输入 16kHz 单声道 16-bit WAV，当前为 "
                  << hdr.sample_rate << "Hz / " << hdr.channels << "ch / "
                  << hdr.bits_per_sample << "bit\n";
    }

#ifdef HAVE_MNN
    std::string model_path = model_dir + "/model.mnn";
    auto* interpreter = MNN::Interpreter::createFromFile(model_path.c_str());
    if (!interpreter) {
        std::cerr << "错误: 无法加载 MNN 模型: " << model_path << "\n";
        return 1;
    }
    // 此处接入 fbank 特征提取、MNN Session 推理与 token/时间戳解码后写 SRT
    delete interpreter;
    std::cerr << "已加载 MNN 模型，请按导出模型输入/输出名补齐特征提取与解码逻辑。\n";
    return 1;
#else
    std::cerr << "错误: 当前 funasr-mnn 二进制未链接 MNN 运行时（构建时未传入 -DMNN_ROOT）。\n"
              << "请先运行:\n"
              << "  1) python scripts/export_funasr_onnx.py --out ./onnx\n"
              << "  2) bash scripts/convert_to_mnn.sh ./onnx ./models --weight-quant-bits 8\n"
              << "  3) cmake -S . -B build -DMNN_ROOT=/path/to/MNN && cmake --build build -j\n";
    return 1;
#endif
}
