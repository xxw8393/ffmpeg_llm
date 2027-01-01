import tempfile
import unittest
from pathlib import Path

from ffmpeg_client.client import FFmpegClient
from ffmpeg_client.compiler import compile_plan
from ffmpeg_client.mcp_server import handle_request
from ffmpeg_client.runner import parse_silence_intervals
from ffmpeg_client.schema import BlurRegion, Output, Plan, Source, validate


class ZeroDepEnhancementTests(unittest.TestCase):
    def test_blur_region_and_denoise_model_validation(self):
        p = Plan(
            sources=[Source(path="a.mp4")],
            output=Output(
                path="out.mp4",
                audio_denoise=True,
                voice_enhance=True,
                denoise_model="models/std.rnnn",
                blur_regions=[BlurRegion(x=10, y=20, w=100, h=50, mode="delogo")],
            ),
        )
        validate(p)
        p2 = Plan.from_dict(p.to_dict())
        self.assertEqual(len(p2.output.blur_regions), 1)
        self.assertEqual(p2.output.blur_regions[0].mode, "delogo")
        self.assertEqual(p2.output.denoise_model, "models/std.rnnn")

        bad = Plan(
            sources=[Source(path="a.mp4")],
            output=Output(path="out.mp4", denoise_model="../evil.rnnn"),
        )
        with self.assertRaises(ValueError):
            validate(bad)

    def test_compile_voice_enhance_and_arnndn_and_blur(self):
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            (ws / "in.mp4").write_bytes(b"")
            p = Plan(
                sources=[Source(path="in.mp4")],
                main_audio=0,
                output=Output(
                    path="out.mp4",
                    voice_enhance=True,
                    denoise_model="std.rnnn",
                    blur_regions=[
                        BlurRegion(x=0, y=0, w=80, h=40, mode="delogo", start=1.0, end=5.0),
                        BlurRegion(x=10, y=10, w=60, h=60, radius=15, mode="boxblur"),
                    ],
                ),
            )
            c = compile_plan(p, ws)
            cmd = " ".join(c.argv)
            self.assertIn("arnndn=m=", cmd)
            self.assertIn("highpass=f=80", cmd)
            self.assertIn("acompressor=", cmd)
            self.assertIn("delogo=x=0:y=0:w=80:h=40", cmd)
            self.assertIn("boxblur=luma_radius=15:luma_power=1", cmd)

    def test_compile_gif_palette(self):
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            (ws / "in.mp4").write_bytes(b"")
            p = Plan(
                sources=[Source(path="in.mp4")],
                output=Output(path="out.gif", format="gif", gif_palette=True),
            )
            c = compile_plan(p, ws)
            cmd = " ".join(c.argv)
            self.assertIn("palettegen=", cmd)
            self.assertIn("paletteuse=", cmd)

    def test_parse_silence_intervals(self):
        stderr = (
            "[silencedetect @ 0x1] silence_start: 1.25\n"
            "[silencedetect @ 0x1] silence_end: 3.50 | silence_duration: 2.25\n"
            "[silencedetect @ 0x1] silence_start: 8.0\n"
        )
        self.assertEqual(
            parse_silence_intervals(stderr, total_duration=10.0),
            [(1.25, 3.50), (8.0, 10.0)],
        )

    def test_pipeline_named_step_ref_dry_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            ws = Path(tmp)
            (ws / "in.mp4").write_bytes(b"")
            (ws / "clean.mp4").write_bytes(b"")
            client = FFmpegClient(tmp)
            s1 = Plan(
                step_id="clean",
                sources=[Source(path="in.mp4")],
                output=Output(path="clean.mp4", audio_denoise=True),
            )
            s2 = Plan(
                sources=[Source(path="$clean")],
                output=Output(path="final.mp4"),
            )
            res = client.run_pipeline([s1, s2], dry_run=True)
            self.assertTrue(res.ok, res.error)
            self.assertEqual(res.steps_completed, 2)

            s_bad = Plan(sources=[Source(path="$missing")], output=Output(path="x.mp4"))
            res_bad = client.run_pipeline([s1, s_bad], dry_run=True)
            self.assertFalse(res_bad.ok)
            self.assertIn("$missing", res_bad.error)

    def test_mcp_server_handlers(self):
        with tempfile.TemporaryDirectory() as tmp:
            client = FFmpegClient(tmp)
            init = handle_request({"jsonrpc": "2.0", "id": 1, "method": "initialize"}, client)
            self.assertEqual(init["result"]["serverInfo"]["name"], "ffmpeg-client-py")
            tools = handle_request({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}, client)
            names = [t["name"] for t in tools["result"]["tools"]]
            self.assertIn("ffmpeg_capabilities", names)
            self.assertIn("ffmpeg_detect_silence", names)
            call = handle_request({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "ffmpeg_capabilities", "arguments": {}},
            }, client)
            self.assertFalse(call["result"]["isError"])

    def test_parse_black_and_srt(self):
        from ffmpeg_client.runner import parse_black_intervals
        from ffmpeg_client.subtitle import format_srt, parse_srt

        stderr = "[blackdetect @ 0x1] black_start:0.0 black_end:1.5 black_duration:1.5\n"
        self.assertEqual(parse_black_intervals(stderr), [(0.0, 1.5)])

        sample = "1\n00:00:01,000 --> 00:00:03,500\nHello world\n\n2\n00:00:04,000 --> 00:00:06,000\nLine 2\n"
        cues = parse_srt(sample)
        self.assertEqual(len(cues), 2)
        self.assertEqual(cues[0].text, "Hello world")
        self.assertEqual(format_srt(cues), sample)

    def test_vision_parsers(self):
        from ffmpeg_client.vision import (
            encode_image_data_url,
            parse_blur_regions_json,
            parse_cover_selection_json,
            parse_scene_style_json,
            parse_visual_inspection_json,
        )

        with tempfile.TemporaryDirectory() as tmp:
            img = Path(tmp) / "a.jpg"
            img.write_bytes(b"\xff\xd8\xff")
            self.assertTrue(encode_image_data_url(img).startswith("data:image/jpeg;base64,"))

        regions = parse_blur_regions_json(
            '```json\n{"regions":[{"x":0.1,"y":0.2,"w":0.25,"h":0.1,"mode":"delogo"}]}\n```',
            1000, 500,
        )
        self.assertEqual(len(regions), 1)
        self.assertEqual((regions[0].x, regions[0].y, regions[0].w, regions[0].h, regions[0].mode),
                         (100, 100, 250, 50, "delogo"))

        cov = parse_cover_selection_json('{"index": 1, "title": "高光时刻", "reason": "清晰"}', [1.0, 3.0, 5.0])
        self.assertEqual(cov["timestamp"], 3.0)
        self.assertEqual(cov["title"], "高光时刻")

        insp = parse_visual_inspection_json('{"ok": false, "issues": ["字幕压脸"], "suggestions": ["上移字幕"]}')
        self.assertFalse(insp["ok"])
        self.assertEqual(insp["issues"], ["字幕压脸"])

        style = parse_scene_style_json('{"scene": "night", "eq_preset": "bright", "subtitle_position": "bottom-left", "fontsize": 36}')
        self.assertEqual(style["eq_preset"], "bright")
        self.assertEqual(style["fontsize"], 36)

    def test_subprocess_asr_provider(self):
        from ffmpeg_client.asr_provider import SubprocessAsrProvider

        with tempfile.TemporaryDirectory() as tmp:
            p = SubprocessAsrProvider(tmp, cmd_template=["nonexistent_asr_bin", "{wav}", "{srt}"])
            self.assertFalse(p.available())
            bad = p.submit("super_resolution", {}, ["in.mp4"], "out.mp4")
            self.assertEqual(bad.state, "failed")
            ok_sub = p.submit("asr_subtitles", {}, ["in.mp4"], "out.srt")
            self.assertEqual(ok_sub.state, "pending")

    def test_bilingual_srt_and_workflows(self):
        from ffmpeg_client.subtitle import format_bilingual_srt
        from ffmpeg_client.workflows import (
            apply_social_preset,
            build_ffmetadata_chapters,
            compute_trim_bounds,
            parse_keep_segments_json,
        )

        en = "1\n00:00:00,000 --> 00:00:02,000\nHello\n"
        zh = "1\n00:00:00,000 --> 00:00:02,000\n你好\n"
        bi = format_bilingual_srt(en, zh)
        self.assertIn("Hello\n你好", bi)

        p = Plan(sources=[Source(path="a.mp4")], output=Output(path="out.mp4"))
        apply_social_preset(p, "douyin")
        self.assertEqual((p.output.width, p.output.height, p.output.blur_background), (1080, 1920, True))

        s, e = compute_trim_bounds(30.0, black_intervals=[(0.0, 1.5)], silence_intervals=[(28.0, 30.0)])
        self.assertEqual((s, e), (1.5, 28.0))

        meta = build_ffmetadata_chapters([(0.0, 10.0, "开场"), (10.0, 30.0, "正文")], title="Demo")
        self.assertIn(";FFMETADATA1", meta)
        self.assertIn("START=10000", meta)
        self.assertIn("title=正文", meta)

        segs = parse_keep_segments_json('{"segments":[{"start":1.0,"end":5.0},{"start":8.0,"duration":4.0}]}')
        self.assertEqual(len(segs), 2)
        self.assertEqual((segs[0].start, segs[0].duration), (1.0, 4.0))
        self.assertEqual((segs[1].start, segs[1].duration), (8.0, 4.0))

    def test_parity_doctor_templates_edl_and_subtitles(self):
        from ffmpeg_client.doctor import doctor_report
        from ffmpeg_client.subtitle import parse_srt, to_ass, to_vtt, wrap_subtitle_text
        from ffmpeg_client.workflows import (
            compute_keep_segments_with_margin,
            export_edl,
            render_output_template,
            render_pipeline_template,
        )

        rep = doctor_report()
        self.assertIn("encoders", rep)
        self.assertIn("filters", rep)
        self.assertIn("funasr_mnn", rep)

        keeps = compute_keep_segments_with_margin(20.0, [(5.0, 10.0)], margin=0.1, min_segment=0.5)
        self.assertEqual(keeps, [(0.0, 5.1), (9.9, 20.0)])

        self.assertEqual(
            render_output_template("{stem}_{preset}_{height}p.{ext}",
                                   {"stem": "demo", "preset": "douyin", "height": "1920", "ext": "mp4"}),
            "demo_douyin_1920p.mp4",
        )
        self.assertEqual(render_pipeline_template('{"path":"{{input}}"}', {"input": "a.mp4"}), '{"path":"a.mp4"}')

        edl = export_edl([(0.0, 5.0), (10.0, 15.0)], title="Demo", fps=30)
        self.assertIn("TITLE: Demo", edl)
        self.assertIn("001  AX       V     C", edl)

        self.assertEqual(wrap_subtitle_text("一二三四五六七八", 4), "一二三四\n五六七八")
        cues = parse_srt("1\n00:00:00,000 --> 00:00:02,000\nHello\n")
        self.assertTrue(to_vtt(cues).startswith("WEBVTT\n"))
        self.assertIn("[Script Info]", to_ass(cues, title="Demo"))

    def test_plan_diff_detects_drift(self):
        from ffmpeg_client.plan_diff import diff_plan_and_breakdown

        plan = {
            "segments": [
                {"source": 0, "start": 0, "duration": 2.0},
                {"source": 0, "start": 2, "duration": 2.0},
                {"source": 0, "start": 4, "duration": 2.0},
            ]
        }
        good_bd = {"shots": [{"start": 0.0, "end": 2.0}, {"start": 2.0, "end": 4.0}, {"start": 4.0, "end": 6.0}]}
        rep_ok = diff_plan_and_breakdown(plan, good_bd, tol_s=0.25)
        self.assertTrue(rep_ok.ok)
        self.assertEqual(rep_ok.cut_diffs_s, [0.0, 0.0])

        drifted_bd = {"shots": [{"start": 0.0, "end": 2.4}, {"start": 2.4, "end": 4.0}, {"start": 4.0, "end": 6.0}]}
        rep_bad = diff_plan_and_breakdown(plan, drifted_bd, tol_s=0.25)
        self.assertFalse(rep_bad.ok)
        self.assertTrue(any("切点偏差" in s for s in rep_bad.issues))

        from ffmpeg_client.plan_diff import render_audit_markdown
        md = render_audit_markdown(plan, drifted_bd, tol_s=0.25)
        self.assertIn("## 1. 工程事实层（工具测得）", md)
        self.assertIn("## 2. 工程合理性判据", md)
        self.assertIn("## 3. 语义层诚实标注", md)


if __name__ == "__main__":
    unittest.main()
