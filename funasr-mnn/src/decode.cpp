#include "decode.hpp"

#include <algorithm>
#include <fstream>
#include <iomanip>
#include <iterator>
#include <sstream>

bool load_tokens(const std::string& path, std::vector<std::string>& tokens, std::string& err) {
    std::ifstream ifs(path);
    if (!ifs) {
        err = "无法读取 tokens.json: " + path;
        return false;
    }
    std::string text((std::istreambuf_iterator<char>(ifs)), std::istreambuf_iterator<char>());
    tokens.clear();
    for (size_t i = 0; i < text.size(); ++i) {
        if (text[i] != '"') continue;
        std::string tok;
        ++i;
        while (i < text.size() && text[i] != '"') {
            if (text[i] == '\\' && i + 1 < text.size()) {
                tok.push_back(text[i + 1]);
                i += 2;
                continue;
            }
            tok.push_back(text[i]);
            ++i;
        }
        tokens.push_back(tok);
    }
    if (tokens.empty()) {
        err = "tokens.json 为空";
        return false;
    }
    return true;
}

std::string decode_paraformer(const float* logits, int time, int vocab, int token_num,
                              const std::vector<std::string>& tokens) {
    const int limit = std::max(0, std::min(time, token_num > 0 ? token_num : time));
    std::string out;
    for (int t = 0; t < limit; ++t) {
        const float* row = logits + t * vocab;
        int best = 0;
        float best_v = row[0];
        for (int v = 1; v < vocab; ++v) {
            if (row[v] > best_v) {
                best_v = row[v];
                best = v;
            }
        }
        if (best <= 2) continue;  // blank / sos / eos
        if (best < 0 || best >= static_cast<int>(tokens.size())) continue;
        std::string tok = tokens[best];
        if (!tok.empty() && tok.front() == '<' && tok.back() == '>') continue;
        if (tok.size() >= 2 && tok.substr(tok.size() - 2) == "@@") tok.resize(tok.size() - 2);
        out += tok;
    }
    return out;
}

static std::string format_ts(double sec) {
    if (sec < 0) sec = 0;
    const int ms_total = static_cast<int>(sec * 1000.0 + 0.5);
    const int ms = ms_total % 1000;
    const int total_s = ms_total / 1000;
    const int s = total_s % 60;
    const int m = (total_s / 60) % 60;
    const int h = total_s / 3600;
    std::ostringstream oss;
    oss << std::setfill('0') << std::setw(2) << h << ':'
        << std::setw(2) << m << ':' << std::setw(2) << s << ','
        << std::setw(3) << ms;
    return oss.str();
}

bool write_srt(const std::string& path, const std::string& text, double duration_sec, std::string& err) {
    std::ofstream ofs(path);
    if (!ofs) {
        err = "无法写入 SRT: " + path;
        return false;
    }
    ofs << "1\n00:00:00,000 --> " << format_ts(duration_sec) << "\n" << text << "\n";
    return true;
}
