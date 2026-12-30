#include "frontend.hpp"

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <fstream>
#include <sstream>

namespace {

constexpr float kPi = 3.14159265358979323846f;
constexpr float kEps = 1.1920928955078125e-07f;

int next_power_of_two(int x) {
    int p = 1;
    while (p < x) p <<= 1;
    return p;
}

float mel_scale(float freq) {
    return 1127.0f * std::log(1.0f + freq / 700.0f);
}

void fft_radix2(std::vector<std::complex<float>>& a) {
    const int n = static_cast<int>(a.size());
    int j = 0;
    for (int i = 1; i < n; ++i) {
        int bit = n >> 1;
        for (; j & bit; bit >>= 1) j ^= bit;
        j ^= bit;
        if (i < j) std::swap(a[i], a[j]);
    }
    for (int len = 2; len <= n; len <<= 1) {
        const float ang = -2.0f * kPi / static_cast<float>(len);
        const std::complex<float> wlen(std::cos(ang), std::sin(ang));
        for (int i = 0; i < n; i += len) {
            std::complex<float> w(1.0f, 0.0f);
            for (int k = 0; k < len / 2; ++k) {
                auto u = a[i + k];
                auto v = a[i + k + len / 2] * w;
                a[i + k] = u + v;
                a[i + k + len / 2] = u - v;
                w *= wlen;
            }
        }
    }
}

std::vector<float> parse_kaldi_vector_after(const std::string& text, const std::string& marker) {
    auto pos = text.find(marker);
    if (pos == std::string::npos) return {};
    pos = text.find('[', pos);
    auto end = text.find(']', pos);
    if (pos == std::string::npos || end == std::string::npos) return {};
    std::istringstream iss(text.substr(pos + 1, end - pos - 1));
    std::vector<float> vals;
    float v = 0.f;
    while (iss >> v) vals.push_back(v);
    return vals;
}

}  // namespace

bool load_wav(const std::string& path, WavData& wav, std::string& err) {
    std::ifstream ifs(path, std::ios::binary);
    if (!ifs) {
        err = "无法读取 WAV: " + path;
        return false;
    }
    char riff[4], wave[4];
    uint32_t riff_size = 0;
    ifs.read(riff, 4);
    ifs.read(reinterpret_cast<char*>(&riff_size), 4);
    ifs.read(wave, 4);
    if (std::string(riff, 4) != "RIFF" || std::string(wave, 4) != "WAVE") {
        err = "不是有效 WAV: " + path;
        return false;
    }
    uint16_t audio_fmt = 0;
    std::vector<char> pcm;
    bool got_fmt = false, got_data = false;
    while (ifs && ifs.good()) {
        char id[4];
        uint32_t size = 0;
        if (!ifs.read(id, 4) || !ifs.read(reinterpret_cast<char*>(&size), 4)) break;
        std::string chunk(id, 4);
        if (chunk == "fmt ") {
            uint32_t byte_rate = 0;
            uint16_t block_align = 0;
            uint16_t channels = 0, bits = 0;
            uint32_t sample_rate = 0;
            ifs.read(reinterpret_cast<char*>(&audio_fmt), 2);
            ifs.read(reinterpret_cast<char*>(&channels), 2);
            ifs.read(reinterpret_cast<char*>(&sample_rate), 4);
            ifs.read(reinterpret_cast<char*>(&byte_rate), 4);
            ifs.read(reinterpret_cast<char*>(&block_align), 2);
            ifs.read(reinterpret_cast<char*>(&bits), 2);
            if (size > 16) ifs.seekg(size - 16, std::ios::cur);
            wav.channels = channels;
            wav.sample_rate = static_cast<int>(sample_rate);
            wav.bits_per_sample = bits;
            got_fmt = true;
        } else if (chunk == "data") {
            pcm.resize(size);
            ifs.read(pcm.data(), size);
            got_data = true;
            break;
        } else {
            ifs.seekg(size, std::ios::cur);
        }
        if (size & 1) ifs.seekg(1, std::ios::cur);
    }
    if (!got_fmt || !got_data) {
        err = "WAV 缺少 fmt/data: " + path;
        return false;
    }
    if (audio_fmt != 1 || wav.bits_per_sample != 16) {
        err = "仅支持 PCM S16LE WAV";
        return false;
    }
    const int ch = std::max(1, wav.channels);
    const size_t frames = pcm.size() / (2 * ch);
    wav.samples.resize(frames);
    const auto* s = reinterpret_cast<const int16_t*>(pcm.data());
    for (size_t i = 0; i < frames; ++i) {
        wav.samples[i] = static_cast<float>(s[i * ch]);  // already int16 scale
    }
    return true;
}

bool load_cmvn(const std::string& path, std::vector<float>& means, std::vector<float>& vars, std::string& err) {
    std::ifstream ifs(path);
    if (!ifs) {
        err = "无法读取 CMVN: " + path;
        return false;
    }
    std::ostringstream oss;
    oss << ifs.rdbuf();
    const std::string text = oss.str();
    means = parse_kaldi_vector_after(text, "<AddShift>");
    vars = parse_kaldi_vector_after(text, "<Rescale>");
    if (means.empty() || vars.empty() || means.size() != vars.size()) {
        err = "CMVN 格式无效: " + path;
        return false;
    }
    return true;
}

bool extract_paraformer_features(const WavData& wav,
                                 const std::vector<float>& cmvn_means,
                                 const std::vector<float>& cmvn_vars,
                                 FeatureMatrix& feats,
                                 std::string& err) {
    if (wav.sample_rate != 16000 || wav.channels != 1) {
        err = "需要 16kHz 单声道 WAV";
        return false;
    }
    const int n_mels = 80;
    const int lfr_m = 7;
    const int lfr_n = 6;
    const int window_size = 400;   // 25ms
    const int window_shift = 160;  // 10ms
    const int padded = next_power_of_two(window_size);  // 512
    const int n = static_cast<int>(wav.samples.size());
    if (n < window_size) {
        err = "音频过短，无法提取特征";
        return false;
    }
    const int num_frames = 1 + (n - window_size) / window_shift;

    std::vector<float> ham(window_size);
    for (int i = 0; i < window_size; ++i) {
        ham[i] = 0.54f - 0.46f * std::cos(2.0f * kPi * i / (window_size - 1));
    }

    const int fft_bins = padded / 2;  // mel uses first padded/2 bins, then pad one zero
    const float nyquist = 8000.0f;
    const float low_freq = 20.0f;
    const float high_freq = nyquist;
    const float fft_bin_width = 16000.0f / padded;
    const float mel_low = mel_scale(low_freq);
    const float mel_high = mel_scale(high_freq);
    const float mel_delta = (mel_high - mel_low) / (n_mels + 1);
    std::vector<float> mel_banks(n_mels * (fft_bins + 1), 0.f);
    for (int b = 0; b < n_mels; ++b) {
        const float left = mel_low + b * mel_delta;
        const float center = mel_low + (b + 1) * mel_delta;
        const float right = mel_low + (b + 2) * mel_delta;
        for (int k = 0; k < fft_bins; ++k) {
            const float mel = mel_scale(fft_bin_width * k);
            const float up = (mel - left) / (center - left);
            const float down = (right - mel) / (right - center);
            mel_banks[b * (fft_bins + 1) + k] = std::max(0.f, std::min(up, down));
        }
    }

    std::vector<float> fbank(num_frames * n_mels, 0.f);
    std::vector<std::complex<float>> fft_buf(padded);
    std::vector<float> power(fft_bins + 1);
    for (int f = 0; f < num_frames; ++f) {
        std::vector<float> frame(window_size);
        const int start = f * window_shift;
        for (int i = 0; i < window_size; ++i) frame[i] = wav.samples[start + i];
        float mean = 0.f;
        for (float v : frame) mean += v;
        mean /= window_size;
        for (float& v : frame) v -= mean;
        for (int i = window_size - 1; i > 0; --i) frame[i] -= 0.97f * frame[i - 1];
        frame[0] -= 0.97f * frame[0];
        for (int i = 0; i < padded; ++i) {
            const float s = (i < window_size) ? frame[i] * ham[i] : 0.f;
            fft_buf[i] = {s, 0.f};
        }
        fft_radix2(fft_buf);
        for (int k = 0; k <= fft_bins; ++k) {
            power[k] = std::norm(fft_buf[k]);  // |X|^2
        }
        for (int b = 0; b < n_mels; ++b) {
            float e = 0.f;
            for (int k = 0; k <= fft_bins; ++k) {
                e += power[k] * mel_banks[b * (fft_bins + 1) + k];
            }
            fbank[f * n_mels + b] = std::log(std::max(e, kEps));
        }
    }

    const int t_lfr = static_cast<int>(std::ceil(num_frames / static_cast<float>(lfr_n)));
    const int left_pad = (lfr_m - 1) / 2;
    std::vector<float> padded_fbank((num_frames + left_pad) * n_mels);
    for (int i = 0; i < left_pad; ++i) {
        std::copy(fbank.begin(), fbank.begin() + n_mels, padded_fbank.begin() + i * n_mels);
    }
    std::copy(fbank.begin(), fbank.end(), padded_fbank.begin() + left_pad * n_mels);
    int T = num_frames + left_pad;
    const int last_idx = (T - lfr_m) / lfr_n + 1;
    int num_padding = lfr_m - (T - last_idx * lfr_n);
    if (num_padding > 0) {
        num_padding = static_cast<int>((2 * lfr_m - 2 * T + (t_lfr - 1 + last_idx) * lfr_n) / 2.0 * (t_lfr - last_idx));
        const int old = T;
        T += num_padding;
        padded_fbank.resize(T * n_mels);
        for (int i = 0; i < num_padding; ++i) {
            std::copy(padded_fbank.begin() + (old - 1) * n_mels,
                      padded_fbank.begin() + old * n_mels,
                      padded_fbank.begin() + (old + i) * n_mels);
        }
    }

    feats.frames = t_lfr;
    feats.dim = n_mels * lfr_m;
    feats.data.assign(feats.frames * feats.dim, 0.f);
    for (int i = 0; i < t_lfr; ++i) {
        const int src = i * lfr_n;
        for (int m = 0; m < lfr_m; ++m) {
            std::copy(padded_fbank.begin() + (src + m) * n_mels,
                      padded_fbank.begin() + (src + m + 1) * n_mels,
                      feats.data.begin() + i * feats.dim + m * n_mels);
        }
    }

    if (static_cast<int>(cmvn_means.size()) < feats.dim || static_cast<int>(cmvn_vars.size()) < feats.dim) {
        err = "CMVN 维度不足";
        return false;
    }
    for (int t = 0; t < feats.frames; ++t) {
        for (int d = 0; d < feats.dim; ++d) {
            float& v = feats.data[t * feats.dim + d];
            v = (v + cmvn_means[d]) * cmvn_vars[d];
        }
    }
    return true;
}
