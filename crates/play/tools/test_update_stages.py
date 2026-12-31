import json
import subprocess
import unittest

from test_update_window import cli_command, plain_row
from update_window import summarize


STAGES = (
    "adapt", "game_loop", "managed_render", "offscreen_offer", "offscreen_poll",
    "play_scene", "present", "snapshot", "surface_acquire", "viewer_poll",
    "viewer_render", "viewer_scene", "host_advance", "driver_step",
    "presentation_snapshot", "adapter_mapping", "sync_snapshot", "material_uploads",
    "build", "sync_drain", "admission", "encode", "gpu_submit", "apply_cpu_results",
    "reclaim_poll", "compute_read_resolve", "read_resolve", "read_cpu_convert", "settle",
    "presentation_export", "presentation_prepare", "presentation_read", "scene_fetch",
    "ui_prepare", "scene_tables", "ui_update", "lights_camera", "viewer_acquire",
    "viewer_offscreen_admit", "viewer_scene_encode", "viewer_submit", "viewer_finish",
    "sync_render_drain",
)


def update(fields="", dropped=0):
    return ("[upd] F1 t=0.100000 meshes=0 screen=current dropped=" + str(dropped) +
            " gap=0.010000 total=0.100000 game=0.050000 scene=0.020000 "
            "render=0.020000 wait=0.005000 other=0.005000 advance=0.012000 " + fields)


class UpdateStages(unittest.TestCase):
    def test_all_producer_stages_and_inclusive_advance_are_distinct(self):
        expected = {("sync_drain_exclusive" if stage == "sync_drain" else stage): index
                    for index, stage in enumerate(STAGES, 1)}
        # The producer includes the host's 13 ms in the game loop's 2 ms.
        expected["game_loop"] += expected["host_advance"]
        fields = " ".join(f"{name}={ms / 1000:.6f}" for name, ms in expected.items())
        line = ("[upd] F1 dropped=0 total=1.000000 game=0.015000 scene=0.357000 "
                "render=0.408000 wait=0.166000 other=0.054000 advance=0.125000 "
                "sync_drain=0.110000 drains=1 " + fields)
        report = summarize([line], 1, 1)
        details = report["details_ms"]
        self.assertEqual(sum(phase["sum"] for phase in report["phases_ms"].values()), 1000)
        for name, ms in expected.items():
            with self.subTest(stage=name):
                self.assertEqual(details[name]["sum"], ms)
        self.assertEqual(details["advance"]["sum"], 125)
        self.assertEqual(details["sync_drain"]["sum"], 110)


class TimingBreakdown(unittest.TestCase):
    def test_host_advance_is_already_part_of_game_loop(self):
        line = ("[upd] F42 dropped=0 total=0.020000 game=0.009000 scene=0.001000 "
                "render=0.002000 wait=0 other=0.008000 advance=0.012000 "
                "game_loop=0.009000 host_advance=0.003000 snapshot=0.001000 "
                "managed_render=0.002000")
        report = summarize([line], 42, 42)
        details = report["details_ms"]
        self.assertEqual(details["advance"]["sum"], 12)
        self.assertEqual(details["host_advance"]["sum"], 3)
        self.assertEqual(details["game_loop"]["sum"], 9)
        self.assertEqual(report["phases_ms"]["game"]["sum"], 9)
        self.assertEqual(report["update_ms"]["sum"], 20)

    def test_cli_separates_drain_children_from_inclusive_time_and_call_count(self):
        for inner, outer in ((3, 2), (0, 5)):
            with self.subTest(inner=inner):
                line = ("[upd] F1 dropped=0 total=0.012000 game=0 scene=0 render=0.008000 "
                        "wait=0.004000 other=0 drains=1 sync_drain=0.012000 "
                        f"sync_drain_exclusive=0.00{outer}000 sync_render_drain=0.00{inner}000 "
                        "admission=0.001000 encode=0.002000 compute_read_resolve=0.004000")
                result = subprocess.run(cli_command("-"), input=(line + "\n").encode(),
                                        capture_output=True, check=True)
                report = json.loads(result.stdout)
                details = report["details_ms"]
                self.assertEqual(report["counters"]["drains"], 1)
                self.assertEqual(details["sync_render_drain"]["sum"], inner)
                self.assertEqual(details["sync_drain"]["sum"], 12)
                render = sum(details[key]["sum"] for key in
                             ("sync_drain_exclusive", "sync_render_drain", "admission", "encode"))
                wait = details["compute_read_resolve"]["sum"]
                self.assertEqual((render, wait), (8, 4))
                self.assertEqual(report["phases_ms"]["render"]["sum"], render)
                self.assertEqual(report["phases_ms"]["wait"]["sum"], wait)
                self.assertEqual(report["update_ms"]["sum"], render + wait)

    def test_cli_excludes_dropped_stage_spike(self):
        rows = [update("offscreen_offer=0.002000", dropped=0),
                update("offscreen_offer=9.000000", dropped=1).replace("F1", "F2")]
        result = subprocess.run(cli_command("-", 2), input="\n".join(rows), text=True,
                                capture_output=True, check=True)
        report = json.loads(result.stdout)
        self.assertEqual(report["dropped_frames"], [2])
        self.assertEqual(report["details_ms"]["offscreen_offer"]["sum"], 2)

    def test_zero_is_sample_and_absent_stage_is_omitted(self):
        result = summarize([update("offscreen_offer=0.000000")], 1, 1)
        self.assertEqual(result["details_ms"]["offscreen_offer"],
                         {"samples": 1, "sum": 0, "median": 0, "p90": 0})
        self.assertNotIn("offscreen_poll", result["details_ms"])

    def test_duplicate_and_invalid_new_stage_times_are_rejected(self):
        for fields in ("offscreen_offer=0.001000 offscreen_offer=0.002000",
                       "offscreen_offer=nan", "offscreen_offer=-0.001000"):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                summarize([update(fields)], 1, 1)


class BuildTimings(unittest.TestCase):
    def test_build_times_sum_once_per_kept_update(self):
        first = (" offscreen_offer_targets=0.001 offscreen_offer_plan=0.002"
                 " offscreen_offer_pack_constants=0.003 offscreen_offer_upload=0.004"
                 " offscreen_offer_finish=0.005 replay_sync=1")
        second = (" offscreen_offer_targets=0.006 offscreen_offer_plan=0.007"
                  " offscreen_offer_pack_constants=0.008 offscreen_offer_upload=0.009"
                  " offscreen_offer_finish=0.010 replay_sync=0")
        rows = ["[drain-phase] f1 drain=1 offscreen_build_metrics ns=17000000" + first,
                plain_row(1) + first + second, plain_row(2, dropped=1) + second,
                plain_row(3) + " offscreen_offer_upload=0"]
        result = summarize(rows, 1, 3)
        for key, total in (("targets", 7), ("plan", 9), ("pack_constants", 11),
                           ("upload", 13), ("finish", 15)):
            with self.subTest(key=key):
                detail = result["details_ms"]["offscreen_offer_" + key]
                self.assertEqual(detail["sum"], total)
                self.assertEqual(detail["samples"], 2 if key == "upload" else 1)
        self.assertEqual(result["builds"]["ordinary"]["builds"], 1)
        self.assertEqual(result["builds"]["synchronous"]["builds"], 1)

    def test_invalid_build_times_are_rejected(self):
        for key in ("targets", "upload", "finish"):
            for value in ("-0.1", "nan", "inf"):
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    summarize([plain_row(1) + f" offscreen_offer_{key}={value}"], 1, 1)
