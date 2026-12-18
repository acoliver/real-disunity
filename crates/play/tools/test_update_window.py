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
    return (f'[gpu] selected_adapter={{"name":"{name}",'
            '"device_type":"DiscreteGpu","backend":"Vulkan",'
            '"pid":42,"vendor":4098,"device":29772,'
            '"device_pci_bus_id":"0000:03:00.0",'
            '"driver":"AMD RADV","driver_info":"Mesa 24.1.0"}')


def cli_command(log):
    return [sys.executable, "-B", str(Path(__file__).with_name("update_window.py")),
            log, "1", "1"]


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
        name = "[upd] F1 fake"
        adapter = adapter_line(name)
        for lines in ([adapter, row(1, 0.1)],
                      [adapter.encode("utf-8"), row(1, 0.1).encode("utf-8")]):
            with self.subTest(line_type=type(lines[0])):
                result = summarize(lines, 1, 1)
                self.assertEqual(result["included"], 1)
                self.assertEqual(result["selected_adapter"]["name"], name)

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
        self.assertEqual(result["update_ms"], {"samples": 0, "sum": 0, "median": None, "p90": None})
        for key in ("phases_ms", "details_ms", "host_ms", "counters"):
            self.assertEqual(result[key], {})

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
                    f" passes_begun={passes}")
        lines = [row(1, 0.1) + counters(4, 0, 40, 0, 0, 5),
                 row(2, 0.1) + counters(0, 4, 0, 2, 6, 5),
                 row(3, 0.9, 1) + counters(99, 99, 99, 99, 99, 99),
                 row(4, 0.1) + counters(0, 4, 0, 0, 8, 7)]
        encode = summarize(lines, 1, 4)["encode_counters"]
        self.assertEqual(set(encode), {
            "operations_validated", "operations_reused", "draws_validated",
            "draws_recorded", "bundles_built", "bundles_executed", "passes_begun"})
        self.assertEqual(encode["operations_validated"],
                         {"samples": 3, "sum": 4, "median": 0, "p90": 4})
        self.assertEqual(encode["operations_reused"]["median"], 4)
        self.assertEqual(encode["draws_validated"]["sum"], 12)
        self.assertEqual(encode["draws_recorded"]["sum"], 40)
        self.assertEqual(encode["bundles_built"]["median"], 0)
        self.assertEqual(encode["bundles_executed"]["median"], 6)
        self.assertEqual(encode["passes_begun"]["median"], 5)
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

if __name__ == "__main__":
    unittest.main()
