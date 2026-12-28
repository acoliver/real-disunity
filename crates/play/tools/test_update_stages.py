import unittest

from test_update_window import plain_row
from update_window import summarize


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
