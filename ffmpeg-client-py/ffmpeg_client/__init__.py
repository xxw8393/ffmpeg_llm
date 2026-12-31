"""FFmpeg Client：把自然语言变成可控的 FFmpeg 操作。"""
from .client import FFmpegClient, ChatResult, ExecuteResult, PipelineResult
from .schema import (Plan, Source, Output, Overlay, Keyframe, Visualize, Segment,
                     AudioTrack, TextOverlay, EqSettings, HLSConfig,
                     UnsupportedIntent, capability_list, CAPABILITIES,
                     detect_intents, detect_unsupported, detect_cloud_op,
                     detect_unsupported_routed, CLOUD_CAPABILITIES,
                     cloud_capability_list, BACKENDS, validate,
                     capture_cloud_context, merge_cloud_params)
from .compiler import (compile_plan, CompileResult, check_custom_filtergraph,
                       CONTAINER_DEFAULTS, QUALITY_CRF, FILTER_WHITELIST)
from .runner import (probe, keyframe_times, verify_output, MediaInfo,
                     Verification, available_encoders)
from .tasks import (CloudProvider, MockCloudProvider, TaskRunner, TaskRecord)
from .client import mock_cloud_client

__all__ = [
    "FFmpegClient", "ChatResult", "ExecuteResult", "PipelineResult",
    "Plan", "Source", "Output", "Overlay", "Keyframe", "Visualize", "Segment",
    "AudioTrack", "TextOverlay", "EqSettings", "HLSConfig",
    "UnsupportedIntent", "capability_list", "CAPABILITIES",
    "detect_intents", "detect_unsupported", "detect_cloud_op",
    "detect_unsupported_routed",
    "CLOUD_CAPABILITIES", "cloud_capability_list", "BACKENDS", "validate",
    "capture_cloud_context", "merge_cloud_params",
    "compile_plan", "CompileResult", "check_custom_filtergraph",
    "CONTAINER_DEFAULTS", "QUALITY_CRF", "FILTER_WHITELIST",
    "probe", "keyframe_times", "verify_output", "MediaInfo", "Verification",
    "available_encoders",
    "CloudProvider", "MockCloudProvider", "TaskRunner", "TaskRecord",
    "mock_cloud_client",
]
__version__ = "0.3.2"
