import json
import subprocess
import unittest

from test_update_window import builds_of, cli_command, offer, plain_row


class RepackedLists(unittest.TestCase):
    def test_only_missing_repack_field_distinguishes_legacy_offer_from_zero(self):
        complete = offer(False, replayed=1, eligible=1)
        legacy = complete.removesuffix(" replay_repacked=0")
        self.assertNotEqual(legacy, complete)
        for group, count, missing in ((legacy, None, 1), (complete, 0, 0)):
            with self.subTest(count=count):
                builds = builds_of([plain_row(1) + group])
                self.assertEqual(builds["ordinary"]["replay_repacked"], count)
                self.assertEqual(builds["total"]["without_replay_detail"], missing)
                self.assertIsNone(builds["synchronous"]["replay_repacked"])

    def test_repacked_lists_are_already_in_replayed_and_eligible_totals(self):
        sync = offer(True, replayed=5, built=1, eligible=6, missing_none=1, repacked=2)
        ordinary = offer(False, replayed=7, eligible=7, repacked=3)
        legacy = ordinary.removesuffix(" replay_repacked=3")
        lines = [plain_row(1) + sync + ordinary,
                 "[drain-phase] f1 drain=1 offscreen_build_metrics ns=0" + sync,
                 plain_row(2, dropped=1) + offer(False, replayed=99, eligible=99, repacked=99),
                 plain_row(3) + legacy]
        result = subprocess.run(cli_command("-", 3), input="\n".join(lines), text=True,
                                capture_output=True, check=True)
        report = json.loads(result.stdout)
        builds = report["builds"]
        self.assertEqual(builds["ordinary"]["replay_repacked"], 3)
        self.assertEqual(builds["synchronous"]["replay_repacked"], 2)
        total = builds["total"]
        self.assertEqual(total["builds"], 3)
        self.assertEqual(total["without_replay_detail"], 1)
        self.assertEqual(total["replay_repacked"], 5)
        self.assertEqual(total["lists_replayed"], 19)
        self.assertEqual(report["counters"]["lists_replayed"], 19)
        self.assertEqual(total["replay_eligible"], 20)
        self.assertEqual(total["lists_built"], 1)
        self.assertEqual(total["replay_missing_none"], 1)

    def test_invalid_repack_count_rejects_the_update_without_json(self):
        for value in ("-1", "1.5", "nan", ""):
            with self.subTest(value=value):
                line = plain_row(1) + offer(False).replace("replay_repacked=0",
                                                          "replay_repacked=" + value)
                result = subprocess.run(cli_command("-"), input=line, text=True, capture_output=True)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
