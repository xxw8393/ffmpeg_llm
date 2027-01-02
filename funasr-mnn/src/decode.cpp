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

static std::vector<std::string> split_sentences(const std::string& text, size_t max_bytes = 60) {
    std::vector<std::string> cues;
    std::string cur;
    auto flush = [&]() {
        while (!cur.empty() && (cur.front() == ' ' || cur.front() == '\t')) cur.erase(cur.begin());
        while (!cur.empty() && (cur.back() == ' ' || cur.back() == '\t')) cur.pop_back();
        if (!cur.empty()) {
            cues.push_back(cur);
            cur.clear();
        }
    };
    const char* delims[] = {"。", "！", "？", "；", "\n", ".", "!", "?", ";"};
    for (size_t i = 0; i < text.size();) {
        bool matched_delim = false;
        for (const char* d : delims) {
            std::string ds(d);
            if (text.compare(i, ds.size(), ds) == 0) {
                cur += ds;
                i += ds.size();
                flush();
                matched_delim = true;
                break;
            }
        }
        if (matched_delim) continue;
        unsigned char c = static_cast<unsigned char>(text[i]);
        size_t clen = 1;
        if ((c & 0xE0) == 0xC0) clen = 2;
        else if ((c & 0xF0) == 0xE0) clen = 3;
        else if ((c & 0xF8) == 0xF0) clen = 4;
        if (i + clen > text.size()) clen = text.size() - i;
        cur.append(text, i, clen);
        i += clen;
        if (cur.size() >= max_bytes) {
            flush();
        }
    }
    flush();
    if (cues.empty() && !text.empty()) cues.push_back(text);
    return cues;
}

bool write_srt(const std::string& path, const std::string& text, double duration_sec, std::string& err) {
    std::ofstream ofs(path);
    if (!ofs) {
        err = "无法写入 SRT: " + path;
        return false;
    }
    auto cues = split_sentences(text);
    if (cues.empty()) return true;
    size_t total_len = 0;
    for (const auto& s : cues) total_len += std::max<size_t>(1, s.size());
    double cur_t = 0.0;
    for (size_t i = 0; i < cues.size(); ++i) {
        double weight = static_cast<double>(std::max<size_t>(1, cues[i].size())) / static_cast<double>(total_len);
        double next_t = (i + 1 == cues.size()) ? duration_sec : std::min(duration_sec, cur_t + duration_sec * weight);
        ofs << (i + 1) << "\n"
            << format_ts(cur_t) << " --> " << format_ts(next_t) << "\n"
            << cues[i] << "\n";
        if (i + 1 < cues.size()) ofs << "\n";
        cur_t = next_t;
    }
    return true;
}

std::vector<VadSegment> merge_vad_segments(const std::vector<VadSegment>& segments,
                                           double total_duration_sec,
                                           double margin_sec,
                                           double max_gap_sec) {
    if (segments.empty()) return {};
    std::vector<VadSegment> padded;
    padded.reserve(segments.size());
    for (const auto& seg : segments) {
        if (seg.end_s <= seg.start_s) continue;
        double s = std::max(0.0, seg.start_s - margin_sec);
        double e = total_duration_sec > 0.0 ? std::min(total_duration_sec, seg.end_s + margin_sec)
                                            : (seg.end_s + margin_sec);
        if (e > s) padded.push_back({s, e});
    }
    if (padded.empty()) return {};
    std::sort(padded.begin(), padded.end(),
              [](const VadSegment& a, const VadSegment& b) { return a.start_s < b.start_s; });
    std::vector<VadSegment> merged;
    merged.push_back(padded[0]);
    for (size_t i = 1; i < padded.size(); ++i) {
        if (padded[i].start_s - merged.back().end_s <= max_gap_sec) {
            merged.back().end_s = std::max(merged.back().end_s, padded[i].end_s);
        } else {
            merged.push_back(padded[i]);
        }
    }
    return merged;
}
