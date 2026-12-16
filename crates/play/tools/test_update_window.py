import json
import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from update_window import summarize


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
