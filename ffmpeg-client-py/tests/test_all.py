"""python -m unittest discover -s tests -v   （无需 pytest）"""
from __future__ import annotations

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from ffmpeg_client import (FFmpegClient, Plan, Source, Output, Overlay,  # noqa: E402
                           Keyframe, Segment, AudioTrack, TextOverlay,
                           EqSettings, HLSConfig, UnsupportedIntent,
                           capability_list, detect_intents, detect_unsupported)
from ffmpeg_client.schema import validate  # noqa: E402
from ffmpeg_client.compiler import (compile_plan, keyframe_expr, _atempo_chain,  # noqa: E402
                                    shift_subtitle, QUALITY_CRF, SOFT_SUB_CODEC,
                                    check_custom_filtergraph, FILTER_WHITELIST,
                                    CONTAINER_DEFAULTS, HW_ENCODER)
from ffmpeg_client.llm import RulePlanner, extract_json, _plan_changed  # noqa: E402
from ffmpeg_client.runner import (FFMPEG, ffmpeg_bin, keyframe_times, verify_output,  # noqa: E402
                                 probe, hw_encoder_usable, available_encoders)


class TestKeyframes(unittest.TestCase):
    def test_interpolation(self):
        kfs = [Keyframe(t=0, x=0, y=0), Keyframe(t=5, x=400, y=100),
               Keyframe(t=12, x=400, y=100)]
        e = keyframe_expr(kfs, "x", 0)
        self.assertIn("if(lt(t,", e)
        self.assertIn("(t-0)*(400-0)/5", e)
        self.assertIn("t,12", e)

    def test_single_and_empty(self):
        self.assertEqual(keyframe_expr([Keyframe(t=2, x=99)], "x", 0), "99")
        self.assertEqual(keyframe_expr([], "x", 7), "7")

    def test_duplicate_rejected(self):
        with self.assertRaises(ValueError):
            keyframe_expr([Keyframe(t=1, x=0), Keyframe(t=1, x=10)], "x", 0)


class TestSafety(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        (self.tmp / "a.mp3").write_bytes(b"fake")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_path_traversal_rejected(self):
        p = Plan(sources=[Source(path="../../etc/passwd", kind="audio")],
                 output=Output(path="out.mp4"))
        with self.assertRaises(ValueError):
            compile_plan(p, self.tmp)

    def test_shell_metachar_in_path_rejected(self):
        p = Plan(sources=[Source(path="a.mp3;rm -rf /", kind="audio")],
                 output=Output(path="out.mp4"))
        with self.assertRaises(ValueError):
            compile_plan(p, self.tmp)

    def test_expr_injection_rejected(self):
        from ffmpeg_client.compiler import _check_expr
        with self.assertRaises(ValueError):
            _check_expr("system('rm -rf /')")
        with self.assertRaises(ValueError):
            _check_expr("t);exec(1)")

    def test_argv_is_list_and_no_shell(self):
        p = Plan(sources=[Source(path="a.mp3", kind="audio"),
                          Source(kind="color", size="1280x720")],
                 main_video=1, main_audio=0,
                 output=Output(path="out.mp4", force_keyframes=[0, 5]))
        r = compile_plan(p, self.tmp)
        self.assertIsInstance(r.argv, list)
        self.assertEqual(r.argv[0], ffmpeg_bin())
        self.assertIn("-force_key_frames", r.argv)
        self.assertIn("0,5", r.argv)
        self.assertIn("-shortest", r.argv)
        for a in r.argv:
            self.assertNotIn("\n", a)

    def test_crf_range(self):
        p = Plan(sources=[Source(path="a.mp3", kind="audio")],
                 output=Output(path="out.mp4", crf=99))
        with self.assertRaises(ValueError):
            compile_plan(p, self.tmp)


class TestPlanner(unittest.TestCase):
    def test_rule_audio_to_video_with_keyframes(self):
        pl = RulePlanner()
        plan = pl.plan("把 a.mp3 做成 1080p 黑底视频，在第 5 秒和 12 秒打关键帧",
                       [{"path": "a.mp3"}])
        self.assertEqual(plan.output.force_keyframes, [0.0, 5.0, 12.0])
        self.assertEqual(plan.output.width, 1920)
        self.assertTrue(any(s.kind == "color" for s in plan.sources))

    def test_rule_visualize(self):
        plan = RulePlanner().plan("把 a.wav 生成动态频谱视频，竖屏",
                                  [{"path": "a.wav"}])
        self.assertTrue(plan.visualize.enabled)
        self.assertEqual(plan.visualize.mode, "spectrum")

    def test_extract_json_fenced(self):
        d = extract_json('好的\n```json\n{"sources": [], "output": {"path": "x.mp4"}}\n```\n结束')
        self.assertEqual(d["output"]["path"], "x.mp4")


@unittest.skipUnless(shutil.which(FFMPEG), "系统未安装 FFmpeg")
class TestEndToEnd(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                        "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
                        "-c:a", "libmp3lame", str(cls.tmp / "t.mp3")],
                       shell=False, check=True, capture_output=True)
        cls.client = FFmpegClient(cls.tmp, planner=RulePlanner())
        cls.client.add_media(cls.tmp / "t.mp3")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_audio_to_video_real(self):
        r = self.client.chat("把 t.mp3 做成 720p 黑底视频，在第 1 秒打关键帧")
        self.assertTrue(r.ok, msg=r.error + "\n" + r.stderr_tail)
        self.assertTrue(Path(r.output_path).is_file())
        self.assertIn("-force_key_frames", r.argv)

    def test_forced_keyframes_land(self):
        r = self.client.chat("把 t.mp3 做成 720p 黑底视频，在第 1 秒打关键帧")
        self.assertTrue(r.ok, msg=r.error)
        kfs = keyframe_times(r.output_path)
        self.assertTrue(any(abs(k - 1.0) < 0.25 for k in kfs), f"实测关键帧：{kfs}")

    def test_wav_export(self):
        plan = Plan(sources=[Source(path="t.mp3", kind="audio")],
                    output=Output(path="t.wav", format="wav", volume=0.5))
        r = self.client.execute(plan)
        self.assertTrue(r.ok, msg=r.error + "\n" + r.stderr_tail)


class TestNewCapabilities(unittest.TestCase):
    """方向①补进来的九类常见操作：编译层断言。"""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        for n in ("a.mp4", "b.mp4", "logo.png"):
            (self.tmp / n).write_bytes(b"fake")
        (self.tmp / "z.srt").write_text(
            "1\n00:00:01,000 --> 00:00:03,000\nHi\n", encoding="utf-8")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _p(self, **kw):
        return Plan(sources=[Source(path="a.mp4", kind="video")],
                    output=Output(path="o.mp4", **kw))

    def test_segments_same_source_multiple_cuts(self):
        p = Plan(sources=[Source(path="a.mp4", kind="video")],
                 segments=[Segment(0, 0, 3), Segment(0, 8, 4)],
                 output=Output(path="o.mp4", mute=True))
        r = compile_plan(p, self.tmp)
        fg = r.filtergraph
        self.assertIn("trim=start=0:duration=3", fg)
        self.assertIn("trim=start=8:duration=4", fg)
        self.assertIn("concat=n=2:v=1:a=0", fg)

    def test_speed_extends_past_atempo_limit(self):
        self.assertEqual(_atempo_chain(3), ["atempo=2", "atempo=1.5"])
        self.assertEqual(_atempo_chain(0.25), ["atempo=0.5", "atempo=0.5"])
        self.assertEqual(_atempo_chain(2), ["atempo=2"])

    def test_speed_in_filtergraph(self):
        r = compile_plan(self._p(speed=3, mute=True), self.tmp)
        self.assertIn("setpts=(PTS-STARTPTS)/3", r.filtergraph)
        slow = compile_plan(self._p(speed=0.25, mute=True), self.tmp)
        self.assertIn("/0.25", slow.filtergraph)

    def test_resize_modes(self):
        for mode, needle in (("fit", "force_original_aspect_ratio=decrease"),
                             ("fill", "force_original_aspect_ratio=increase"),
                             ("stretch", "scale=1280:720,setsar=1"),
                             ("none", "setsar=1")):
            r = compile_plan(self._p(width=1280, height=720, resize_mode=mode, mute=True),
                             self.tmp)
            self.assertIn(needle, r.filtergraph, mode)
        r = compile_plan(self._p(scale_percent=50, mute=True), self.tmp)
        self.assertIn("trunc(iw*0.5/2)*2", r.filtergraph)
        r = compile_plan(self._p(crop="640:360:0:0", mute=True), self.tmp)
        self.assertIn("crop=640:360:0:0", r.filtergraph)

    def test_watermark_position_and_opacity(self):
        p = Plan(sources=[Source(path="a.mp4", kind="video"),
                          Source(path="logo.png", kind="image")],
                 overlays=[Overlay(source=1, position="bottom-right",
                                   opacity=0.5, scale="160:-1")],
                 output=Output(path="o.mp4", mute=True))
        r = compile_plan(p, self.tmp)
        self.assertIn("colorchannelmixer=aa=0.5", r.filtergraph)
        self.assertIn("W-w-10", r.filtergraph)
        self.assertIn("H-h-10", r.filtergraph)

    def test_quality_presets_and_bitrate(self):
        self.assertEqual(QUALITY_CRF["high"], 18)
        r = compile_plan(self._p(quality="tiny", mute=True), self.tmp)
        self.assertIn("-crf", r.argv)
        self.assertIn("32", r.argv)
        r = compile_plan(self._p(video_bitrate="2M", tune="animation", mute=True), self.tmp)
        self.assertIn("-b:v", r.argv)
        self.assertIn("2M", r.argv)
        self.assertIn("-tune", r.argv)
        self.assertNotIn("-crf", r.argv)  # ABR 与 crf 互斥
        r = compile_plan(self._p(max_size_mb=5, mute=True), self.tmp)
        self.assertIn("-fs", r.argv)

    def test_subtitle_shift(self):
        dst = self.tmp / "shifted.srt"
        n = shift_subtitle(self.tmp / "z.srt", dst, 2.0)
        self.assertEqual(n, 1)
        self.assertIn("00:00:03,000 --> 00:00:05,000", dst.read_text())
        r = compile_plan(self._p(subtitles="z.srt", subtitle_offset=2, mute=True), self.tmp)
        self.assertIn("_subshift_2000.srt", r.filtergraph)
        self.assertTrue(any("字幕整体平移" in w for w in r.warnings))

    def test_soft_subtitle(self):
        r = compile_plan(self._p(subtitles="z.srt", subtitle_mode="soft", mute=True),
                         self.tmp)
        self.assertIn("1:s:0?", r.argv)
        self.assertIn("mov_text", r.argv)
        self.assertNotIn("-shortest", r.argv)  # 否则短字幕流会截短成片
        self.assertNotIn("subtitles=filename", r.filtergraph)

    def test_container_expansion(self):
        for fmt, codec in (("avi", "mpeg4"), ("webm", "libvpx-vp9"),
                           ("ts", "libx264")):
            r = compile_plan(Plan(sources=[Source(path="a.mp4", kind="video")],
                                  output=Output(path=f"o.{fmt}")), self.tmp)
            self.assertIn(codec, r.argv, fmt)
        r = compile_plan(Plan(sources=[Source(path="a.mp4", kind="audio")],
                              output=Output(path="o.mp3")), self.tmp)
        self.assertIn("libmp3lame", r.argv)
        self.assertEqual(SOFT_SUB_CODEC["webm"], "webvtt")

    def test_rule_planner_new_intents(self):
        media = [{"path": "a.mp4"}, {"path": "b.mp4"}, {"path": "logo.png"}]
        cases = [
            ("把 a.mp4 的 0~3 秒和 8~12 秒拼起来",
             lambda p: len(p.segments) == 2 and p.segments[1].start == 8),
            ("把 a.mp4 和 b.mp4 拼起来，中间加 0.5 秒淡入淡出",
             lambda p: len(p.segments) == 2 and p.transition == 0.5),
            ("快进 3 倍", lambda p: p.output.speed == 3),
            ("慢放 0.25 倍", lambda p: p.output.speed == 0.25),
            ("字幕 z.srt 延后 2 秒", lambda p: p.output.subtitle_offset == 2),
            ("字幕提前 1.5 秒，做成独立字幕轨",
             lambda p: p.output.subtitle_offset == -1.5
             and p.output.subtitle_mode == "soft" and not p.segments),
            ("右下角加水印，透明度 50%",
             lambda p: p.overlays[0].position == "bottom-right"
             and p.overlays[0].opacity == 0.5),
            ("缩到 720p 铺满不留黑边",
             lambda p: p.output.resize_mode == "fill" and p.output.width == 1280),
            ("高画质，压缩到 5MB",
             lambda p: p.output.quality == "high" and p.output.max_size_mb == 5),
            ("转成 avi，静音，只保留前 8 秒",
             lambda p: p.output.path.endswith(".avi") and p.output.duration == 8),
        ]
        for text, check in cases:
            with self.subTest(text=text):
                p = RulePlanner().plan(text, media)
                validate(p)
                self.assertTrue(check(p), text)


@unittest.skipUnless(shutil.which(FFMPEG), "系统未安装 FFmpeg")
class TestNewEndToEnd(unittest.TestCase):
    """九类操作里挑六个真跑，确认产物与时长都对。"""

    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        W = str(cls.tmp)
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                        "-f", "lavfi", "-i", "testsrc=s=320x240:r=25:d=4",
                        "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
                        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "28",
                        "-c:a", "aac", "-shortest", f"{W}/clip.mp4"],
                       shell=False, check=True, capture_output=True)
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                        "-f", "lavfi", "-i", "color=c=green:s=48x48",
                        "-frames:v", "1", f"{W}/logo.png"],
                       shell=False, check=True, capture_output=True)
        (cls.tmp / "sub.srt").write_text(
            "1\n00:00:01,000 --> 00:00:03,000\nHi\n", encoding="utf-8")
        cls.client = FFmpegClient(cls.tmp)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def _run(self, plan):
        r = self.client.execute(plan)
        self.assertTrue(r.ok, r.error + "\n" + r.stderr_tail[-800:])
        return r

    def test_cut_and_join(self):
        r = self._run(Plan(
            sources=[Source(path="clip.mp4", kind="video")],
            segments=[Segment(0, 0, 1), Segment(0, 2, 1)],
            output=Output(path="cut.mp4", preset="veryfast", mute=True)))
        self.assertTrue(Path(r.output_path).is_file())

    def test_fast_and_slow(self):
        self._run(Plan(sources=[Source(path="clip.mp4", kind="video")],
                       output=Output(path="fast.mp4", speed=3, preset="veryfast")))
        self._run(Plan(sources=[Source(path="clip.mp4", kind="video")],
                       output=Output(path="slow.mp4", speed=0.25, preset="veryfast")))

    def test_subtitle_burn_and_soft(self):
        self._run(Plan(sources=[Source(path="clip.mp4", kind="video")],
                       output=Output(path="burn.mp4", subtitles="sub.srt",
                                     subtitle_offset=2, mute=True, preset="veryfast")))
        r = self._run(Plan(sources=[Source(path="clip.mp4", kind="video")],
                           output=Output(path="soft.mp4", subtitles="sub.srt",
                                         subtitle_mode="soft", mute=True,
                                         preset="veryfast")))
        q = subprocess.run(["ffprobe", "-v", "error", "-show_entries",
                            "stream=codec_name", "-select_streams", "s",
                            "-of", "csv=p=0", r.output_path],
                           shell=False, capture_output=True, text=True)
        self.assertIn("mov_text", q.stdout)

    def test_watermark_and_fill(self):
        self._run(Plan(
            sources=[Source(path="clip.mp4", kind="video"),
                     Source(path="logo.png", kind="image")],
            overlays=[Overlay(source=1, position="bottom-right",
                              opacity=0.5, scale="48:-1")],
            output=Output(path="wm.mp4", width=640, height=360,
                          resize_mode="fill", mute=True, preset="veryfast")))

    def test_quality_and_format(self):
        self._run(Plan(sources=[Source(path="clip.mp4", kind="video")],
                       output=Output(path="small.mp4", quality="tiny",
                                     max_size_mb=0.5, mute=True, preset="veryfast")))
        self._run(Plan(sources=[Source(path="clip.mp4", kind="video")],
                       output=Output(path="out.avi", mute=True)))


class TestP0Honesty(unittest.TestCase):
    """「不会就说不会」：显式拒绝 + 零识别 + 机器可读能力清单。"""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        for n in ("clip.mp4", "bgm.mp3", "logo.png"):
            (self.tmp / n).write_bytes(b"fake")
        (self.tmp / "sub.srt").write_text(
            "1\n00:00:01,000 --> 00:00:03,000\nHi\n", encoding="utf-8")
        self.client = FFmpegClient(self.tmp, planner=RulePlanner())
        for n in ("clip.mp4", "bgm.mp3", "logo.png", "sub.srt"):
            self.client.add_media(self.tmp / n)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_unsupported_is_refused_not_faked(self):
        # v0.4：ASR / 超分已升级为「云端专属能力」（未配 provider 时走
        # cloud_unavailable），这里改用连云端也不做的 AI 补帧覆盖硬拒绝。
        for text in ("给视频做个实时推流到 RTMP", "用多机位时间线工程剪辑",
                     "给视频加贝塞尔缓动曲线", "给视频做个 AI 补帧"):
            with self.subTest(text=text):
                r = self.client.chat(text)
                self.assertEqual(r.status, "unsupported")
                self.assertFalse(r.ok)
                self.assertTrue(r.unsupported)
                self.assertFalse(r.outputs)

    def test_unsupported_validator(self):
        p = Plan(sources=[Source(path="clip.mp4", kind="video")],
                 unsupported=["实时推流"])
        with self.assertRaises(UnsupportedIntent):
            validate(p)

    def test_zero_recognition_is_flagged(self):
        r = self.client.chat("把 GOP 调成 30", dry_run=True)
        self.assertEqual(r.status, "unrecognized")
        self.assertFalse(r.ok)
        self.assertTrue(any("没识别到" in w for w in r.warnings))

    def test_real_intents_not_flagged(self):
        for text in ("画面旋转 90 度", "加个背景音乐 bgm.mp3",
                     "画面调亮一点", "倒放这个视频", "给视频降噪"):
            with self.subTest(text=text):
                r = self.client.chat(text, dry_run=True)
                self.assertEqual(r.status, "ok", text)
                self.assertTrue(r.recognized, text)

    def test_rotate_chinese_numerals_from_asr(self):
        cases = (
            ("画面旋转九十度", 90, "transpose=1"),
            ("画面旋转一百八十度", 180, "transpose=1,transpose=1"),
            ("画面旋转二百七十度", 270, "transpose=2"),
            ("画面旋转两百七十度", 270, "transpose=2"),
        )
        for text, deg, frag in cases:
            with self.subTest(text=text):
                r = self.client.chat(text, dry_run=True)
                self.assertEqual(r.status, "ok", text)
                self.assertIn("rotate", r.recognized, text)
                self.assertEqual(r.plan.output.rotate, deg, text)
                self.assertIn(frag, r.command, r.command)

    def test_capability_list_is_machine_readable(self):
        caps = capability_list()
        self.assertGreaterEqual(len(caps), 24)
        self.assertTrue(all({"name", "description", "hint"} <= set(c) for c in caps))
        self.assertIn("audio_mix", [c["name"] for c in caps])

    def test_detect_helpers(self):
        self.assertIn("实时推流", detect_unsupported("推流到 RTMP 服务器"))
        self.assertIn("rotate", detect_intents("画面旋转 90 度"))
        self.assertEqual(_plan_changed(Plan(sources=[Source(path="a.mp4")])), False)
        self.assertEqual(_plan_changed(Plan(
            sources=[Source(path="a.mp4")], output=Output(speed=2))), True)

    def test_notes_are_truthful(self):
        r = self.client.chat("把 clip.mp4 快进 2 倍", dry_run=True)
        self.assertNotIn("按自然语言规则生成的编辑计划", r.notes)


class TestP3CustomFilter(unittest.TestCase):
    """逃生口：白名单滤镜能用，注入一律拒绝。"""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        (self.tmp / "a.mp4").write_bytes(b"x")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_valid_chain(self):
        g = check_custom_filtergraph(
            "eq=brightness=0.1:contrast=1.2,unsharp=5:5:1.0", self.tmp)
        self.assertIn("eq=", g)
        self.assertIn("unsharp=", g)

    def test_rejected_names_and_structure(self):
        for bad in ("system=1", "eq=1;fade=in:0:1", "[v0]eq=1[v1]",
                    "eq=brightness=$(rm -rf /)", "eq=brightness=0.1`id`",
                    "movie=/etc/passwd"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                check_custom_filtergraph(bad, self.tmp)

    def test_file_reference_is_scoped(self):
        with self.assertRaises(ValueError):
            check_custom_filtergraph("lut3d=file=../../etc/passwd", self.tmp)

    def test_whitelist_nonempty(self):
        self.assertGreater(len(FILTER_WHITELIST), 60)
        for f in ("eq", "unsharp", "hqdn3d", "nlmeans", "chromakey", "gblur"):
            self.assertIn(f, FILTER_WHITELIST)


class TestV3Compile(unittest.TestCase):
    """本轮新增能力的编译层断言。"""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        for n in ("a.mp4", "bgm.mp3", "logo.png", "cover.jpg", "ch.txt"):
            (self.tmp / n).write_bytes(b"x")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def V(self, **kw):
        return Source(path="a.mp4", kind="video", **kw)

    def O(self, path, **kw):
        kw.setdefault("mute", True)
        kw.setdefault("preset", "veryfast")
        return Output(path=path, **kw)

    def test_audio_mix_and_loudnorm(self):
        p = Plan(sources=[self.V(), Source(path="bgm.mp3", kind="audio")],
                 audio_tracks=[AudioTrack(source=1, volume=0.25, fade_in=1)],
                 output=self.O("o.mp4", mute=False, loudnorm=-16))
        r = compile_plan(p, self.tmp)
        self.assertIn("amix=inputs=2", r.filtergraph)
        self.assertIn("loudnorm=I=-16", r.filtergraph)
        self.assertIn("aformat=sample_rates=48000", r.filtergraph)
        self.assertNotIn("[amixed],", r.filtergraph)   # 不能有空滤镜

    def test_rotate_flip(self):
        r = compile_plan(Plan(sources=[self.V()],
                              output=self.O("o.mp4", rotate=90, flip="h")), self.tmp)
        self.assertIn("transpose=1", r.filtergraph)
        self.assertIn("hflip", r.filtergraph)

    def test_auto_rotate_from_probe(self):
        info = {0: probe(self.tmp / "a.mp4")}
        info[0].rotation = 90
        r = compile_plan(Plan(sources=[self.V()], output=self.O("o.mp4")),
                         self.tmp, info)
        self.assertIn("transpose=2", r.filtergraph)
        self.assertTrue(any("自动转正" in w for w in r.warnings))

    def test_fade_eq_text_reverse(self):
        p = Plan(sources=[self.V()], segments=[Segment(0, 0, 3)],
                 output=self.O("o.mp4", fade_in=1, fade_out=1, reverse=True,
                               duration=3,
                               eq=EqSettings(brightness=0.08),
                               texts=[TextOverlay(text="Hello 世界")]))
        r = compile_plan(p, self.tmp)
        self.assertIn("fade=t=in:st=0:d=1", r.filtergraph)
        self.assertIn("fade=t=out:st=2:d=1", r.filtergraph)
        self.assertIn("eq=brightness=0.08", r.filtergraph)
        self.assertIn("drawtext=textfile=", r.filtergraph)
        self.assertIn("reverse", r.filtergraph)
        self.assertTrue((self.tmp / "_text_0.txt").read_text() == "Hello 世界")

    def test_frame_at_and_image_sequence(self):
        r = compile_plan(Plan(sources=[self.V()],
                              output=Output(path="cover.png", frame_at=2)), self.tmp)
        self.assertIn("-ss", r.argv)
        self.assertIn("-frames:v", r.argv)
        r2 = compile_plan(Plan(sources=[self.V()],
                               output=Output(path="f_%04d.png", image_sequence=True,
                                             frame_step=1, mute=True)), self.tmp)
        self.assertTrue(r2.output_path.endswith("f_%04d.png"))  # 不重复追加模板
        self.assertIn("-f", r2.argv)
        self.assertIn("image2", r2.argv)

    def test_blur_background(self):
        r = compile_plan(Plan(sources=[self.V()],
                              output=self.O("o.mp4", width=1080, height=1920,
                                            resize_mode="blur")), self.tmp)
        self.assertIn("split=2", r.filtergraph)
        self.assertIn("gblur=sigma=20", r.filtergraph)

    def test_multi_output(self):
        p = Plan(sources=[self.V()], outputs=[
            self.O("h.mp4", width=1920, height=1080),
            self.O("l.mp4", width=1280, height=720)])
        r = compile_plan(p, self.tmp)
        self.assertEqual(len(r.output_paths), 2)
        self.assertIn("split=2", r.filtergraph)
        self.assertIn("scale=1280:720,setsar=1", r.filtergraph)
        self.assertEqual(len(r.commands), 1)  # 一条命令两个输出

    def test_multi_output_rejects_audio_container(self):
        p = Plan(sources=[self.V()], outputs=[
            self.O("a.mp4"), self.O("b.mp3")])
        with self.assertRaises(ValueError):
            compile_plan(p, self.tmp)

    def test_hls(self):
        r = compile_plan(Plan(sources=[self.V()],
                              output=self.O("i.m3u8", hls=HLSConfig(enabled=True,
                                                                     time=4))), self.tmp)
        self.assertIn("-f", r.argv)
        self.assertIn("hls", r.argv)
        self.assertIn("-hls_time", r.argv)
        self.assertIn("-sc_threshold", r.argv)

    def test_two_pass(self):
        r = compile_plan(Plan(sources=[self.V()],
                              output=self.O("o.mp4", two_pass=True)), self.tmp)
        self.assertEqual(len(r.commands), 2)
        self.assertIn("-pass", r.commands[0])
        self.assertIn("1", r.commands[0])
        self.assertIn("2", r.commands[1])
        self.assertIn("-b:v", r.commands[1])
        self.assertNotIn("-crf", r.commands[1])

    def test_two_pass_rejects_multi_output(self):
        p = Plan(sources=[self.V()], outputs=[
            self.O("a.mp4", two_pass=True), self.O("b.mp4")])
        with self.assertRaises(ValueError):
            compile_plan(p, self.tmp)

    def test_hwaccel_falls_back_when_device_missing(self):
        r = compile_plan(Plan(sources=[self.V()],
                              output=self.O("o.mp4", hwaccel="nvenc")), self.tmp)
        self.assertTrue(any("回退软件编码" in w for w in r.warnings))
        self.assertNotIn("h264_nvenc", r.argv)

    def test_metadata_chapters_cover(self):
        r = compile_plan(Plan(sources=[self.V()],
                              output=self.O("o.mp4", metadata={"title": "Demo"},
                                            chapters="ch.txt", cover="cover.jpg")),
                         self.tmp)
        self.assertIn("-metadata", r.argv)
        self.assertIn("title=Demo", r.argv)
        self.assertIn("-map_chapters", r.argv)
        self.assertIn("attached_pic", r.argv)

    def test_custom_filtergraph_in_plan(self):
        p = Plan(sources=[self.V()],
                 custom_filtergraph="eq=brightness=0.1,unsharp=5:5:0.5",
                 output=self.O("o.mp4"))
        r = compile_plan(p, self.tmp)
        self.assertIn("unsharp=5:5:0.5", r.filtergraph)

    def test_verify_output_detects_drift(self):
        v = verify_output("/nonexistent/x.mp4", {"duration": 5})
        self.assertTrue(any("不存在" in i for i in v.issues))

    def test_probe_extras_present(self):
        self.assertTrue(hasattr(probe(self.tmp / "a.mp4"), "rotation"))
        self.assertTrue(hasattr(probe(self.tmp / "a.mp4"), "subtitle_langs"))
        self.assertTrue(hasattr(probe(self.tmp / "a.mp4"), "is_hdr"))
        self.assertIsInstance(available_encoders(), frozenset)

    def test_container_and_hw_maps(self):
        self.assertEqual(len(CONTAINER_DEFAULTS), 19)
        self.assertIn("m3u8", CONTAINER_DEFAULTS)
        self.assertIn("png", CONTAINER_DEFAULTS)
        self.assertEqual(HW_ENCODER["nvenc"], "h264_nvenc")


@unittest.skipUnless(shutil.which(FFMPEG), "系统未安装 FFmpeg")
class TestV3EndToEnd(unittest.TestCase):
    """挑十个新增能力真跑，确认产物确实落盘且结构正确。"""

    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(dir=ROOT))
        W = str(cls.tmp)
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                        "-f", "lavfi", "-i", "testsrc=s=320x240:r=25:d=3",
                        "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
                        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "28",
                        "-c:a", "aac", "-shortest", f"{W}/clip.mp4"],
                       shell=False, check=True, capture_output=True)
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                        "-f", "lavfi", "-i", "sine=frequency=220:duration=3",
                        "-c:a", "libmp3lame", f"{W}/bgm.mp3"],
                       shell=False, check=True, capture_output=True)
        subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                        "-f", "lavfi", "-i", "color=c=green:s=48x48",
                        "-frames:v", "1", f"{W}/logo.png"],
                       shell=False, check=True, capture_output=True)
        r_rot = subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                                "-display_rotation:v:0", "90",
                                "-i", f"{W}/clip.mp4", "-c", "copy",
                                f"{W}/rotated.mp4"],
                               shell=False, capture_output=True)
        if r_rot.returncode != 0:
            subprocess.run([FFMPEG, "-hide_banner", "-loglevel", "error", "-y",
                            "-i", f"{W}/clip.mp4", "-c", "copy",
                            "-metadata:s:v:0", "rotate=90", f"{W}/rotated.mp4"],
                           shell=False, check=True, capture_output=True)
        cls.client = FFmpegClient(cls.tmp)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def _run(self, plan):
        r = self.client.execute(plan)
        self.assertTrue(r.ok, r.error + "\n" + r.stderr_tail[-700:])
        return r

    def V(self):
        return Source(path="clip.mp4", kind="video")

    def O(self, p, **kw):
        kw.setdefault("mute", True)
        kw.setdefault("preset", "veryfast")
        return Output(path=p, **kw)

    def test_audio_mix_loudnorm(self):
        r = self._run(Plan(
            sources=[self.V(), Source(path="bgm.mp3", kind="audio")],
            audio_tracks=[AudioTrack(source=1, volume=0.25,
                                     fade_in=0.5, fade_out=0.5)],
            output=self.O("mix.mp4", mute=False, loudnorm=-16)))
        self.assertTrue(probe(r.output_path).has_audio)

    def test_rotate_and_text(self):
        self._run(Plan(sources=[self.V()], output=self.O(
            "rot.mp4", rotate=90, width=240, height=320,
            texts=[TextOverlay(text="Hello 世界", fontsize=24)])))

    def test_fade_and_eq(self):
        self._run(Plan(sources=[self.V()], output=self.O(
            "fade.mp4", fade_in=0.5, fade_out=0.5,
            eq=EqSettings(brightness=0.08, contrast=1.1))))

    def test_reverse(self):
        self._run(Plan(sources=[self.V()], segments=[Segment(0, 0, 2)],
                       output=self.O("rev.mp4", reverse=True, duration=2)))

    def test_cover_frame(self):
        r = self._run(Plan(sources=[self.V()],
                           output=Output(path="cover.png", frame_at=1)))
        self.assertTrue(Path(r.output_path).is_file())

    def test_blur_background(self):
        self._run(Plan(sources=[self.V()],
                       output=self.O("blur.mp4", width=360, height=640,
                                     resize_mode="blur")))

    def test_multi_output(self):
        r = self._run(Plan(sources=[self.V()], outputs=[
            self.O("hi.mp4", width=640, height=360),
            self.O("lo.mp4", width=320, height=180)]))
        self.assertEqual(len(r.outputs), 2)
        self.assertEqual(probe(r.outputs[0]).width, 640)
        self.assertEqual(probe(r.outputs[1]).width, 320)

    def test_hls(self):
        r = self._run(Plan(sources=[self.V()],
                           output=self.O("index.m3u8",
                                         hls=HLSConfig(enabled=True, time=1))))
        self.assertTrue(Path(r.output_path).is_file())
        self.assertGreater(len(list(self.tmp.glob("index_*.ts"))), 0)

    def test_two_pass_and_hw_fallback(self):
        self._run(Plan(sources=[self.V()],
                       output=self.O("2p.mp4", two_pass=True)))
        self._run(Plan(sources=[self.V()],
                       output=self.O("hw.mp4", hwaccel="nvenc")))

    def test_custom_filter_and_auto_rotate(self):
        self._run(Plan(sources=[self.V()],
                       custom_filtergraph="hqdn3d,unsharp=5:5:0.5",
                       output=self.O("custom.mp4")))
        r = self._run(Plan(sources=[Source(path="rotated.mp4", kind="video")],
                           output=self.O("autorot.mp4")))
        self.assertTrue(any("自动转正" in w for w in r.warnings))

    def test_chat_validation_and_status(self):
        c = FFmpegClient(self.tmp, planner=RulePlanner())
        for n in ("clip.mp4", "bgm.mp3", "logo.png"):
            c.add_media(self.tmp / n)
        r = c.chat("把 clip.mp4 快进 2 倍")
        self.assertEqual(r.status, "ok")
        self.assertTrue(r.validation)
        self.assertEqual(r.validation[0]["issues"], [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
