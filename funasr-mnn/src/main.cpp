// funasr-mnn: 本地 FunASR Paraformer / MNN 推理二进制
// 用法: funasr-mnn --input speech.wav --output out.srt --model ./models
#include <algorithm>
#include <cstdint>
#include <iostream>
#include <memory>
#include <string>
#include <vector>

#include "decode.hpp"
#include "frontend.hpp"

#ifdef HAVE_MNN
#include <MNN/expr/Expr.hpp>
#include <MNN/expr/ExprCreator.hpp>
#include <MNN/expr/Module.hpp>
#include <MNN/expr/NeuralNetWorkOp.hpp>
#endif

static void print_usage() {
    std::cout << "funasr-mnn — 本地 FunASR / MNN 语音转 SRT 二进制\n\n"
              << "用法:\n"
              << "  funasr-mnn --input <speech.wav> --output <out.srt> [--model <dir>] [--language auto|zh|en]\n\n"
              << "说明:\n"
              << "  输入要求为 16kHz 单声道 PCM S16LE WAV（可由 ffmpeg-client extract_speech_audio 生成）。\n"
              << "  模型目录需包含 model.mnn、am.mvn、tokens.json。\n";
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

    WavData wav;
    std::string err;
    if (!load_wav(input, wav, err)) {
        std::cerr << "错误: " << err << "\n";
        return 1;
    }
    if (wav.sample_rate != 16000 || wav.channels != 1 || wav.bits_per_sample != 16) {
        std::cerr << "错误: 需要 16kHz 单声道 16-bit WAV，当前为 "
                  << wav.sample_rate << "Hz / " << wav.channels << "ch / "
                  << wav.bits_per_sample << "bit\n";
        return 1;
    }

#ifdef HAVE_MNN
    std::vector<float> means, vars, tokens_unused;
    std::vector<std::string> tokens;
    if (!load_cmvn(model_dir + "/am.mvn", means, vars, err) ||
        !load_tokens(model_dir + "/tokens.json", tokens, err)) {
        std::cerr << "错误: " << err << "\n";
        return 1;
    }
    FeatureMatrix feats;
    if (!extract_paraformer_features(wav, means, vars, feats, err)) {
        std::cerr << "错误: " << err << "\n";
        return 1;
    }

    const std::string model_path = model_dir + "/model.mnn";
    MNN::ScheduleConfig sched;
    sched.type = MNN_FORWARD_CPU;
    MNN::BackendConfig backend_cfg;
    // W8 权值量化搭配 Memory_Low (memory=2)：运行时按需反量化，避免加载阶段全部展开为 FP32
    backend_cfg.memory = MNN::BackendConfig::Memory_Low;
    sched.backendConfig = &backend_cfg;
    std::shared_ptr<MNN::Express::Executor::RuntimeManager> rtmgr(
        MNN::Express::Executor::RuntimeManager::createRuntimeManager(sched),
        MNN::Express::Executor::RuntimeManager::destroy);

    MNN::Express::Module::Config config;
    config.dynamic = true;
    config.shapeMutable = true;
    std::shared_ptr<MNN::Express::Module> module(
        MNN::Express::Module::load({"speech", "speech_lengths"}, {"logits", "token_num"},
                                   model_path.c_str(), rtmgr, &config),
        MNN::Express::Module::destroy);
    if (!module) {
        std::cerr << "错误: 无法加载 MNN 模型: " << model_path << "\n";
        return 1;
    }

    auto speech = MNN::Express::_Input({1, feats.frames, feats.dim}, MNN::Express::NCHW,
                                       halide_type_of<float>());
    auto* speech_ptr = speech->writeMap<float>();
    if (!speech_ptr) {
        std::cerr << "错误: 无法写入 speech 输入\n";
        return 1;
    }
    std::copy(feats.data.begin(), feats.data.end(), speech_ptr);

    auto lengths = MNN::Express::_Input({1}, MNN::Express::NCHW, halide_type_of<int32_t>());
    auto* len_ptr = lengths->writeMap<int32_t>();
    if (!len_ptr) {
        std::cerr << "错误: 无法写入 speech_lengths 输入\n";
        return 1;
    }
    len_ptr[0] = feats.frames;

    auto outputs = module->onForward({speech, lengths});
    if (outputs.size() < 2) {
        std::cerr << "错误: MNN 推理未返回 logits/token_num\n";
        return 1;
    }
    const auto* logits_info = outputs[0]->getInfo();
    const auto* len_info = outputs[1]->getInfo();
    const float* logits = outputs[0]->readMap<float>();
    if (!logits_info || !logits || logits_info->dim.size() < 3) {
        std::cerr << "错误: logits 输出无效\n";
        return 1;
    }
    int token_num = logits_info->dim[1];
    if (len_info) {
        if (len_info->type.code == halide_type_int) {
            const int* tn = outputs[1]->readMap<int>();
            if (tn) token_num = tn[0];
        } else if (len_info->type.code == halide_type_float) {
            const float* tn = outputs[1]->readMap<float>();
            if (tn) token_num = static_cast<int>(tn[0]);
        }
    }
    const int time = logits_info->dim[1];
    const int vocab = logits_info->dim[2];
    const std::string text = decode_paraformer(logits, time, vocab, token_num, tokens);
    if (text.empty()) {
        std::cerr << "错误: 识别结果为空\n";
        return 1;
    }
    const double duration = wav.samples.empty() ? 0.0 : wav.samples.size() / 16000.0;
    if (!write_srt(output, text, duration, err)) {
        std::cerr << "错误: " << err << "\n";
        return 1;
    }
    std::cout << text << "\n";
    return 0;
#else
    (void)language;
    std::cerr << "错误: 当前 funasr-mnn 二进制未链接 MNN 运行时（构建时未传入 -DMNN_ROOT）。\n"
              << "请先运行:\n"
              << "  1) python scripts/export_funasr_onnx.py --out ./onnx\n"
              << "  2) bash scripts/convert_to_mnn.sh ./onnx ./models\n"
              << "  3) cmake -S . -B build -DMNN_ROOT=/path/to/MNN && cmake --build build -j\n";
    return 1;
#endif
}
