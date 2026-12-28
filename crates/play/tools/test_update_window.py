import json
import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from update_window import read_window, summarize


def row(frame, total, dropped=0):
    other = total - 0.095
    return (f"[upd] F{frame} t={frame:.6f} meshes=0 screen=current dropped={dropped} "
            f"gap=0.010000 total={total:.6f} game=0.050000 scene=0.020000 "
            f"render=0.020000 wait=0.005000 other={other:.6f} advance=0.080000 "
            "sync_drain=0.030000 drains=2 sync_drain_exclusive=0.012000 "
            "lists_replayed=3 lists_replayed=5")


def host_block(frame):
    prefix = f"[advance-phase] f{frame}"
    return [f"{prefix} scheduler calls=1 ns=2000000",
            f"{prefix} dispatch calls=2 ns=1500000",
            f"{prefix} check calls=2 ns=500000",
            f"{prefix} resume calls=2 ns=1000000",
            f"{prefix} render_frame calls=1 ns=1000000",
            f"{prefix} total ns=9000000 remainder_ns=3000000"]


def adapter_line(name="AMD"):
    return ("[gpu] selected_adapter=" + json.dumps({
            "name": name, "device_type": "DiscreteGpu", "backend": "Vulkan",
            "pid": 42, "vendor": 4098, "device": 29772,
            "device_pci_bus_id": "0000:03:00.0", "driver": "AMD RADV",
            "driver_info": "Mesa 24.1.0"}, separators=(",", ":")))


def packet(fresh, reused, validated=0):
    return (f" draws_validated={validated} draws_fresh_checked={fresh}"
            f" draws_packet_reused={reused}")


def cli_command(log, last=1):
    return [sys.executable, "-B", str(Path(__file__).with_name("update_window.py")),
            log, "1", str(last)]


REPLAY_FIELDS = ("eligible", "disabled", "missing_none", "missing_ordinary", "missing_sync",
                 "effects", "effects_imports", "effects_tracker", "effects_constants",
                 "stamp_list", "stamp_list_shape", "stamp_list_draws", "stamp_list_values",
                 "stamp_globals", "stamp_globals_reads", "stamp_globals_rest",
                 "stamp_globals_no_plan", "stamp_globals_repack", "stamp_globals_effects",
                 "global_diffs", "stamp_state_names", "stamp_record", "stamp_draws", "stamp_world", "repacked")


def plain_row(frame, total=0.1, dropped=0):
    return row(frame, total, dropped).replace(" lists_replayed=3 lists_replayed=5", "")


def offer(sync, replayed=0, built=0, **replay):
    """One offscreen_build_metrics group in the order Play writes it."""
    fields = (f"offscreen_offer_targets=0.001000 offscreen_offer_plan=0.002000 "
              f"offscreen_offer_pack_constants=0.001000 blocks_packed=4 "
              f"lists_replayed={replayed} lists_built={built} draws_replayed=0 "
              f"records_planned=1 renderer_list_plan_ns=0 replay_sync={int(sync)}")
    for name in REPLAY_FIELDS:
        fields += f" replay_{name}={replay.get(name, 0)}"
    return " " + fields


def builds_of(lines, first=1, last=1):
    return summarize(lines, first, last)["builds"]


class UpdateWindow(unittest.TestCase):
    def test_cli_tolerates_non_utf8_outside_records_and_preserves_adapter_bytes(self):
        payload = (b"\xff unrelated\n" + adapter_line().encode("utf-8") + b"\n" +
                   row(1, 0.1).encode("utf-8") + b"\n")
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "play.log"
            log.write_bytes(payload)
            result = subprocess.run(cli_command(str(log)), capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        adapter = json.loads(result.stdout)["selected_adapter"]
        self.assertTrue(adapter["hardware"])
        self.assertTrue(adapter["identity_complete"])
        self.assertEqual(adapter["driver_info"], "Mesa 24.1.0")

    def test_cli_summary_keeps_hardware_and_raw_evidence_but_rejects_placeholder_identity(self):
        payload = (adapter_line().replace('"driver":"AMD RADV"', '"driver":"?"')
                   .replace('"driver_info":"Mesa 24.1.0"', '"driver_info":"?"')
                   .encode("utf-8") + b"\n" + row(1, 0.1).encode("utf-8") + b"\n")
        result = subprocess.run(cli_command("-"), input=payload, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        adapter = json.loads(result.stdout)["selected_adapter"]
        self.assertEqual(adapter["status"], "hardware")
        self.assertTrue(adapter["hardware"])
        self.assertFalse(adapter["identity_complete"])
        self.assertEqual(adapter["driver"], "?")
        self.assertEqual(adapter["driver_info"], "?")

    def test_cli_rejects_invalid_adapter_field_types(self):
        payload = (adapter_line().replace('"pid":42', '"pid":true').encode("utf-8") +
                   b"\n" + row(1, 0.1).encode("utf-8") + b"\n")
        result = subprocess.run(cli_command("-"), input=payload, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        adapter = json.loads(result.stdout)["selected_adapter"]
        self.assertEqual(adapter["status"], "malformed")
        self.assertFalse(adapter["identity_complete"])

    def test_cli_malformed_adapter_bytes_fail_hardware_closed_on_stdin(self):
        payload = (adapter_line().encode("utf-8")[:-1] + b"\xff}\n" +
                   row(1, 0.1).encode("utf-8") + b"\n")
        result = subprocess.run(cli_command("-"), input=payload, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        adapter = json.loads(result.stdout)["selected_adapter"]
        self.assertEqual(adapter["status"], "malformed")
        self.assertFalse(adapter["hardware"])

    def test_cli_keeps_invalid_utf8_in_update_records_strict(self):
        valid = row(1, 0.1).encode("utf-8") + b"\n"
        records = (b"[upd] F2 total=\xff\n", b"[advance-phase] f2 \xff\n")
        for record in records:
            with self.subTest(record=record):
                result = subprocess.run(cli_command("-"), input=valid + record,
                                        capture_output=True, check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"utf-8' codec can't decode", result.stderr)

    def test_cli_does_not_treat_embedded_cr_as_adapter_line_start(self):
        payload = (b"prefix\r" + adapter_line().encode("utf-8") + b"\n" +
                   row(1, 0.1).encode("utf-8") + b"\n")
        result = subprocess.run(cli_command("-"), input=payload, capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["selected_adapter"]["status"], "missing")

    def test_adapter_timing_tokens_are_not_updates_in_text_or_binary_streams(self):
        name = "[upd] F1 fake [advance-phase] f1"
        adapter = adapter_line(name)
        for lines in ([adapter, row(1, 0.1)],
                      [adapter.encode("utf-8"), row(1, 0.1).encode("utf-8")]):
            with self.subTest(line_type=type(lines[0])):
                result = summarize(lines, 1, 1)
                self.assertEqual(result["included"], 1)
                self.assertEqual(result["selected_adapter"]["name"], name)

    def test_cli_rejects_selected_timer_joined_to_adapter_in_either_order(self):
        for timer in (row(1, 0.1), host_block(1)[0]):
            for joined in (timer + " " + adapter_line(), adapter_line() + timer):
                with self.subTest(joined=joined[:42]):
                    payload = (joined + "\n" + row(1, 0.1) + "\n").encode()
                    result = subprocess.run(cli_command("-"), input=payload, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, b"")
                    self.assertIn(b"multiple timer headers", result.stderr)

    def test_adapter_tokens_never_supply_or_select_a_timer(self):
        name = '"} [gpu] selected_adapter={ [upd] F1 fake [advance-phase] f1'
        good = adapter_line(name)
        selected = row(1, 0.1)
        outside = row(2, 0.2)
        cases = ((good, "hardware"), (good + outside, "malformed"),
                 (outside + good, "missing"), (good + good, "malformed"),
                 (good + "[up{}d] F1 fake", "malformed"),
                 ('[gpu] selected_adapter="[upd] F1 fake"', "malformed"),
                 ('[gpu] selected_adapter={"name":"bad [upd] F1 ', "malformed"))
        for line, status in cases:
            for lines in ([line, selected], [line.encode(), selected.encode()]):
                with self.subTest(line=line[:42], kind=type(lines[0])):
                    result = summarize(lines, 1, 1)
                    self.assertEqual(result["selected_adapter"]["status"], status)
                    self.assertEqual(result["elapsed_ms"], 100)

    def test_bad_adapter_records_stay_bounded(self):
        marker = b"[gpu] selected_adapter="
        deep = marker + b"[" * 1500 + b'"[upd] F1 fake"' + b"]" * 1500
        selected = row(1, 0.1).encode()
        self.assertEqual(summarize([deep, selected], 1, 1)["selected_adapter"]["status"],
                         "malformed")
        duplicate = [adapter_line().encode(), adapter_line().encode(), marker + b"\xff", selected]
        self.assertEqual(summarize(duplicate, 1, 1)["selected_adapter"]["status"], "duplicate")

    def test_inclusive_window_elapsed_keeps_dropped_updates(self):
        lines = [row(9, 1), row(10, 0.1), row(11, 0.9, 1), row(12, 0.2), row(13, 1)]
        result = summarize(lines, 10, 12)
        self.assertEqual(result["dropped_frames"], [11])
        self.assertEqual(result["included"], 2)
        self.assertAlmostEqual(result["update_ms"]["sum"], 300)
        self.assertEqual(result["update_ms"]["median"], 150)
        self.assertEqual(result["update_ms"]["p90"], 200)
        self.assertEqual(result["phases_ms"]["game"]["sum"], 100)
        self.assertEqual(result["details_ms"]["gap"]["sum"], 20)
        self.assertEqual(result["counters"]["lists_replayed"], 16)
        self.assertEqual(result["elapsed_ms"], 1200)

    def test_all_dropped_window_still_has_elapsed(self):
        result = summarize([row(10, 0.1, 1), *host_block(11), row(11, 0.9, 2)], 10, 11)
        self.assertEqual(result["elapsed_ms"], 1000)
        self.assertEqual(result["dropped_frames"], [10, 11])
        self.assertEqual(result["included"], 0)
        self.assertEqual(result["update_ms"],
                         {"samples": 0, "sum": 0, "median": None, "p90": None, "p95": None})
        for key in ("phases_ms", "details_ms", "host_ms", "counters"):
            self.assertEqual(result[key], {})

    def test_update_p95_uses_nearest_rank_at_distribution_boundaries(self):
        for count, p90, p95 in ((19, 118, 119), (20, 118, 119),
                                (21, 119, 120), (40, 136, 138)):
            with self.subTest(samples=count):
                lines = [plain_row(i, (100 + i) / 1000) for i in range(1, count + 1)]
                lines = lines[::2] + lines[1::2]
                result = summarize(lines, 1, count)["update_ms"]
                self.assertEqual((result["samples"], result["p90"], result["p95"]),
                                 (count, p90, p95))

    def test_cli_emits_update_p95_only_for_included_window_updates(self):
        lines = [plain_row(frame, (999 if frame == 10 else 100 + frame) / 1000,
                           int(frame == 10)) for frame in range(1, 21)]
        lines.append(plain_row(21, 9.999))
        result = subprocess.run(cli_command("-", 20), input=("\n".join(lines) + "\n").encode(),
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads(result.stdout)
        self.assertNotIn("p95", summary["phases_ms"]["game"])
        update = summary["update_ms"]
        self.assertEqual((update["samples"], update["p90"], update["p95"]), (19, 119, 120))
        self.assertEqual((update["sum"], summary["elapsed_ms"], summary["dropped_frames"]),
                         (2100, 3099, [10]))

    def test_exclusive_phases_partition_update_and_drains_stay_separate(self):
        result = summarize([row(12, 0.2)], 12, 12)
        phases = result["phases_ms"]
        self.assertEqual(phases["other"]["sum"], 105)
        # Five independently rounded phases and the rounded total can differ by 3 us.
        self.assertAlmostEqual(math.fsum(phase["sum"] for phase in phases.values()),
                               result["update_ms"]["sum"], delta=0.003)
        details = result["details_ms"]
        self.assertEqual(details["advance"]["sum"], 80)
        self.assertEqual(details["sync_drain"]["sum"], 30)
        self.assertEqual(details["sync_drain_exclusive"]["sum"], 12)

    def test_scene_adaptation_keeps_the_inner_span_and_outer_remainder_separate(self):
        line = row(12, 0.2) + " adapt=0.015000 adapter_mapping=0.000002"
        result = summarize([line], 12, 12)
        self.assertEqual(result["details_ms"]["adapt"]["sum"], 15)
        self.assertEqual(result["details_ms"]["adapter_mapping"]["sum"], 0.002)
        self.assertEqual(result["phases_ms"]["scene"]["sum"], 20)
        self.assertEqual(result["update_ms"]["sum"], 200)

    def test_host_footer_is_inclusive_and_remainder_is_separate(self):
        lines = [*host_block(10), row(10, 0.1), *host_block(11), row(11, 0.9, 1), row(12, 0.2)]
        result = summarize(lines, 10, 12)
        host = result["host_ms"]
        stages = {"scheduler": 2, "dispatch": 1.5, "check": 0.5, "resume": 1, "render_frame": 1}
        self.assertEqual(host["scheduler"]["samples"], 1)
        self.assertEqual(result["host_incomplete_frames"], [])
        self.assertEqual({name: stats["sum"] for name, stats in host.items()},
                         {**stages, "total_inclusive": 9, "remainder": 3})
        measured = math.fsum(host[name]["sum"] for name in stages)
        self.assertEqual(measured, 6)
        self.assertEqual(measured + host["remainder"]["sum"], host["total_inclusive"]["sum"])
        self.assertAlmostEqual(result["update_ms"]["sum"], 300)

    def test_partial_host_blocks_are_flagged_and_excluded(self):
        lines = [*host_block(12)[1:], row(12, 0.2), *host_block(10), row(10, 0.1),
                 *host_block(11)[:-1], row(11, 0.1), row(13, 0.1),
                 "[advance-phase] f14 total ns=9000000", row(14, 0.9, 1),
                 *host_block(15)[:-1], row(15, 0.1)]
        result = summarize(lines, 10, 14)
        self.assertEqual(result["host_incomplete_frames"], [11, 12, 14])
        self.assertEqual(result["included"], 4)
        self.assertEqual(result["host_ms"], summarize([*host_block(10), row(10, 0.1)], 10, 10)["host_ms"])

    def test_duplicate_host_stage_or_footer_fails(self):
        block = host_block(1)
        for entry in (block[0], block[-1]):
            with self.subTest(entry=entry), self.assertRaisesRegex(ValueError, "duplicate host"):
                summarize([*block, entry, row(1, 0.1)], 1, 1)

    def test_joined_selected_host_and_update_headers_fail_closed_in_either_order(self):
        host = host_block(1)[0]
        update = row(1, 0.1)
        for joined in (f"{host} {update}", f"{update} {host}"):
            with self.subTest(joined=joined[:40]), self.assertRaisesRegex(
                    ValueError, "multiple timer headers"):
                summarize([joined], 1, 1)

    def test_joined_selected_updates_and_truncated_update_headers_fail_closed(self):
        valid = row(1, 0.1)
        joined_rows = (f"{row(1, 0.1)} {row(1, 0.2)}",
                       f"[upd] F1 truncated {valid}",
                       f"[upd] F1 truncated {host_block(1)[0]}")
        for joined in joined_rows:
            with self.subTest(joined=joined[:40]), self.assertRaisesRegex(
                    ValueError, "multiple timer headers"):
                summarize([joined], 1, 1)

    def test_joined_host_records_cannot_hide_a_stage_from_a_complete_window(self):
        host = host_block(1)
        lines = [row(1, 0.1), host[0] + host[1], *host[2:]]
        with self.assertRaisesRegex(ValueError, "multiple timer headers"):
            summarize(lines, 1, 1)

    def test_joined_outside_and_selected_records_fail_in_either_order(self):
        selected = host_block(1)[0]
        outside = row(2, 0.2)
        for joined in (outside + selected, selected + outside):
            with self.subTest(joined=joined[:40]), self.assertRaisesRegex(
                    ValueError, "multiple timer headers"):
                summarize([row(1, 0.1), joined], 1, 1)

    def test_joined_outside_records_do_not_change_prefixed_selected_update(self):
        expected = summarize([row(1, 0.1)], 1, 1)
        lines = [row(2, 0.2) + host_block(3)[0], "unrelated text [upd] fake F1",
                 "prefix" + row(1, 0.1)]
        self.assertEqual(summarize(lines, 1, 1), expected)

    def test_auxiliary_records_cannot_share_a_line_with_a_selected_timer(self):
        host = host_block(1)
        update = plain_row(1) + offer(True, built=2)
        repeats = ("[drain-phase] f1 drain=1 offscreen_build_metrics ns=0" + offer(True, built=2),
                   "[list-runs] F1 offer0=0 records_planned=1 records_reused=0 "
                   "draws_planned=7 replay_sync=1 list_runs=-")
        for timer, rest in ((update, host), (host[0], [update, *host[1:]])):
            for repeat in repeats:
                for joined in (timer + repeat, repeat + timer):
                    with self.subTest(joined=joined[:42]), self.assertRaisesRegex(
                            ValueError, "multiple timer headers"):
                        summarize([joined, *rest], 1, 1)

    def test_auxiliary_frames_do_not_select_unrelated_timers(self):
        selected = row(1, 0.1)
        drain = "[drain-phase] f1 drain=1 offscreen_build_metrics ns=0" + offer(True, built=2)
        runs = ("[list-runs] F1 offer0=0 records_planned=1 records_reused=0 "
                "draws_planned=7 replay_sync=1 list_runs=-")
        lines = [drain + runs, row(2, 0.1) + drain, runs + host_block(2)[0], selected]
        self.assertEqual(summarize(lines, 1, 1), summarize([selected], 1, 1))

    def test_cli_rejects_a_repeated_drain_instead_of_counting_the_build_twice(self):
        build = offer(True, built=2)
        drain = "[drain-phase] f1 drain=1 offscreen_build_metrics ns=0" + build
        line = plain_row(1) + build + " " + drain
        result = subprocess.run(cli_command("-"), input=line.encode(), capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"multiple timer headers", result.stderr)

    def test_cli_joined_records_fail_without_json(self):
        payload = (f"{host_block(1)[0]} {row(1, 0.1)}\n").encode()
        result = subprocess.run(cli_command("-"), input=payload, capture_output=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"multiple timer headers", result.stderr)

    def test_repeated_mapper_counters_sum_per_update_and_exclude_dropped_updates(self):
        measured = (" renderer_list_ns=1200000 renderer_list_calls=2"
                    " mesh_list_ns=2300000 mesh_list_calls=3"
                    " renderer_list_ns=800000 renderer_list_calls=4"
                    " mesh_list_ns=700000 mesh_list_calls=5")
        lines = [row(10, 0.1) + measured,
                 row(11, 0.9, 1) +
                 " renderer_list_ns=9000000 renderer_list_calls=7"
                 " mesh_list_ns=8000000 mesh_list_calls=6",
                 row(12, 0.2) +
                 " renderer_list_ns=500000 renderer_list_calls=1"
                 " mesh_list_ns=1500000 mesh_list_calls=2"]
        result = summarize(lines, 10, 12)
        self.assertEqual(result["details_ms"]["renderer_list"],
                         {"samples": 2, "sum": 2.5, "median": 1.25, "p90": 2})
        self.assertEqual(result["details_ms"]["mesh_list"],
                         {"samples": 2, "sum": 4.5, "median": 2.25, "p90": 3})
        self.assertEqual(result["counters"]["lists_replayed"], 16)
        self.assertEqual(result["phases_ms"]["scene"]["sum"], 40)
        self.assertEqual(result["counters"]["renderer_list_calls"], 7)
        self.assertEqual(result["counters"]["mesh_list_calls"], 10)
        self.assertEqual(result["elapsed_ms"], 1200)

    def test_renderer_cache_counters_sum_per_update_and_report_the_median_update(self):
        def cache(reused, remapped, dropped, prev, now):
            return (f" renderers_reused={reused} renderers_remapped={remapped} remap_view=1"
                    f" remap_mesh=2 remap_slots=3 remap_readings=4 remap_new={remapped - 10}"
                    f" renderer_cache_dropped={dropped} renderer_cache_prev={prev}"
                    f" renderer_cache_now={now} per_draw_builds=5 main_light_picks=6"
                    " renderer_mappings=7 light_agreements=8")
        lines = [row(1, 0.1) + cache(100, 12, 0, 112, 112) + cache(1, 11, 0, 5, 5),
                 row(2, 0.9, 1) + cache(9999, 9999, 1, 1, 1),
                 row(3, 0.1) + cache(0, 112, 1, 112, 113),
                 row(4, 0.1) + cache(112, 10, 0, 113, 113)]
        result = summarize(lines, 1, 4)
        self.assertEqual(result["counters"]["renderers_reused"], 101 + 0 + 112)
        self.assertEqual(result["counters"]["renderers_remapped"], 23 + 112 + 10)
        self.assertEqual(result["counters"]["renderer_cache_dropped"], 1)
        self.assertEqual(result["counters"]["renderer_cache_now"], 117 + 113 + 113)
        per_update = result["counters_per_update"]
        self.assertEqual(per_update["renderers_reused"],
                         {"samples": 3, "sum": 213, "median": 101, "p90": 112})
        self.assertEqual(per_update["renderer_cache_dropped"]["median"], 0)
        for key in ("remap_view", "remap_mesh", "remap_slots", "remap_readings", "remap_new",
                    "renderer_cache_prev", "per_draw_builds", "main_light_picks",
                    "renderer_mappings", "light_agreements"):
            self.assertEqual(per_update[key]["samples"], 3, key)

    def test_renderer_cache_counters_are_absent_without_the_log_keys(self):
        result = summarize([row(1, 0.1)], 1, 1)
        self.assertEqual(result["counters_per_update"], {})
        self.assertNotIn("renderers_reused", result["counters"])

    def test_negative_renderer_cache_counters_fail(self):
        with self.assertRaises(ValueError):
            summarize([row(1, 0.1) + " renderers_reused=-1"], 1, 1)

    def test_mapper_counters_distinguish_absent_from_explicit_zero(self):
        absent = summarize([row(1, 0.1)], 1, 1)
        zero = summarize([row(1, 0.1) +
                          " renderer_list_ns=0 renderer_list_calls=0"
                          " mesh_list_ns=0 mesh_list_calls=0"], 1, 1)
        self.assertNotIn("renderer_list", absent["details_ms"])
        self.assertNotIn("mesh_list", absent["details_ms"])
        self.assertNotIn("renderer_list_calls", absent["counters"])
        self.assertEqual(zero["details_ms"]["renderer_list"],
                         {"samples": 1, "sum": 0, "median": 0, "p90": 0})
        self.assertEqual(zero["details_ms"]["mesh_list"]["sum"], 0)
        self.assertEqual(zero["counters"]["renderer_list_calls"], 0)
        self.assertEqual(zero["counters"]["mesh_list_calls"], 0)

    def test_encode_counters_report_per_update_medians_and_exclude_dropped_updates(self):
        def counters(validated, reused, recorded, built, executed, passes):
            return (f" operations_validated={validated} operations_reused={reused}"
                    f" draws_validated={validated * 3} draws_recorded={recorded}"
                    f" bundles_built={built} bundles_executed={executed}"
                    f" passes_begun={passes} draw_ops_fresh={passes - 1}"
                    f" draw_ops_unremembered=0 draw_ops_changed={validated}")
        lines = [row(1, 0.1) + counters(4, 0, 40, 0, 0, 5),
                 row(2, 0.1) + counters(0, 4, 0, 2, 6, 5),
                 row(3, 0.9, 1) + counters(99, 99, 99, 99, 99, 99),
                 row(4, 0.1) + counters(0, 4, 0, 0, 8, 7)]
        encode = summarize(lines, 1, 4)["encode_counters"]
        self.assertEqual(set(encode), {
            "operations_validated", "operations_reused", "draws_validated",
            "draws_recorded", "bundles_built", "bundles_executed", "passes_begun",
            "draw_ops_fresh", "draw_ops_unremembered", "draw_ops_changed"})
        self.assertEqual(encode["operations_validated"],
                         {"samples": 3, "sum": 4, "median": 0, "p90": 4})
        self.assertEqual(encode["operations_reused"]["median"], 4)
        self.assertEqual(encode["draws_validated"]["sum"], 12)
        self.assertEqual(encode["draws_recorded"]["sum"], 40)
        self.assertEqual(encode["bundles_built"]["median"], 0)
        self.assertEqual(encode["bundles_executed"]["median"], 6)
        self.assertEqual(encode["passes_begun"]["median"], 5)
        self.assertEqual(encode["draw_ops_fresh"]["median"], 4)
        self.assertEqual(encode["draw_ops_changed"]["sum"], 4)
        self.assertNotIn("operations_validated", summarize(lines, 1, 4)["counters"])

    def test_repeated_encode_counters_sum_within_an_update_and_absence_is_not_zero(self):
        absent = summarize([row(1, 0.1)], 1, 1)
        self.assertEqual(absent["encode_counters"], {})
        twice = summarize([row(1, 0.1) + " bundles_executed=3 passes_begun=1"
                           " bundles_executed=4 passes_begun=2",
                           row(2, 0.1) + " bundles_executed=0"], 1, 2)["encode_counters"]
        self.assertEqual(twice["bundles_executed"],
                         {"samples": 2, "sum": 7, "median": 3.5, "p90": 7})
        self.assertEqual(twice["passes_begun"]["samples"], 1)

    def test_negative_or_malformed_encode_counters_fail(self):
        for detail in ("operations_reused=-1", "draws_recorded=1.5", "bundles_built=x"):
            with self.subTest(detail=detail), self.assertRaises(ValueError):
                summarize([row(1, 0.1) + " " + detail], 1, 1)

    def test_two_complete_encode_counter_groups_sum_within_an_update(self):
        def complete(first):
            return (" operations_validated=%d operations_reused=%d draws_validated=%d"
                    " draws_fresh_checked=%d draws_packet_reused=%d draws_recorded=%d"
                    " bundles_built=%d bundles_executed=%d passes_begun=%d"
                    " draw_ops_fresh=%d draw_ops_unremembered=%d draw_ops_changed=%d"
                    % tuple(first + i for i in range(12)))
        encode = summarize([row(1, 0.1) + complete(1) + complete(13)], 1, 1)["encode_counters"]
        self.assertEqual(set(encode), set(
            "operations_validated operations_reused draws_validated draws_fresh_checked"
            " draws_packet_reused draws_recorded bundles_built bundles_executed passes_begun"
            " draw_ops_fresh draw_ops_unremembered draw_ops_changed".split()))
        for index, key in enumerate(encode):
            self.assertEqual(encode[key],
                             {"samples": 1, "sum": (index + 1) + (index + 13),
                              "median": (index + 1) + (index + 13),
                              "p90": (index + 1) + (index + 13)}, key)

    def test_packet_counters_report_per_update_stats_and_exclude_dropped_updates(self):
        # Fresh checks and packet reuse each accrue per update. The
        # dropped update (99 of each) must not leak into samples, sums or p90.
        lines = [row(1, 0.1) + packet(4, 0, 2),
                 row(2, 0.1) + packet(0, 4, 2),
                 row(3, 0.9, 1) + packet(99, 99, 99),
                 row(4, 0.1) + packet(2, 2, 2),
                 row(5, 0.1) + packet(0, 6, 2)]
        encode = summarize(lines, 1, 5)["encode_counters"]
        self.assertEqual(encode["draws_fresh_checked"],
                         {"samples": 4, "sum": 6, "median": 1.0, "p90": 4})
        self.assertEqual(encode["draws_packet_reused"],
                         {"samples": 4, "sum": 12, "median": 3.0, "p90": 6})
        self.assertEqual(encode["draws_validated"]["sum"], 8)
        self.assertNotIn("draws_fresh_checked",
                         summarize(lines, 1, 5)["counters"])

    def test_retained_list_counters_parse_as_fixed_numeric_fields(self):
        line = (row(1, 0.1) + " list_hits=5 list_miss_no_held=1"
                " list_miss_context=2"
                " list_miss_candidate_revision=4 list_miss_usability=5"
                " list_miss_materials=6 list_miss_override_material=7"
                " list_miss_mesh_bounds=8")
        result = summarize([line], 1, 1)
        expected = {
            "list_hits": 5,
            "list_miss_no_held": 1,
            "list_miss_context": 2,
            "list_miss_candidate_revision": 4,
            "list_miss_usability": 5,
            "list_miss_materials": 6,
            "list_miss_override_material": 7,
            "list_miss_mesh_bounds": 8,
        }
        self.assertEqual({key: result["counters"][key] for key in expected}, expected)

    def test_packet_counters_sum_within_an_update_and_distinguish_absent_from_zero(self):
        absent = summarize([row(1, 0.1)], 1, 1)
        self.assertEqual(absent["encode_counters"], {})
        # The A, B, A, B case needs both keys present even when one side is
        # zero: an explicit zero is a sample, an absent key is not.
        zero = summarize([row(1, 0.1) + " draws_fresh_checked=0 draws_packet_reused=0",
                          row(2, 0.1) + " draws_fresh_checked=3 draws_packet_reused=2"], 1, 2)
        encode = zero["encode_counters"]
        self.assertEqual(encode["draws_fresh_checked"],
                         {"samples": 2, "sum": 3, "median": 1.5, "p90": 3})
        self.assertEqual(encode["draws_packet_reused"],
                         {"samples": 2, "sum": 2, "median": 1.0, "p90": 2})
        # Repeated fields on one update sum before the per-update stats.
        repeated = summarize(
            [row(1, 0.1) + " draws_fresh_checked=1 draws_packet_reused=1"
             " draws_fresh_checked=2 draws_packet_reused=3"], 1, 1)["encode_counters"]
        self.assertEqual(repeated["draws_fresh_checked"],
                         {"samples": 1, "sum": 3, "median": 3, "p90": 3})
        self.assertEqual(repeated["draws_packet_reused"]["sum"], 4)

    def test_negative_or_malformed_packet_counters_fail(self):
        for detail in ("draws_fresh_checked=-1", "draws_packet_reused=-1",
                       "draws_fresh_checked=1.5", "draws_packet_reused=x"):
            with self.subTest(detail=detail), self.assertRaises(ValueError):
                summarize([row(1, 0.1) + " " + detail], 1, 1)

    def test_cli_reports_both_packet_counters_for_a_multi_update_window(self):
        # One stdin window holds a repeat, an explicit zero, a dropped update
        # with huge counts, and out-of-window noise. The CLI JSON must report
        # both counters exactly and keep the dropped counts out of every stat.
        payload = ("\n".join([
            row(0, 0.1) + packet(9, 9, 9),
            row(1, 0.1) + packet(4, 0, 2),
            row(2, 0.1) + " draws_fresh_checked=1 draws_packet_reused=1"
            " draws_fresh_checked=2 draws_packet_reused=3",
            row(3, 0.9, 1) + packet(99, 99, 99),
            row(4, 0.1) + " draws_fresh_checked=0 draws_packet_reused=0",
            row(5, 0.1) + packet(0, 6, 2),
        ]) + "\n").encode("utf-8")
        result = subprocess.run(cli_command("-", 5), input=payload,
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads(result.stdout)
        self.assertEqual((summary["first"], summary["last"],
                          summary["included"], summary["dropped_frames"]),
                         (1, 5, 4, [3]))
        self.assertEqual(summary["encode_counters"], {
            "draws_fresh_checked": {"samples": 4, "sum": 7, "median": 1.5, "p90": 4},
            "draws_packet_reused": {"samples": 4, "sum": 10, "median": 2.0, "p90": 6},
            "draws_validated": {"samples": 2, "sum": 4, "median": 2.0, "p90": 2}})
        self.assertNotIn("draws_fresh_checked", summary["counters"])
        self.assertNotIn("draws_packet_reused", summary["counters"])

    def test_cli_packet_counters_distinguish_absent_from_explicit_zero(self):
        payload = (row(1, 0.1) + "\n" + row(2, 0.1)
                   + " draws_fresh_checked=0 draws_packet_reused=0\n").encode("utf-8")
        result = subprocess.run(cli_command("-", 2), input=payload,
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        encode = json.loads(result.stdout)["encode_counters"]
        self.assertEqual(encode["draws_fresh_checked"],
                         {"samples": 1, "sum": 0, "median": 0, "p90": 0})
        self.assertEqual(encode["draws_packet_reused"],
                         {"samples": 1, "sum": 0, "median": 0, "p90": 0})

    def test_cli_rejects_negative_or_fractional_packet_counters_without_a_summary(self):
        for detail in ("draws_fresh_checked=-1", "draws_packet_reused=-1",
                       "draws_fresh_checked=1.5", "draws_packet_reused=2.5"):
            with self.subTest(detail=detail):
                result = subprocess.run(cli_command("-"),
                                        input=(row(1, 0.1) + " " + detail + "\n").encode("utf-8"),
                                        capture_output=True, check=False)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(result.stdout, b"")
                # Negatives name the key; fractional values surface as the
                # raw int() error carrying the offending value.
                self.assertTrue(
                    detail.partition("=")[0].encode("utf-8") in result.stderr
                    or detail.partition("=")[2].encode("utf-8") in result.stderr,
                    result.stderr)

    def test_plan_timings_and_offscreen_offer_timings_sum_and_keep_existing_fields(self):
        measured = (
            " renderer_list_ns=1200000 renderer_list_calls=2"
            " mesh_list_ns=2300000 mesh_list_calls=3"
            " renderer_list_plan_ns=400000 renderer_list_plan_calls=7"
            " mesh_list_plan_ns=700000 mesh_list_plan_calls=5"
            " renderer_list_plan_ns=600000 renderer_list_plan_calls=11"
            " mesh_list_plan_ns=800000 mesh_list_plan_calls=8"
            " offscreen_offer_plan=0.002 offscreen_offer_pack_constants=0.003"
            " offscreen_offer_plan=0.004 offscreen_offer_pack_constants=0.005"
        )
        result = summarize([row(1, 0.1) + measured], 1, 1)
        details = result["details_ms"]
        self.assertEqual(details["renderer_list"],
                         {"samples": 1, "sum": 1.2, "median": 1.2, "p90": 1.2})
        self.assertEqual(details["mesh_list"],
                         {"samples": 1, "sum": 2.3, "median": 2.3, "p90": 2.3})
        self.assertEqual(details["renderer_list_plan"],
                         {"samples": 1, "sum": 1, "median": 1, "p90": 1})
        self.assertEqual(details["mesh_list_plan"],
                         {"samples": 1, "sum": 1.5, "median": 1.5, "p90": 1.5})
        self.assertEqual(details["offscreen_offer_plan"]["sum"], 6)
        self.assertEqual(details["offscreen_offer_pack_constants"]["sum"], 8)
        self.assertEqual(result["counters"]["renderer_list_calls"], 2)
        self.assertEqual(result["counters"]["mesh_list_calls"], 3)
        self.assertEqual(result["counters"]["renderer_list_plan_calls"], 18)
        self.assertEqual(result["counters"]["mesh_list_plan_calls"], 13)
        self.assertEqual(result["update_ms"]["sum"], 100)
        self.assertEqual(result["phases_ms"]["scene"]["sum"], 20)

    def test_plan_and_offer_fields_distinguish_absent_from_explicit_zero(self):
        absent = summarize([row(1, 0.1)], 1, 1)
        zero = summarize([row(1, 0.1) +
                          " renderer_list_plan_ns=0 renderer_list_plan_calls=0"
                          " mesh_list_plan_ns=0 mesh_list_plan_calls=0"
                          " offscreen_offer_plan=0 offscreen_offer_pack_constants=0"], 1, 1)
        for name in ("renderer_list_plan", "mesh_list_plan",
                     "offscreen_offer_plan", "offscreen_offer_pack_constants"):
            self.assertNotIn(name, absent["details_ms"])
            self.assertEqual(zero["details_ms"][name]["sum"], 0)
        for name in ("renderer_list_plan_calls", "mesh_list_plan_calls"):
            self.assertNotIn(name, absent["counters"])
            self.assertEqual(zero["counters"][name], 0)

    def test_plan_and_offer_fields_exclude_dropped_updates(self):
        lines = [
            row(1, 0.1) +
            " renderer_list_plan_ns=1000000 mesh_list_plan_ns=2000000"
            " renderer_list_plan_calls=3 mesh_list_plan_calls=4"
            " offscreen_offer_plan=0.005 offscreen_offer_pack_constants=0.006",
            row(2, 0.9, 1) +
            " renderer_list_plan_ns=9000000 mesh_list_plan_ns=8000000"
            " renderer_list_plan_calls=7 mesh_list_plan_calls=6"
            " offscreen_offer_plan=0.009 offscreen_offer_pack_constants=0.008",
            row(3, 0.2),
        ]
        result = summarize(lines, 1, 3)
        self.assertEqual(result["details_ms"]["renderer_list_plan"]["sum"], 1)
        self.assertEqual(result["details_ms"]["mesh_list_plan"]["sum"], 2)
        self.assertEqual(result["details_ms"]["offscreen_offer_plan"]["sum"], 5)
        self.assertEqual(result["details_ms"]["offscreen_offer_pack_constants"]["sum"], 6)
        self.assertEqual(result["counters"]["renderer_list_plan_calls"], 3)
        self.assertEqual(result["counters"]["mesh_list_plan_calls"], 4)
        self.assertEqual(result["elapsed_ms"], 1200)
        self.assertEqual(result["update_ms"]["sum"], 300)

    def test_complete_offer_planning_reports_unattributed_time_per_update(self):
        lines = [
            row(1, 0.1) +
            " offscreen_offer_plan=0.005 renderer_list_plan_ns=1000000"
            " mesh_list_plan_ns=2000000"
            " offscreen_offer_plan=0.004 renderer_list_plan_ns=500000"
            " mesh_list_plan_ns=1500000",
            row(2, 0.9, 1) +
            " offscreen_offer_plan=0.009 renderer_list_plan_ns=3000000"
            " mesh_list_plan_ns=4000000",
            row(3, 0.2) +
            " offscreen_offer_plan=0 renderer_list_plan_ns=0 mesh_list_plan_ns=0",
        ]
        result = summarize(lines, 1, 3)
        details = result["details_ms"]
        self.assertEqual(details["unattributed_list_plan"],
                         {"samples": 2, "sum": 4, "median": 2, "p90": 4})
        self.assertEqual(details["offscreen_offer_plan"]["sum"], 9)
        self.assertEqual(details["renderer_list_plan"]["sum"], 1.5)
        self.assertEqual(details["mesh_list_plan"]["sum"], 3.5)

    def test_unattributed_planning_requires_complete_per_offer_producer_coverage(self):
        old_capture = summarize([row(1, 0.1)], 1, 1)
        partial = summarize([
            row(1, 0.1) + " offscreen_offer_plan=0.005 renderer_list_plan_ns=1000000",
            row(2, 0.2) + " offscreen_offer_plan=0.004 renderer_list_plan_ns=1000000"
            " mesh_list_plan_ns=1000000",
            row(3, 0.3) + " offscreen_offer_plan=0.005"
            " renderer_list_plan_ns=1000000 mesh_list_plan_ns=1000000"
            " offscreen_offer_plan=0.004 renderer_list_plan_ns=1000000",
        ], 1, 3)
        self.assertNotIn("unattributed_list_plan", old_capture["details_ms"])
        self.assertEqual(partial["details_ms"]["unattributed_list_plan"]["samples"], 1)
        self.assertEqual(partial["details_ms"]["unattributed_list_plan"]["sum"], 2)

    def test_over_attribution_allows_only_seconds_rounding_per_offer(self):
        allowed = summarize([
            row(1, 0.1) + " offscreen_offer_plan=0.001"
            " renderer_list_plan_ns=1000500 mesh_list_plan_ns=0"
        ], 1, 1)
        self.assertEqual(allowed["details_ms"]["unattributed_list_plan"]["sum"], 0)
        with self.assertRaisesRegex(ValueError, "planning exceeds offer time"):
            summarize([
                row(1, 0.1) + " offscreen_offer_plan=0.001"
                " renderer_list_plan_ns=1000501 mesh_list_plan_ns=0"
            ], 1, 1)
        with self.assertRaisesRegex(ValueError, "planning exceeds offer time"):
            summarize([
                row(1, 0.1) + " offscreen_offer_plan=0 renderer_list_plan_ns=501"
                " mesh_list_plan_ns=0 offscreen_offer_plan=0"
                " renderer_list_plan_ns=501 mesh_list_plan_ns=0"
            ], 1, 1)

    def test_per_offer_validation_rejects_excess_hidden_by_other_offer_slack(self):
        line = (row(1, 0.1) +
                " offscreen_offer_plan=0.000001 renderer_list_plan_ns=1501"
                " unrelated=7 mesh_list_plan_ns=0"
                " offscreen_offer_plan=0.010 renderer_list_plan_ns=0"
                " unrelated=8 mesh_list_plan_ns=0")
        with self.assertRaisesRegex(ValueError, "planning exceeds offer time"):
            summarize([line], 1, 1)

    def test_per_offer_coverage_rejects_cross_offer_missing_and_duplicate_timers(self):
        line = (row(1, 0.1) +
                " offscreen_offer_plan=0.010 renderer_list_plan_ns=1000"
                " unrelated=7 renderer_list_plan_ns=1000"
                " offscreen_offer_plan=0.010 mesh_list_plan_ns=1000"
                " unrelated=8 mesh_list_plan_ns=1000")
        result = summarize([line], 1, 1)
        self.assertNotIn("unattributed_list_plan", result["details_ms"])

    def test_unpaired_prefix_cannot_inflate_covered_update(self):
        offer = " offscreen_offer_plan=0.001 renderer_list_plan_ns=1 mesh_list_plan_ns=0"
        lines = [row(1, 0.1) + " renderer_list_plan_ns=3" + offer + offer]
        details = summarize(lines, 1, 1)["details_ms"]
        self.assertEqual(details["renderer_list_plan"]["sum"], 0.000005)
        self.assertNotIn("unattributed_list_plan", details)

    def test_read_window_returns_only_measurements(self):
        offer = " offscreen_offer_plan=0.001 renderer_list_plan_ns=1 mesh_list_plan_ns=0"
        rows, _ = read_window([row(1, 0.1) + offer, row(2, 0.1, 1) + offer], 1, 2)
        for update in rows.values():
            self.assertFalse(any(key.startswith("_") for key in update))

    def test_rounding_slack_does_not_reduce_another_offers_residual(self):
        line = (row(1, 0.1) +
                " offscreen_offer_plan=0.000001 renderer_list_plan_ns=1500 mesh_list_plan_ns=0"
                " offscreen_offer_plan=0.000001 renderer_list_plan_ns=0 mesh_list_plan_ns=0")
        self.assertEqual(summarize([line], 1, 1)["details_ms"]["unattributed_list_plan"]["sum"],
                         0.001)

    def test_per_offer_zero_and_repeated_rounding_are_preserved(self):
        zero = summarize([
            row(1, 0.1) +
            " offscreen_offer_plan=0 renderer_list_plan_ns=0"
            " unrelated=7 mesh_list_plan_ns=0"
        ], 1, 1)
        self.assertEqual(zero["details_ms"]["unattributed_list_plan"]["sum"], 0)

        rounded = summarize([
            row(1, 0.1) +
            " offscreen_offer_plan=0.001 renderer_list_plan_ns=1000500"
            " unrelated=7 mesh_list_plan_ns=0"
            " offscreen_offer_plan=0.002 renderer_list_plan_ns=2000500"
            " unrelated=8 mesh_list_plan_ns=0"
        ], 1, 1)
        self.assertEqual(rounded["details_ms"]["unattributed_list_plan"]["sum"], 0)
        self.assertEqual(rounded["details_ms"]["offscreen_offer_plan"]["sum"], 3)
        self.assertEqual(rounded["details_ms"]["renderer_list_plan"]["sum"], 3.001)

    def test_single_offer_accepts_producer_timers_before_the_offer(self):
        result = summarize([
            row(1, 0.1) +
            " renderer_list_plan_ns=1000000 unrelated=7 mesh_list_plan_ns=2000000"
            " offscreen_offer_plan=0.005"
        ], 1, 1)
        self.assertEqual(result["details_ms"]["unattributed_list_plan"]["sum"], 2)

    def test_negative_or_nonfinite_plan_and_offer_fields_fail(self):
        for detail in (
            "renderer_list_plan_ns=-1 mesh_list_plan_ns=0",
            "renderer_list_plan_ns=0 mesh_list_plan_ns=-1",
            "renderer_list_plan_calls=-1 mesh_list_plan_calls=0",
            "renderer_list_plan_calls=0 mesh_list_plan_calls=-1",
            "offscreen_offer_plan=-0.001",
            "offscreen_offer_pack_constants=-0.001",
            "offscreen_offer_plan=nan",
            "offscreen_offer_pack_constants=inf",
            "offscreen_offer_plan=1e305 offscreen_offer_plan=1e305",
        ):
            with self.subTest(detail=detail), self.assertRaises(ValueError):
                summarize([row(1, 0.1) + " " + detail], 1, 1)

    def test_negative_or_malformed_mapper_counters_fail(self):
        for detail in ("renderer_list_ns=-1 renderer_list_calls=0 "
                       "mesh_list_ns=0 mesh_list_calls=0",
                       "renderer_list_ns=0 renderer_list_calls=-1 "
                       "mesh_list_ns=0 mesh_list_calls=0",
                       "renderer_list_ns=1.5 renderer_list_calls=0 "
                       "mesh_list_ns=0 mesh_list_calls=0",
                       "renderer_list_ns=0 renderer_list_calls=0 "
                       "mesh_list_ns=-1 mesh_list_calls=0",
                       "renderer_list_ns=0 renderer_list_calls=0 "
                       "mesh_list_ns=0 mesh_list_calls=-1"):
            with self.subTest(detail=detail), self.assertRaises(ValueError):
                summarize([row(1, 0.1) + " " + detail], 1, 1)

    def test_cpu_viewer_timings_remain_distinct_and_convert_seconds_to_ms(self):
        detail_seconds = {
            "adapt": 0.001,
            "adapter_mapping": 0.002,
            "viewer_render": 0.003,
            "viewer_acquire": 0.004,
            "viewer_offscreen_admit": 0.005,
            "viewer_scene_encode": 0.006,
            "viewer_submit": 0.007,
            "viewer_finish": 0.008,
            "viewer_poll": 0.009,
            "gpu_submit": 0.010,
            "surface_acquire": 0.011,
            "present": 0.012,
        }
        line = row(1, 0.1) + " " + " ".join(
            f"{name}={seconds}" for name, seconds in detail_seconds.items())
        result = summarize([line], 1, 1)
        details = result["details_ms"]
        self.assertEqual({name: values["sum"] for name, values in details.items()
                          if name in detail_seconds},
                         {name: seconds * 1000 for name, seconds in detail_seconds.items()})
        self.assertEqual(result["phases_ms"]["scene"]["sum"], 20)
        self.assertEqual(result["update_ms"]["sum"], 100)

    def test_each_mapper_timer_samples_only_updates_that_include_it(self):
        lines = [row(1, 0.1) + " renderer_list_ns=200 renderer_list_ns=300",
                 row(2, 0.1) + " mesh_list_ns=1000 mesh_list_calls=2",
                 row(3, 0.1) + " renderer_list_calls=1", row(4, 0.1)]
        result = summarize(lines, 1, 4)
        self.assertEqual(result["included"], 4)
        self.assertEqual(result["update_ms"]["sum"], 400)
        self.assertEqual(result["counters"]["renderer_list_calls"], 1)
        self.assertEqual(result["counters"]["mesh_list_calls"], 2)
        for name, ms in (("renderer_list", 0.0005), ("mesh_list", 0.001)):
            self.assertEqual(result["details_ms"][name]["samples"], 1)
            self.assertEqual(result["details_ms"][name]["sum"], ms)

    def test_gaps_duplicates_and_unusable_observations_fail(self):
        for rows in ([row(2, 0.1)], [row(1, 1)] * 2, [row(1, math.nan)],
                     ["[upd] F1 dropped=0 total=1"]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                summarize(rows, 1, 1)
        with self.assertRaisesRegex(ValueError, "incomplete range"):
            summarize([row(1, 0.1), row(3, 0.1)], 1, 3)

    def test_summary_includes_adapter_from_stream_without_buffering(self):
        class Lines:
            def __iter__(self):
                yield adapter_line() + "\n"
                yield row(1, 0.1)

        result = summarize(Lines(), 1, 1)
        self.assertEqual(result["selected_adapter"]["name"], "AMD")
        self.assertEqual(result["selected_adapter"]["status"], "hardware")

    def test_failure_and_missing_adapter_are_returned(self):
        missing = summarize([row(1, 0.1)], 1, 1)
        malformed = summarize(["[gpu] selected_adapter={bad}\n", row(1, 0.1)], 1, 1)
        self.assertEqual(missing["selected_adapter"]["status"], "missing")
        self.assertEqual(malformed["selected_adapter"]["status"], "malformed")

    def test_captured_late_duplicate_adapter_fails_closed(self):
        result = summarize([adapter_line(), row(1, 0.1), adapter_line("Other")], 1, 1)
        self.assertEqual(result["selected_adapter"]["status"], "duplicate")

    def test_ordinary_and_synchronous_builds_are_counted_separately_and_reconcile(self):
        line = (plain_row(1) + offer(False, replayed=2, built=5, eligible=7, disabled=1,
                                     missing_none=1, missing_ordinary=2, effects=3,
                                     stamp_list=6, stamp_list_shape=1, stamp_list_draws=2,
                                     stamp_list_values=3, stamp_world=4) +
                offer(True, replayed=1, built=9, eligible=10, missing_sync=6, stamp_list=2,
                      stamp_list_shape=1, stamp_list_values=1, stamp_globals=1,
                      stamp_state_names=3, stamp_record=4, stamp_draws=5))
        result = summarize([line], 1, 1)
        builds = result["builds"]
        self.assertEqual((builds["ordinary"]["builds"], builds["synchronous"]["builds"]), (1, 1))
        self.assertEqual(builds["ordinary"]["lists_built"], 5)
        self.assertEqual(builds["synchronous"]["lists_built"], 9)
        self.assertEqual(builds["ordinary"]["replay_eligible"], 7)
        self.assertEqual(builds["synchronous"]["replay_missing_sync"], 6)
        self.assertEqual(builds["ordinary"]["replay_missing_sync"], 0)
        self.assertEqual(builds["unclassified"]["builds"], 0)
        for field in ("lists_replayed", "lists_built",
                      *(f"replay_{name}" for name in REPLAY_FIELDS)):
            self.assertEqual(builds["ordinary"][field] + builds["synchronous"][field],
                             builds["total"][field], field)
        total = builds["total"]
        self.assertEqual((total["replay_stamp_list"], total["replay_stamp_list_shape"],
                          total["replay_stamp_list_draws"], total["replay_stamp_list_values"]),
                         (8, 2, 2, 4))
        self.assertEqual(total["replay_stamp_list"],
                         total["replay_stamp_list_shape"] + total["replay_stamp_list_draws"]
                         + total["replay_stamp_list_values"])
        self.assertEqual(builds["total"]["lists_built"], result["counters"]["lists_built"])
        self.assertEqual(builds["total"]["lists_replayed"], result["counters"]["lists_replayed"])

    def test_equal_totals_with_different_splits_give_different_summaries(self):
        mostly_ordinary = [plain_row(1) + offer(False, built=8) + offer(True, built=2)]
        mostly_sync = [plain_row(1) + offer(False, built=2) + offer(True, built=8)]
        first, second = summarize(mostly_ordinary, 1, 1), summarize(mostly_sync, 1, 1)
        self.assertEqual(first["counters"], second["counters"])
        self.assertEqual(first["builds"]["total"], second["builds"]["total"])
        self.assertNotEqual(first["builds"], second["builds"])
        self.assertEqual(first["builds"]["ordinary"]["lists_built"], 8)
        self.assertEqual(second["builds"]["synchronous"]["lists_built"], 8)

    def test_frame_with_several_drains_and_a_final_ordinary_offer_counts_each_build_once(self):
        # Play reports each drain's build in the update row, then repeats the drain rows and
        # one list-runs row per build as separate lines.
        drains = [offer(True, built=4, missing_sync=2), offer(True, built=3, missing_sync=1),
                  offer(True, built=1, missing_sync=1)]
        final = offer(False, built=6, missing_ordinary=5)
        repeats = [f"[drain-phase] f1 drain={number} offscreen_build_metrics ns=0{text}"
                   for number, text in enumerate(drains, 1)]
        repeats += [f"[list-runs] F1 offer0={number} records_planned=1 records_reused=0 "
                    f"draws_planned=1 replay_sync={int(number < 3)} list_runs=-"
                    for number in range(4)]
        lines = [*repeats[:2], plain_row(1) + "".join(drains) + final, *repeats[2:]]
        builds = builds_of(lines)
        self.assertEqual((builds["synchronous"]["builds"], builds["ordinary"]["builds"]), (3, 1))
        self.assertEqual(builds["synchronous"]["lists_built"], 8)
        self.assertEqual(builds["synchronous"]["replay_missing_sync"], 4)
        self.assertEqual(builds["ordinary"]["lists_built"], 6)
        self.assertEqual(builds["ordinary"]["replay_missing_ordinary"], 5)
        self.assertEqual(builds["total"]["builds"], 4)

    def test_builds_are_summed_over_the_window_and_skip_dropped_updates(self):
        lines = [plain_row(1) + offer(False, built=1) + offer(True, built=2),
                 plain_row(2, 0.9, 1) + offer(False, built=100) + offer(True, built=200),
                 plain_row(3) + offer(False, built=4)]
        builds = builds_of(lines, 1, 3)
        self.assertEqual((builds["ordinary"]["builds"], builds["synchronous"]["builds"]), (2, 1))
        self.assertEqual((builds["ordinary"]["lists_built"], builds["synchronous"]["lists_built"]),
                         (5, 2))

    def test_missing_replay_detail_is_distinct_from_zero_misses(self):
        legacy = " offscreen_offer_targets=0.001 lists_replayed=0 lists_built=3 replay_sync=0"
        zero = offer(False, built=3)
        absent = builds_of([plain_row(1) + legacy])["ordinary"]
        explicit = builds_of([plain_row(1) + zero])["ordinary"]
        self.assertEqual(absent["without_replay_detail"], 1)
        self.assertIsNone(absent["replay_missing_sync"])
        self.assertEqual(absent["lists_built"], 3)
        self.assertEqual(explicit["without_replay_detail"], 0)
        self.assertEqual(explicit["replay_missing_sync"], 0)

    def test_kinds_without_any_build_report_no_data_rather_than_zero(self):
        builds = builds_of([plain_row(1) + offer(False, built=1)])
        self.assertEqual(builds["synchronous"]["builds"], 0)
        self.assertIsNone(builds["synchronous"]["lists_built"])
        self.assertIsNone(builds["synchronous"]["replay_eligible"])
        none = builds_of([plain_row(1)])
        self.assertEqual(none["total"]["builds"], 0)
        self.assertIsNone(none["total"]["lists_built"])

    def test_builds_without_a_replay_sync_flag_are_unclassified_not_ordinary(self):
        bare = " offscreen_offer_targets=0.001 lists_replayed=1 lists_built=2"
        builds = builds_of([plain_row(1) + bare + offer(True, built=5)])
        self.assertEqual(builds["unclassified"]["builds"], 1)
        self.assertEqual(builds["unclassified"]["lists_built"], 2)
        self.assertEqual(builds["unclassified"]["without_replay_detail"], 1)
        self.assertEqual(builds["ordinary"]["builds"], 0)
        self.assertEqual(builds["total"]["lists_built"], 7)

    def test_negative_or_invalid_replay_fields_fail(self):
        for bad in (" replay_sync=2", " replay_eligible=-1"):
            with self.assertRaises(ValueError):
                summarize([plain_row(1) + offer(False) + bad], 1, 1)

    def test_cli_prints_the_ordinary_and_synchronous_split(self):
        line = plain_row(1) + offer(False, built=2) + offer(True, built=7, missing_sync=3)
        result = subprocess.run(cli_command("-"), input=(line + "\n").encode("utf-8"),
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        builds = json.loads(result.stdout)["builds"]
        self.assertEqual(builds["synchronous"]["replay_missing_sync"], 3)
        self.assertEqual(builds["ordinary"]["lists_built"], 2)


if __name__ == "__main__":
    unittest.main()
