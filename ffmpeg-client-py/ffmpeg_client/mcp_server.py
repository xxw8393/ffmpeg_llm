"""零依赖 stdio MCP Server（JSON-RPC 2.0）。

用法：
    python -m ffmpeg_client.mcp_server --workspace ./ws
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

from .client import FFmpegClient
from .runner import detect_silence, probe
from .schema import capability_list, cloud_capability_list

TOOLS = [
    {
        "name": "ffmpeg_capabilities",
        "description": "返回本机与云端能力清单（机器可读 JSON）",
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "ffmpeg_probe",
        "description": "使用 ffprobe 探测媒体文件信息",
        "inputSchema": {
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"],
        },
    },
    {
        "name": "ffmpeg_chat",
        "description": "用自然语言生成并执行受控 FFmpeg 编辑计划",
        "inputSchema": {
            "type": "object",
            "properties": {
                "prompt": {"type": "string"},
                "dry_run": {"type": "boolean", "default": True},
            },
            "required": ["prompt"],
        },
    },
    {
        "name": "ffmpeg_pipeline",
        "description": "执行 JSON 多步 Pipeline（支持 $prev 与 $step_id 及缓存）",
        "inputSchema": {
            "type": "object",
            "properties": {
                "pipeline_json": {"type": "string"},
                "dry_run": {"type": "boolean", "default": True},
                "use_cache": {"type": "boolean", "default": False},
            },
            "required": ["pipeline_json"],
        },
    },
    {
        "name": "ffmpeg_detect_silence",
        "description": "使用 FFmpeg silencedetect 探测静音区间",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "noise_db": {"type": "number", "default": -35.0},
                "min_duration": {"type": "number", "default": 0.5},
            },
            "required": ["path"],
        },
    },
]


def _ok(msg_id: Any, result: Any) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "id": msg_id, "result": result}


def _err(msg_id: Any, code: int, message: str) -> dict[str, Any]:
    return {"jsonrpc": "2.0", "id": msg_id, "error": {"code": code, "message": message}}


def _tool_text(payload: Any, is_error: bool = False) -> dict[str, Any]:
    return {
        "content": [{"type": "text", "text": json.dumps(payload, ensure_ascii=False, indent=2)}],
        "isError": is_error,
    }


def handle_request(req: dict[str, Any], client: FFmpegClient) -> dict[str, Any] | None:
    method = req.get("method", "")
    msg_id = req.get("id")
    params = req.get("params") or {}

    if method == "notifications/initialized":
        return None
    if method == "initialize":
        return _ok(msg_id, {
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "ffmpeg-client-py", "version": "0.3.2"},
        })
    if method == "tools/list":
        return _ok(msg_id, {"tools": TOOLS})
    if method == "tools/call":
        name = params.get("name", "")
        args = params.get("arguments") or {}
        if name == "ffmpeg_capabilities":
            return _ok(msg_id, _tool_text({
                "local": capability_list(),
                "cloud": cloud_capability_list(),
            }))
        if name == "ffmpeg_probe":
            info = probe(Path(args.get("path", "")))
            return _ok(msg_id, _tool_text(info.summary()))
        if name == "ffmpeg_chat":
            res = client.chat(str(args.get("prompt", "")),
                              dry_run=bool(args.get("dry_run", True)))
            return _ok(msg_id, _tool_text({
                "ok": res.ok, "status": res.status, "backend": res.backend,
                "command": res.command, "outputs": res.outputs,
                "warnings": res.warnings, "error": res.error,
            }, is_error=not res.ok))
        if name == "ffmpeg_pipeline":
            res = client.run_pipeline_json(
                str(args.get("pipeline_json", "")),
                dry_run=bool(args.get("dry_run", True)),
            )
            return _ok(msg_id, _tool_text(res.to_dict(), is_error=not res.ok))
        if name == "ffmpeg_detect_silence":
            intervals = detect_silence(
                args.get("path", ""),
                noise_db=float(args.get("noise_db", -35.0)),
                min_duration=float(args.get("min_duration", 0.5)),
            )
            return _ok(msg_id, _tool_text({"intervals": intervals}))
        return _err(msg_id, -32601, f"未知工具：{name}")
    return _err(msg_id, -32601, f"未知方法：{method}")


def serve_stdio(workspace: str = "./workspace") -> None:
    client = FFmpegClient(workspace)
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError as e:
            sys.stdout.write(json.dumps(_err(None, -32700, f"JSON 解析错误：{e}"), ensure_ascii=False) + "\n")
            sys.stdout.flush()
            continue
        resp = handle_request(req, client)
        if resp is not None:
            sys.stdout.write(json.dumps(resp, ensure_ascii=False) + "\n")
            sys.stdout.flush()


def main() -> None:
    parser = argparse.ArgumentParser(description="FFmpeg Client 零依赖 stdio MCP Server")
    parser.add_argument("--workspace", default="./workspace")
    args = parser.parse_args()
    serve_stdio(args.workspace)


if __name__ == "__main__":
    main()
