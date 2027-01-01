"""命令行：python -m ffmpeg_client.cli \"把音频做成黑底视频\" --media a.mp3 --dry-run"""
from __future__ import annotations

import argparse
import json
import sys

from .client import FFmpegClient
from .llm import OpenAIPlanner, RulePlanner
from .schema import capability_list


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="ffmpeg-client",
        description="用自然语言驱动 FFmpeg：剪辑、混音、字幕、关键帧、多输出、HLS、格式转换",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=(
            "常用功能示例：\n"
            "  基础剪辑/转正:     ffmpeg-client \"画面旋转 90 度，裁剪前 10 秒\" --media in.mp4 --dry-run\n"
            "  音频降噪/增强:     ffmpeg-client \"降噪并归一化到 -16 LUFS\" --media in.mp4 --dry-run\n"
            "  可选 arnndn 模型:  在 Plan JSON 的 output.denoise_model 指定工作区内 .rnnn 路径\n"
            "  隐私脱敏/去水印:   在 Plan JSON 的 output.blur_regions 配置 boxblur 或 delogo 区域\n"
            "  高质量 GIF 导出:   ffmpeg-client \"导出为 gif\" --media in.mp4 --dry-run\n"
            "  静默区间探测:      python -c \"from ffmpeg_client.runner import detect_silence; print(detect_silence('in.mp4'))\"\n"
            "  查看能力清单:      ffmpeg-client --capabilities --json\n"
            "  JSON Pipeline:     ffmpeg-client --pipeline flow.json --workspace ./ws --media in.mp4 --dry-run --json\n"
            "  语音口令:          ffmpeg-client --voice --media in.mp4 --workspace ./ws --dry-run\n"
            "  语音文件口令:      ffmpeg-client --voice-file cmd.wav --media in.mp4 --workspace ./ws --dry-run\n"
            "  具名引用/缓存:     步骤设 step_id，后续 sources[0].path 用 \"$step_id\"；API 传 use_cache=True\n"
            "  批量处理 (API):    client.run_batch(['a.mp4', 'b.mp4'], plan_template, dry_run=True)\n"
            "  字幕折行/VTT/ASS:  subtitle.{wrap_subtitle_text,to_vtt,to_ass}\n"
            "  跳剪/模板/EDL:     workflows.{compute_keep_segments_with_margin,render_output_template,export_edl}\n"
            "  环境体检:          ffmpeg-client --doctor --json\n"
            "  云端链路桩:        ffmpeg-client \"把这个视频超分增强到 1080p\" --media in.mp4 --cloud-provider mock --json\n"
            "  stdio MCP Server:  python -m ffmpeg_client.mcp_server --workspace ./ws\n\n"
            "本地模型示例（无需 API Key，任意 OpenAI-compatible 端点均可）：\n"
            "  macOS (oMLX):      ffmpeg-client \"裁剪前 10 秒\" --media in.mp4 --base-url http://127.0.0.1:8000/v1 --model <模型名>\n"
            "  Windows (Ollama):  ffmpeg-client \"裁剪前 10 秒\" --media in.mp4 --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b\n\n"
            "环境变量：FFMPEG_LLM_BASE_URL / FFMPEG_LLM_MODEL / FFMPEG_LLM_API_KEY（兼容 OPENAI_*）"
        ),
    )
    ap.add_argument("text", nargs="?", help="自然语言需求描述")
    ap.add_argument("--workspace", default="./workspace", help="工作区目录（素材与产物都放这里）")
    ap.add_argument("--media", action="append", default=[], help="登记素材文件，可重复")
    ap.add_argument("--dry-run", action="store_true", help="只打印命令不执行")
    ap.add_argument("--auto-heal", action="store_true", help="FFmpeg 执行失败时带错误日志自动重试 1 次")
    ap.add_argument("--llm", action="store_true", help="用真实 LLM（读 OPENAI_API_KEY / OPENAI_BASE_URL / OPENAI_MODEL）")
    ap.add_argument("--model", default=None, help="模型名")
    ap.add_argument("--base-url", default=None, help="OpenAI-compatible 端点")
    ap.add_argument("--api-key", default=None, help="API Key")
    ap.add_argument("--json", action="store_true", help="以 JSON 输出结果")
    ap.add_argument("--capabilities", action="store_true", help="打印当前支持的能力清单并退出")
    ap.add_argument("--doctor", action="store_true", help="一键体检（ffmpeg/ffprobe、编码器、滤镜、funasr-mnn）")
    ap.add_argument("--pipeline", default=None, help='按 JSON 多步流程执行（支持 { "steps": [...] } 或 [...]）')
    ap.add_argument("--voice", action="store_true", help="麦克风录一句口令（按回车结束），识别后执行")
    ap.add_argument("--voice-file", default=None, help="从音频文件识别口令后执行（无需麦克风）")
    ap.add_argument("--cloud-provider", choices=("none", "mock"), default="none",
                    help="云端后端：none=纯本地（默认），mock=本地链路桩（不联网）")
    ap.add_argument("--backend", choices=("local", "cloud", "auto"), default=None,
                    help="覆盖 Plan 的后端选择；local 会连带清掉 cloud_op")
    args = ap.parse_args(argv)

    from .config import apply_packaged_runtime
    apply_packaged_runtime(args.workspace)

    if args.doctor:
        from .doctor import run_doctor
        return run_doctor(as_json=args.json)

    if args.capabilities:
        from .schema import cloud_capability_list
        caps, cloud = capability_list(), cloud_capability_list()
        if args.json:
            print(json.dumps({"local": caps, "cloud": cloud},
                             ensure_ascii=False, indent=2))
        else:
            print(f"本机能力 {len(caps)} 类：")
            for c in caps:
                print(f"  {c['name']:<18} {c['description']}")
            print(f"\n云端专属能力 {len(cloud)} 类（需 backend=auto/cloud + provider）：")
            for c in cloud:
                print(f"  {c['name']:<20} {c['description']}")
            print("\n明确不支持：多轨时间线工程 / 实时推流 / 运动追踪 / 集群转码 / "
                  "曲线动画 / AI 补帧插帧")
        return 0

    if args.voice and args.voice_file:
        ap.error("--voice 与 --voice-file 只能用一个")
    if (args.voice or args.voice_file) and args.text:
        ap.error("语音口令不能同时给文字需求")
    if not args.text and not args.pipeline and not args.voice and not args.voice_file:
        ap.error("需要提供自然语言需求、--pipeline、--voice / --voice-file，或用 --capabilities 查看能力清单")

    planner = None
    if args.llm or args.api_key or args.model or args.base_url:
        planner = OpenAIPlanner(
            model=args.model or "gpt-4o-mini",
            api_key=args.api_key,
            base_url=args.base_url,
        )
    else:
        planner = RulePlanner()

    provider = None
    if args.cloud_provider == "mock":
        from .tasks import MockCloudProvider
        provider = MockCloudProvider(args.workspace, delay=0.3)
    client = FFmpegClient(args.workspace, planner=planner, cloud_provider=provider)
    for m in args.media:
        client.add_media(m)
    if args.pipeline:
        with open(args.pipeline, "r", encoding="utf-8") as f:
            pr = client.run_pipeline_json(f.read(), dry_run=args.dry_run)
        if args.json:
            print(json.dumps(pr.to_dict(), ensure_ascii=False, indent=2))
        else:
            print(pr.summary())
            for i, sr in enumerate(pr.step_results, 1):
                print(f"  [步骤 {i}] {sr.summary()}")
        return 0 if pr.ok else 1
    prompt = args.text
    voice_text = None
    if args.voice or args.voice_file:
        from .voice import capture_voice_prompt
        try:
            voice_text = capture_voice_prompt(args.workspace, args.voice_file)
        except Exception as e:
            print(str(e), file=sys.stderr)
            return 1
        prompt = voice_text
    result = client.chat(prompt, dry_run=args.dry_run,
                         backend_override=args.backend)
    if not result.ok and args.auto_heal and not args.dry_run and result.status == "error":
        rev = (
            f"上次 FFmpeg 执行失败，请修复参数后重新输出 Plan。\n"
            f"错误：{result.error}\n日志尾部：\n{result.stderr_tail}"
        )
        if not args.json:
            print("⚠ 触发 --auto-heal，正在根据报错日志自动重试 1 次…", file=sys.stderr)
        result = client.chat(prompt, dry_run=args.dry_run,
                             revision=rev, backend_override=args.backend)

    if args.json:
        payload = {
            "ok": result.ok, "status": result.status, "backend": result.backend,
            "task": result.task,
            "command": result.command, "commands": result.commands,
            "output_path": result.output_path, "outputs": result.outputs,
            "notes": result.notes, "warnings": result.warnings,
            "unsupported": result.unsupported, "recognized": result.recognized,
            "keyframes": result.keyframes, "validation": result.validation,
            "error": result.error,
            "plan": result.plan.to_dict() if result.plan else None,
        }
        if voice_text is not None:
            payload = {"voice_text": voice_text, **payload}
        print(json.dumps(payload, ensure_ascii=False, indent=2))
    else:
        if voice_text:
            print(f"口令：{voice_text}")
        print(result.summary())
        if result.commands:
            print("\n命令：")
            for i, c in enumerate(result.commands, 1):
                print(f"  [{i}] {c}")
        elif result.command:
            print("\n命令：\n" + result.command)
        if result.validation:
            print("\n产物校验：")
            for v in result.validation:
                print(f"  {v['path']}: {v.get('duration_s')}s "
                      f"{v.get('resolution') or ''} issues={v['issues']}")
        if result.stderr_tail and not result.ok:
            print("\nFFmpeg 日志尾部：\n" + result.stderr_tail)
    return 0 if result.ok else 1


if __name__ == "__main__":
    sys.exit(main())
