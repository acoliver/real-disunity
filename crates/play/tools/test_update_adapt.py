import unittest

from update_window import summarize


def row(fields=""):
    return ("[upd] F1 t=0.100000 meshes=0 screen=current dropped=0 "
            "gap=0.010000 total=0.100000 game=0.050000 scene=0.020000 "
            "render=0.020000 wait=0.005000 other=0.005000 " + fields)


class UpdateAdapt(unittest.TestCase):
    def test_adapt_timers_sum_and_missing_fields_stay_absent(self):
        absent = summarize([row()], 1, 1)
        detail = (" renderer_list_ns=1200000 mesh_list_ns=2300000"
                  " adapt_register_ns=1000000 adapt_setup_ns=2000000"
                  " adapt_records_ns=7000000 adapt_cull_ns=400000"
                  " adapt_cull_calls=2 adapt_renderers_ns=500000"
                  " adapt_finish_ns=600000")
        measured = summarize([row(detail)], 1, 1)
        for key in ("adapt_register", "adapt_setup", "adapt_records", "adapt_cull",
                    "adapt_renderers", "adapt_finish", "renderer_list", "mesh_list"):
            self.assertIn(key, measured["details_ms"])
        self.assertIn("adapt_cull_calls", measured["counters"])
        self.assertNotIn("adapt_register", absent["details_ms"])
        self.assertNotIn("adapt_cull_calls", absent["counters"])
        details = measured["details_ms"]
        self.assertGreaterEqual(details["adapt_records"]["sum"],
                                details["renderer_list"]["sum"]
                                + details["mesh_list"]["sum"]
                                + details["adapt_cull"]["sum"])
        self.assertEqual(details["adapt_register"]["sum"], 1)
        self.assertEqual(details["adapt_records"]["sum"], 7)
        self.assertEqual(measured["counters"]["adapt_cull_calls"], 2)


if __name__ == "__main__":
    unittest.main()
