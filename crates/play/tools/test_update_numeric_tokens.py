import subprocess
import unittest

from test_update_window import cli_command, plain_row
from update_window import fields


class UpdateNumericTokens(unittest.TestCase):
    def test_malformed_numeric_measurement_tokens_are_rejected(self):
        for token in ("replay_repacked=0_3", "game_loop=0.00_5", "drains=٣",
                      "offscreen_offer_plan=1e_9999"):
            with self.subTest(token=token), self.assertRaises(ValueError):
                fields(plain_row(1) + " " + token)

    def test_numeric_grammar_keeps_decimal_exponent_and_opaque_fields(self):
        row = fields(plain_row(1) +
                     " game_loop=.5e-1 replay_repacked=3 renderer_list_calls=03 "
                     "custom=0_3 label=٣")
        self.assertEqual(row["game_loop"], 50)
        self.assertEqual(row["build_groups"][0]["replay_repacked"], 3)
        self.assertEqual(row["renderer_list_calls"], 3)

    def test_plan_arithmetic_overflow_is_a_value_error(self):
        with self.assertRaisesRegex(ValueError, "list plan"):
            fields(plain_row(1) + " offscreen_offer_plan=1e305 "
                   "renderer_list_plan_ns=0 mesh_list_plan_ns=0")

    def test_cli_numeric_failures_exit_two_without_json_and_control_succeeds(self):
        for token in ("replay_repacked=0_3", "game_loop=0.00_5"):
            with self.subTest(token=token):
                result = subprocess.run(cli_command("-"), input=plain_row(1) + " " + token,
                                        text=True, capture_output=True)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
        control = subprocess.run(cli_command("-"),
                                 input=plain_row(1) + " game_loop=0.005 drains=3",
                                 text=True, capture_output=True)
        self.assertEqual(control.returncode, 0, control.stderr)
        self.assertIn("\"details_ms\"", control.stdout)
