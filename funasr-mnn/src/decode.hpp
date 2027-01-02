#pragma once

#include <string>
#include <vector>

bool load_tokens(const std::string& path, std::vector<std::string>& tokens, std::string& err);
std::string decode_paraformer(const float* logits, int time, int vocab, int token_num,
                              const std::vector<std::string>& tokens);
struct VadSegment {
    double start_s = 0.0;
    double end_s = 0.0;
};

// 对 VAD 输出段前后扩 margin_sec 并合并间隔小于 max_gap_sec 的相邻段。
std::vector<VadSegment> merge_vad_segments(const std::vector<VadSegment>& segments,
                                           double total_duration_sec,
                                           double margin_sec = 0.12,
                                           double max_gap_sec = 0.30);

bool write_srt(const std::string& path, const std::string& text, double duration_sec, std::string& err);
