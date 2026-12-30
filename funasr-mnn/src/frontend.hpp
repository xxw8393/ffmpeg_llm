#pragma once

#include <string>
#include <vector>

struct WavData {
    int sample_rate = 0;
    int channels = 0;
    int bits_per_sample = 0;
    std::vector<float> samples;  // int16 values as float, matching FunASR * 32768
};

struct FeatureMatrix {
    int frames = 0;
    int dim = 0;
    std::vector<float> data;  // row-major [frames, dim]
};

bool load_wav(const std::string& path, WavData& wav, std::string& err);
bool load_cmvn(const std::string& path, std::vector<float>& means, std::vector<float>& vars, std::string& err);
bool extract_paraformer_features(const WavData& wav,
                                 const std::vector<float>& cmvn_means,
                                 const std::vector<float>& cmvn_vars,
                                 FeatureMatrix& feats,
                                 std::string& err);
