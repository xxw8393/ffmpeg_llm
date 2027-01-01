//! FFmpeg Client（Rust）：把自然语言变成可控的 FFmpeg 操作。
//! 纯标准库、零 crate 依赖，与 ffmpeg-client-py 功能对等。
pub mod json;
pub mod schema;
pub mod runner;
pub mod compiler;
pub mod llm;
pub mod client;
pub mod tasks;
pub mod mcp;
pub mod subtitle;
pub mod workflows;
pub mod asr;
pub mod doctor;
pub mod config;
pub mod plan_diff;
pub mod voice;
pub mod session;

pub use client::{FFmpegClient, ChatResult, ExecuteResult, PipelineResult};
pub use compiler::{compile_plan, CompileResult, check_custom_filtergraph, check_expr,
                   keyframe_expr, shift_subtitle, resolve_entries, container_defaults,
                   FILTER_WHITELIST};
pub use json::{Json, parse, extract_object, jobj, jarr, jstr, jnum, jint,
               jbool, jnull, jopt_num, jopt_int, jopt_str, strings, nums};
pub use llm::{Planner, RulePlanner, OpenAIPlanner, planner_from_env};
pub use runner::{probe, keyframe_times, verify_output, MediaInfo, Verification,
                 Expected, available_encoders, hw_encoder_usable, pretty_argv,
                 ffmpeg_bin, ffprobe_bin, set_ffmpeg_bin, set_ffprobe_bin,
                 clear_bin_overrides,
                 parse_silence_intervals, detect_silence,
                 parse_black_intervals, detect_black, extract_subtitles,
                 extract_speech_audio};
pub use schema::*;
pub use tasks::{CloudProvider, MockCloudProvider, TaskRunner, TaskRecord,
                task_inputs, task_output, TASK_STATES};

pub const VERSION: &str = "0.3.3";
