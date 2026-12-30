//! 零依赖本地 ASR 子进程适配器（Rust 主力版）。
//!
//! 配合 `funasr-mnn`（极薄 C++ MNN 推理二进制）或任意遵守
//! 「输入 16kHz 单声道 WAV → 输出 `.srt`」契约的本地 CLI 使用，全程无 shell。

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::runner::extract_speech_audio;

/// 本地 ASR 子进程调用配置。
#[derive(Clone, Debug)]
pub struct LocalAsrConfig {
    /// 可执行文件路径或 PATH 中的命令名，例如 `"funasr-mnn"`。
    pub bin: String,
    /// 可选模型目录（传入 `--model <dir>`）。
    pub model_dir: Option<PathBuf>,
    /// 语种提示（`"auto"` / `"zh"` / `"en"` 等，可由 `resolve_asr_language` 得到）。
    pub language: String,
    /// 抽取语音时是否启用 `highpass + afftdn` 预降噪。
    pub enhance_audio: bool,
}

impl LocalAsrConfig {
    pub fn new(bin: impl Into<String>) -> Self {
        Self {
            bin: bin.into(),
            model_dir: None,
            language: "auto".into(),
            enhance_audio: true,
        }
    }

    pub fn with_model_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.model_dir = Some(dir.into());
        self
    }

    pub fn with_language(mut self, lang: impl Into<String>) -> Self {
        self.language = lang.into();
        self
    }

    /// 构造将调用的 CLI 参数列表（不经过 shell）。
    pub fn build_args(&self, wav: &Path, srt: &Path) -> Vec<String> {
        let mut args = vec![
            "--input".to_string(),
            wav.to_string_lossy().to_string(),
            "--output".to_string(),
            srt.to_string_lossy().to_string(),
        ];
        if let Some(dir) = &self.model_dir {
            args.push("--model".to_string());
            args.push(dir.to_string_lossy().to_string());
        }
        if !self.language.is_empty() && self.language != "auto" {
            args.push("--language".to_string());
            args.push(self.language.clone());
        }
        args
    }

    /// 调用本地 ASR 二进制，把 16kHz 单声道 WAV 转成 `.srt`。
    pub fn transcribe_wav(&self, wav: impl AsRef<Path>, out_srt: impl AsRef<Path>) -> Result<PathBuf, String> {
        let wav = wav.as_ref();
        let out_srt = out_srt.as_ref().to_path_buf();
        if !wav.is_file() {
            return Err(format!("找不到语音文件：{}", wav.display()));
        }
        if let Some(parent) = out_srt.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let args = self.build_args(wav, &out_srt);
        let output = Command::new(&self.bin)
            .args(&args)
            .output()
            .map_err(|e| format!("启动本地 ASR（{}）失败：{e}", self.bin))?;
        if !output.status.success() || !out_srt.is_file() {
            let tail = String::from_utf8_lossy(&output.stderr);
            let tail = tail.trim();
            return Err(format!(
                "本地 ASR 失败（退出码 {:?}）或未生成字幕文件{}",
                output.status.code(),
                if tail.is_empty() { String::new() } else { format!("：{tail}") }
            ));
        }
        Ok(out_srt)
    }

    /// 从视频抽取 16kHz 单声道 WAV，再调用本地 ASR 二进制产出 `.srt`。
    pub fn transcribe_video(&self, video: impl AsRef<Path>, out_srt: impl AsRef<Path>) -> Result<PathBuf, String> {
        let out_srt = out_srt.as_ref().to_path_buf();
        let wav = out_srt.with_extension("speech.wav");
        let ext = extract_speech_audio(video.as_ref(), &wav, 16000, 1, self.enhance_audio);
        if !ext.ok {
            return Err(format!("语音抽取失败：{}", ext.error));
        }
        self.transcribe_wav(&wav, &out_srt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_args_with_model_and_lang() {
        let cfg = LocalAsrConfig::new("funasr-mnn")
            .with_model_dir("./models")
            .with_language("zh");
        let args = cfg.build_args(Path::new("a.wav"), Path::new("a.srt"));
        assert_eq!(
            args,
            vec!["--input", "a.wav", "--output", "a.srt", "--model", "./models", "--language", "zh"]
        );
    }

    #[test]
    fn build_args_omits_auto_language() {
        let cfg = LocalAsrConfig::new("funasr-mnn");
        let args = cfg.build_args(Path::new("a.wav"), Path::new("a.srt"));
        assert_eq!(args, vec!["--input", "a.wav", "--output", "a.srt"]);
    }
}
