"""v0.4 双模后端 + 异步任务层的集成测试（真跑本机 FFmpeg 链路桩）。"""
from __future__ import annotations

import subprocess
import tempfile
import unittest
from pathlib import Path

from ffmpeg_client import (FFmpegClient, Plan, Source, Output, MockCloudProvider,
                           TaskRunner, mock_cloud_client, detect_cloud_op,
                           detect_unsupported, detect_unsupported_routed,
                           cloud_capability_list, capability_list, validate,
                           capture_cloud_context, merge_cloud_params)
from ffmpeg_client.tasks import TaskRecord, task_output, task_inputs


def _make_clip(p: Path):
    subprocess.run(
        ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
         "-f", "lavfi", "-i", "testsrc=s=160x120:r=10:d=1",
         "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
         "-c:v", "libx264", "-preset", "ultrafast", "-crf", "35",
         "-c:a", "aac", "-shortest", str(p)],
        check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


class CloudSchemaTests(unittest.TestCase):
    def test_cloud_op_detection(self):
        self.assertEqual(detect_cloud_op("把这个视频超分到 1080p"), "super_resolution")
        self.assertEqual(detect_cloud_op("把视频里的硬字幕擦掉"), "erase_subtitle")
        self.assertEqual(detect_cloud_op("语音转字幕，生成 SRT"), "asr_subtitles")
        self.assertEqual(detect_cloud_op("人声和背景音分离"), "separate_voice")
        self.assertEqual(detect_cloud_op("做一段高光智剪"), "highlights")
        self.assertEqual(detect_cloud_op("把这张图抠图去背景"), "remove_background")
        self.assertIsNone(detect_cloud_op("画面旋转 90 度"))

    def test_routed_unsupported(self):
        # 云端能力把「本机做不了」的描述从硬拒绝里摘掉
        self.assertIn("AI 视频增强", detect_unsupported("超分到 1080p"))
        self.assertNotIn("AI 视频增强", detect_unsupported_routed("超分到 1080p", "super_resolution"))
        self.assertIn("语音识别生成字幕", detect_unsupported("自动语音识别生成字幕"))
        self.assertNotIn("语音识别生成字幕",
                         detect_unsupported_routed("自动语音识别生成字幕", "asr_subtitles"))
        # 连云端也不做的仍然硬拒绝
        self.assertIn("实时推流", detect_unsupported_routed("实时推流到 RTMP", None))
        self.assertIn("AI 视频增强", detect_unsupported_routed("给视频做个 AI 补帧", None))

    def test_cloud_capability_list(self):
        caps = cloud_capability_list()
        self.assertEqual(len(caps), 6)
        self.assertTrue(all({"name", "description", "hint", "output"} <= set(c) for c in caps))
        # 本地清单仍保持 25 类，云端是独立清单
        self.assertEqual(len(capability_list()), 25)

    def test_validate_backend_consistency(self):
        base = dict(sources=[Source(path="a.mp4", kind="video")])
        with self.assertRaises(Exception):
            validate(Plan(**base, backend="local", cloud_op="super_resolution"))
        with self.assertRaises(Exception):
            validate(Plan(**base, backend="cloud"))
        with self.assertRaises(Exception):
            validate(Plan(**base, backend="cloud", cloud_op="not_an_op"))
        with self.assertRaises(Exception):
            validate(Plan(**base, backend="weird"))
        # auto + cloud_op 合法
        validate(Plan(**base, backend="auto", cloud_op="super_resolution"))

    def test_plan_json_roundtrip_keeps_cloud_fields(self):
        p = Plan(sources=[Source(path="a.mp4", kind="video")],
                 backend="cloud", cloud_op="erase_subtitle",
                 cloud_params={"version": "pro", "output": "clean.mp4"})
        back = Plan.from_dict(p.to_dict())
        self.assertEqual(back.backend, "cloud")
        self.assertEqual(back.cloud_op, "erase_subtitle")
        self.assertEqual(back.cloud_params["version"], "pro")


class CloudClientTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="fc_cloud_"))
        _make_clip(self.tmp / "clip.mp4")

    def tearDown(self):
        import shutil
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _local_client(self):
        c = FFmpegClient(self.tmp)
        c.add_media(self.tmp / "clip.mp4")
        return c

    def _cloud_plan(self, op="super_resolution"):
        return Plan(sources=[Source(path="clip.mp4", kind="video")],
                    backend="cloud", cloud_op=op,
                    output=Output(path="result.mp4"))

    def test_no_provider_is_explicitly_unavailable(self):
        c = self._local_client()
        r = c.chat("把这个视频超分增强到 1080p")
        self.assertEqual(r.status, "cloud_unavailable")
        self.assertFalse(r.ok)
        self.assertEqual(r.backend, "cloud")
        self.assertFalse(r.outputs)
        self.assertTrue(any("未静默降级" in w for w in r.warnings))
        self.assertIn("CloudProvider", r.error)

    def test_hard_unsupported_still_hard(self):
        c = self._local_client()
        r = c.chat("给视频做个实时推流到 RTMP")
        self.assertEqual(r.status, "unsupported")
        self.assertFalse(r.ok)

    def test_backend_override_local_clears_cloud(self):
        c = self._local_client()
        r = c.chat("把这个视频超分增强到 1080p", dry_run=True,
                   backend_override="local")
        self.assertEqual(r.status, "ok")
        self.assertEqual(r.backend, "local")
        self.assertIsNone(r.plan.cloud_op)
        self.assertIn("ffmpeg", r.command)

    def test_mock_provider_full_pipeline(self):
        c = mock_cloud_client(self.tmp, delay=0.15)
        c.add_media(self.tmp / "clip.mp4")
        r = c.chat("把这个视频超分增强到 1080p")
        self.assertTrue(r.ok, f"{r.status} {r.error} {r.warnings}")
        self.assertEqual(r.status, "ok")
        self.assertEqual(r.backend, "cloud")
        self.assertIsNotNone(r.task)
        self.assertEqual(r.task["state"], "succeeded")
        self.assertGreaterEqual(r.task["poll_count"], 1)
        self.assertEqual(r.task["op"], "super_resolution")
        self.assertTrue(r.outputs)
        self.assertTrue(Path(r.outputs[0]).is_file())
        self.assertTrue(any("mock provider" in w for w in r.warnings))

    def test_stepwise_submit_poll_fetch(self):
        c = mock_cloud_client(self.tmp, delay=0.25)
        c.add_media(self.tmp / "clip.mp4")
        plan = self._cloud_plan("erase_subtitle")
        rec = c.submit_task(plan)
        self.assertEqual(rec.state, "pending")
        self.assertEqual(rec.poll_count, 0)
        rec = c.poll_task(rec.task_id)
        self.assertIn(rec.state, ("pending", "running", "succeeded"))
        import time
        deadline = time.time() + 10
        while not rec.done and time.time() < deadline:
            time.sleep(0.05)
            rec = c.poll_task(rec.task_id)
        self.assertEqual(rec.state, "succeeded")
        rec = c.fetch_task(rec.task_id, "clean.mp4")
        self.assertTrue((self.tmp / "clean.mp4").is_file())
        self.assertTrue(any("mock provider" in w for w in rec.warnings))

    def test_dry_run_does_not_submit(self):
        c = mock_cloud_client(self.tmp, delay=0.1)
        c.add_media(self.tmp / "clip.mp4")
        r = c.chat("语音转字幕，生成 SRT", dry_run=True)
        self.assertTrue(r.ok)
        self.assertEqual(r.backend, "cloud")
        self.assertEqual(r.task["task_id"], "task_dry_run")
        self.assertFalse(r.outputs)
        self.assertFalse((self.tmp / "_tasks" / "task_dry_run").exists())

    def test_task_timeout_marks_failed(self):
        # delay 远大于 timeout：轮询必须明确 failed，不能假装成功
        provider = MockCloudProvider(self.tmp, delay=5.0)
        runner = TaskRunner(provider, poll_interval=0.02, timeout=0.1)
        rec = runner.run("highlights", {}, [str(self.tmp / "clip.mp4")], "hl.mp4")
        self.assertEqual(rec.state, "failed")
        self.assertIn("超时", rec.error)

    def test_cloud_output_suffix_and_inputs(self):
        plan = self._cloud_plan("asr_subtitles")
        plan.cloud_params = {"output": "subs.txt"}
        self.assertEqual(task_output(plan), "subs.srt")
        self.assertEqual(len(task_inputs(plan, self.tmp)), 1)
        # 路径锁：子目录会被剥掉
        self.assertTrue(task_inputs(plan, self.tmp)[0].startswith(str(self.tmp)))

    def test_task_record_roundtrip(self):
        rec = TaskRecord(task_id="task_x", op="highlights", provider="mock",
                         state="succeeded", outputs=["/tmp/a.mp4"], poll_count=3)
        back = TaskRecord.from_dict(rec.to_dict())
        self.assertEqual(back, rec)
        self.assertTrue(back.done)

    def test_local_capabilities_unchanged(self):
        c = self._local_client()
        r = c.chat("画面旋转 90 度", dry_run=True)
        self.assertEqual(r.status, "ok")
        self.assertEqual(r.backend, "local")
        self.assertIsNone(r.task)
        self.assertIn("transpose=1", r.command)


class CloudContextTests(unittest.TestCase):
    """v0.4.1：原文与语义细节必须随任务透传给 provider，不再只剩一个 op。"""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="fc_ctx_"))
        _make_clip(self.tmp / "clip.mp4")

    def tearDown(self):
        import shutil
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _client(self):
        c = mock_cloud_client(self.tmp, delay=0.1)
        c.add_media(self.tmp / "clip.mp4")
        return c

    def test_capture_prompt_and_notes(self):
        ctx = capture_cloud_context("语音转字幕，生成 SRT", "云端语音转写 SRT")
        self.assertEqual(ctx["prompt"], "语音转字幕，生成 SRT")
        self.assertEqual(ctx["notes"], "云端语音转写 SRT")

    def test_capture_highlight_details(self):
        ctx = capture_cloud_context("剪 3 个 15 秒高光，偏燃向，做成竖屏",
                                    "高光智剪", "highlights")
        self.assertEqual(ctx["clip_count"], 3)
        self.assertEqual(ctx["clip_duration_s"], 15.0)
        self.assertEqual(ctx["style"], "energetic")
        self.assertEqual(ctx["style_raw"], "燃向")
        self.assertEqual(ctx["aspect_ratio"], "9:16")

    def test_capture_cn_numeral_and_minutes(self):
        ctx = capture_cloud_context("剪三段高光，每段 2 分钟", "", "highlights")
        self.assertEqual(ctx["clip_count"], 3)
        self.assertEqual(ctx["clip_duration_s"], 120.0)

    def test_resolution_is_not_clip_count(self):
        ctx = capture_cloud_context("把这个视频增强到 1080p", "", "super_resolution")
        self.assertEqual(ctx["resolution"], "1080p")
        self.assertNotIn("clip_count", ctx)
        self.assertNotIn("clip_duration_s", ctx)

    def test_duration_needs_context(self):
        # 「第 5 秒打关键帧」不该被当成片长
        ctx = capture_cloud_context("在第 5 秒打关键帧", "", "super_resolution")
        self.assertNotIn("clip_duration_s", ctx)

    def test_op_specific_stem(self):
        self.assertEqual(capture_cloud_context("扒伴奏", "", "separate_voice")["stem"], "bgm")
        self.assertEqual(capture_cloud_context("把人声提出来", "", "separate_voice")["stem"], "vocals")
        self.assertEqual(capture_cloud_context("人声和伴奏都要", "", "separate_voice")["stem"], "both")

    def test_op_specific_language_and_target(self):
        self.assertEqual(capture_cloud_context("语音转日文字幕", "", "asr_subtitles")["language"], "ja")
        self.assertEqual(capture_cloud_context("擦掉水印", "", "erase_subtitle")["target"], "watermark")

    def test_merge_explicit_wins(self):
        auto = capture_cloud_context("剪 3 个 15 秒高光", "说明", "highlights")
        merged = merge_cloud_params(auto, {"clip_count": 7, "prompt": "覆盖后的原文"})
        self.assertEqual(merged["clip_count"], 7)
        self.assertEqual(merged["clip_duration_s"], 15.0)
        self.assertEqual(merged["prompt"], "覆盖后的原文")
        self.assertEqual(merged["notes"], "说明")

    def test_chat_passes_full_context_to_task(self):
        c = self._client()
        text = "剪 3 个 15 秒高光，偏燃向"
        r = c.chat(text)
        self.assertTrue(r.ok, f"{r.status} {r.error}")
        for params in (r.plan.cloud_params, r.task["params"]):
            self.assertEqual(params["prompt"], text)
            self.assertIn("notes", params)
            self.assertEqual(params["clip_count"], 3)
            self.assertEqual(params["clip_duration_s"], 15.0)
            self.assertEqual(params["style"], "energetic")

    def test_dry_run_contract_keeps_prompt(self):
        c = self._client()
        r = c.chat("把这个视频超分增强到 1080p", dry_run=True)
        self.assertEqual(r.task["task_id"], "task_dry_run")
        self.assertIn("prompt", r.task["params"])
        self.assertEqual(r.task["params"]["resolution"], "1080p")

    def test_handwritten_plan_fallback_has_notes(self):
        c = self._client()
        plan = Plan(sources=[Source(path="clip.mp4", kind="video")],
                    backend="cloud", cloud_op="highlights",
                    cloud_params={"clip_count": 2},
                    output=Output(path="hl.mp4"), notes="手写计划说明")
        rec = c.submit_task(plan)
        self.assertEqual(rec.params["clip_count"], 2)
        self.assertEqual(rec.params["notes"], "手写计划说明")
        self.assertNotIn("prompt", rec.params)   # 没原文就不编造

    def test_local_plan_is_untouched(self):
        c = self._client()
        r = c.chat("画面旋转 90 度", dry_run=True)
        self.assertEqual(r.backend, "local")
        self.assertEqual(r.plan.cloud_params, {})


if __name__ == "__main__":
    unittest.main()
