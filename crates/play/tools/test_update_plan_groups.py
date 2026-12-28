import unittest

from update_window import fields


def update(details="", dropped=0):
    return ("gap=0 total=0.1 game=0 scene=0 render=0 wait=0 other=0.1 "
            f"dropped={dropped} {details}")


class UpdatePlanGroups(unittest.TestCase):
    def test_complete_group_followed_by_empty_target_is_unattributed_omission(self):
        value = fields(update(
            "offscreen_offer_targets=0.001 offscreen_offer_plan=0.005 "
            "renderer_list_plan_ns=1000000 mesh_list_plan_ns=2000000 "
            "offscreen_offer_targets=0.001"))
        self.assertNotIn("unattributed_list_plan", value)

    def test_plan_and_timers_cannot_cross_target_groups(self):
        for details in (
            "offscreen_offer_targets=0.001 offscreen_offer_plan=0.005 "
            "offscreen_offer_targets=0.001 renderer_list_plan_ns=1000000 "
            "mesh_list_plan_ns=2000000",
            "offscreen_offer_targets=0.001 renderer_list_plan_ns=1000000 "
            "mesh_list_plan_ns=2000000 offscreen_offer_targets=0.001 "
            "offscreen_offer_plan=0.005",
        ):
            with self.subTest(details=details):
                self.assertNotIn("unattributed_list_plan", fields(update(details)))

    def test_complete_target_groups_sum_residuals(self):
        value = fields(update(
            "offscreen_offer_targets=0.001 offscreen_offer_plan=0.005 "
            "renderer_list_plan_ns=1000000 mesh_list_plan_ns=2000000 "
            "offscreen_offer_targets=0.001 offscreen_offer_plan=0.004 "
            "renderer_list_plan_ns=500000 mesh_list_plan_ns=1500000"))
        self.assertEqual(value["unattributed_list_plan"], 4)

    def test_target_marker_is_also_validated_and_summed_as_duration(self):
        value = fields(update("offscreen_offer_targets=0.001 offscreen_offer_targets=0.002"))
        self.assertEqual(value["offscreen_offer_targets"], 3)
        for invalid in ("-0.1", "nan", "inf"):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                fields(update(f"offscreen_offer_targets={invalid}"))

    def test_partial_neighbor_does_not_hide_over_attribution(self):
        empty = "offscreen_offer_targets=0.001 "
        invalid = (empty + "offscreen_offer_plan=0.001 "
                   "renderer_list_plan_ns=1000501 mesh_list_plan_ns=0 ")
        for index, details in enumerate((invalid + empty, empty + invalid)):
            with self.subTest(index=index), self.assertRaisesRegex(
                    ValueError, f"F27 offer0={index}"):
                fields(update(details), frame=27)

    def test_dropped_update_has_no_unattributed_plan(self):
        value = fields(update(
            "offscreen_offer_targets=0.001 offscreen_offer_plan=0.005 "
            "renderer_list_plan_ns=1000000 mesh_list_plan_ns=2000000", dropped=1))
        self.assertNotIn("unattributed_list_plan", value)

    def test_over_attribution_in_complete_group_rejects_with_its_offer_index(self):
        details = (
            "offscreen_offer_targets=0.001 offscreen_offer_plan=0.001 "
            "renderer_list_plan_ns=1000501 mesh_list_plan_ns=0 "
            "offscreen_offer_targets=0.001 offscreen_offer_plan=0.010 "
            "renderer_list_plan_ns=0 mesh_list_plan_ns=0")
        with self.assertRaisesRegex(ValueError, "offer0=0"):
            fields(update(details), frame=27)

    def test_unmarked_single_prefix_still_belongs_to_single_offer(self):
        value = fields(update(
            "renderer_list_plan_ns=1000000 mesh_list_plan_ns=2000000 "
            "offscreen_offer_plan=0.005"))
        self.assertEqual(value["unattributed_list_plan"], 2)

    def test_unmarked_repeated_plans_keep_legacy_per_offer_attribution(self):
        value = fields(update(
            "offscreen_offer_plan=0.005 renderer_list_plan_ns=1000000 "
            "mesh_list_plan_ns=2000000 offscreen_offer_plan=0.004 "
            "renderer_list_plan_ns=500000 mesh_list_plan_ns=1500000"))
        self.assertEqual(value["unattributed_list_plan"], 4)

    def test_unmarked_complete_offer_before_target_is_still_validated(self):
        plan = "offscreen_offer_plan=0.001 "
        timers = "renderer_list_plan_ns=1000501 mesh_list_plan_ns=0 "
        for leading in (plan + timers, timers + plan):
            with self.subTest(leading=leading), self.assertRaisesRegex(ValueError, "F27 offer0=0"):
                fields(update(leading + "offscreen_offer_targets=0"), frame=27)

    def test_unmarked_complete_offer_before_target_does_not_add_residual(self):
        details = ("offscreen_offer_plan=0.005 renderer_list_plan_ns=1000000 "
                   "mesh_list_plan_ns=2000000 offscreen_offer_targets=0.001")
        value = fields(update(details), frame=27)
        self.assertNotIn("unattributed_list_plan", value)


if __name__ == "__main__":
    unittest.main()
