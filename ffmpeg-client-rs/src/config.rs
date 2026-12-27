//! 持久化用户配置（`<workspace>/config.json`），零 crate 依赖。
//!
//! 支持通过本地模型输出部分 JSON patch 增量合并：一次配置持续生效，直到再次被修改。

use std::fs;
use std::path::{Path, PathBuf};

use crate::json::{jobj, jopt_num, jstr, Json};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserConfig {
    pub llm_base_url: String,
    pub llm_model: String,
    pub llm_api_key: String,
    pub asr_bin: String,
    pub asr_model_dir: String,
    pub asr_language: String,
    pub default_preset: String,
    pub default_loudnorm: Option<f64>,
    pub default_subtitle_font: String,
    pub ffmpeg_bin: String,
    pub ffprobe_bin: String,
    pub denoise_model: String,
}

impl UserConfig {
    pub fn config_path(workspace: impl AsRef<Path>) -> PathBuf {
        workspace.as_ref().join("config.json")
    }

    pub fn load(workspace: impl AsRef<Path>) -> Self {
        let p = Self::config_path(workspace);
        let Ok(text) = fs::read_to_string(&p) else {
            return Self::default();
        };
        let Ok(val) = crate::json::parse(&text) else {
            return Self::default();
        };
        let mut cfg = Self::default();
        let _ = cfg.apply_json(&val);
        cfg
    }

    pub fn save(&self, workspace: impl AsRef<Path>) -> Result<PathBuf, String> {
        let dir = workspace.as_ref();
        fs::create_dir_all(dir).map_err(|e| format!("创建工作区失败：{e}"))?;
        let p = Self::config_path(dir);
        fs::write(&p, self.to_json().pretty()).map_err(|e| format!("写入配置失败：{e}"))?;
        Ok(p)
    }

    pub fn apply_json(&mut self, val: &Json) -> Result<(), String> {
        let Json::Obj(obj) = val else {
            return Err("配置 patch 必须是 JSON 对象".into());
        };
        for (k, v) in obj {
            match k.as_str() {
                "llm_base_url" => if let Some(s) = v.as_str() { self.llm_base_url = s.to_string(); },
                "llm_model" => if let Some(s) = v.as_str() { self.llm_model = s.to_string(); },
                "llm_api_key" => if let Some(s) = v.as_str() { self.llm_api_key = s.to_string(); },
                "asr_bin" => if let Some(s) = v.as_str() { self.asr_bin = s.to_string(); },
                "asr_model_dir" => if let Some(s) = v.as_str() { self.asr_model_dir = s.to_string(); },
                "asr_language" => if let Some(s) = v.as_str() { self.asr_language = s.to_string(); },
                "default_preset" => if let Some(s) = v.as_str() { self.default_preset = s.to_string(); },
                "default_loudnorm" => self.default_loudnorm = v.as_f64(),
                "default_subtitle_font" => if let Some(s) = v.as_str() { self.default_subtitle_font = s.to_string(); },
                "ffmpeg_bin" => if let Some(s) = v.as_str() { self.ffmpeg_bin = s.to_string(); },
                "ffprobe_bin" => if let Some(s) = v.as_str() { self.ffprobe_bin = s.to_string(); },
                "denoise_model" => if let Some(s) = v.as_str() { self.denoise_model = s.to_string(); },
                _ => {}
            }
        }
        Ok(())
    }

    pub fn apply_patch_str(&mut self, patch_json: &str) -> Result<(), String> {
        let val = crate::json::parse(patch_json)?;
        self.apply_json(&val)
    }

    pub fn to_json(&self) -> Json {
        jobj(vec![
            ("llm_base_url", jstr(&self.llm_base_url)),
            ("llm_model", jstr(&self.llm_model)),
            ("llm_api_key", jstr(&self.llm_api_key)),
            ("asr_bin", jstr(&self.asr_bin)),
            ("asr_model_dir", jstr(&self.asr_model_dir)),
            ("asr_language", jstr(&self.asr_language)),
            ("default_preset", jstr(&self.default_preset)),
            ("default_loudnorm", jopt_num(self.default_loudnorm)),
            ("default_subtitle_font", jstr(&self.default_subtitle_font)),
            ("ffmpeg_bin", jstr(&self.ffmpeg_bin)),
            ("ffprobe_bin", jstr(&self.ffprobe_bin)),
            ("denoise_model", jstr(&self.denoise_model)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_preserves_previous_fields() {
        let mut cfg = UserConfig::default();
        cfg.apply_patch_str(r#"{"llm_model":"qwen2.5:7b","default_loudnorm":-16}"#).unwrap();
        cfg.apply_patch_str(r#"{"default_preset":"douyin"}"#).unwrap();
        assert_eq!(cfg.llm_model, "qwen2.5:7b");
        assert_eq!(cfg.default_loudnorm, Some(-16.0));
        assert_eq!(cfg.default_preset, "douyin");
    }
}
