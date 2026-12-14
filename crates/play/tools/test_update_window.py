import unittest

from update_window import summarize


def row(frame, total, dropped=0):
    return (f"[upd] F{frame} t=1 dropped={dropped} gap=0.01 total={total} "
            "game=0.050 scene=0.020 render=0.020 wait=0.005 other=0.005 "
            "advance=0.080 sync_drain=0.030 lists_replayed=3 lists_replayed=5")


class UpdateWindow(unittest.TestCase):
    def test_window_keeps_inclusive_times_separate_and_counts_each_build(self):
        lines = [row(9, 1), "[advance-phase] f10 scheduler calls=1 ns=2000000",
                 row(10, 0.1), row(11, 0.9, 1), row(12, 0.2), row(13, 1)]
        result = summarize(lines, 10, 12)
        self.assertEqual(result["dropped_frames"], [11])
        self.assertEqual(result["included"], 2)
        self.assertAlmostEqual(result["update_ms"]["sum"], 300)
        self.assertEqual(result["update_ms"]["median"], 150)
        self.assertEqual(result["update_ms"]["p90"], 200)
        self.assertEqual(result["phases_ms"]["game"]["sum"], 100)
        self.assertEqual(result["details_ms"]["sync_drain"]["sum"], 60)
        self.assertEqual(result["host_ms"]["scheduler"]["samples"], 1)
        self.assertEqual(result["host_ms"]["scheduler"]["sum"], 2)
        self.assertEqual(result["counters"]["lists_replayed"], 16)

    def test_gaps_duplicates_and_unusable_observations_fail(self):
        for rows in ([row(2, 0.1)], [row(1, 1)] * 2, [row(1, 1, 2)],
                     [row(1, "nan")], ["[upd] F1 dropped=0 total=1"]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                summarize(rows, 1, 1)


if __name__ == "__main__":
    unittest.main()
