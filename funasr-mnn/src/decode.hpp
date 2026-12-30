#pragma once

#include <string>
#include <vector>

bool load_tokens(const std::string& path, std::vector<std::string>& tokens, std::string& err);
std::string decode_paraformer(const float* logits, int time, int vocab, int token_num,
                              const std::vector<std::string>& tokens);
bool write_srt(const std::string& path, const std::string& text, double duration_sec, std::string& err);
