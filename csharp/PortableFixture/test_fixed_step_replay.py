import importlib.util
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import call, patch


_SPEC = importlib.util.spec_from_file_location(
    "fixed_step_replay", Path(__file__).with_name("fixed-step-replay.py")
)
fixed_step_replay = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(fixed_step_replay)
FRAMES = fixed_step_replay.FRAMES
ARCHIVED_PLAY_LOG_ENV = "FIXED_REPLAY_ARCHIVED_PLAY_LOG"
ZERO_CAMERA_CENSUS = "[gpu] camera renders 0, draws recorded 0, draws left out for want of a pass 0"


def replay_log(*, fixed=True, delay=False, draws=True, startup=True, stale=False,
               clock="correct", final_boundary=True, error=None, refused=0,
               readbacks=True, zero_draws=False, delay_changes_realtime=True, realtime_step=0.125,
               omit_tags=False, terminal_left_out=0):
    lines = ["[startup] fixture runner"]
    if startup:
        lines.append("[fixed-replay] startup realtime=0" if fixed else "[fixed-replay] startup realtime=0.1")
    cumulative_lists = cumulative_draws = cumulative_tags = 0
    cumulative_reads = 0
    for frame in range(FRAMES):
        unscaled = (frame + 1) / 8
        scaled = frame / 16
        realtime = unscaled if fixed else 0.1 + (frame + 1) * realtime_step + (
            4 if delay and delay_changes_realtime and frame >= 3 else 0
        )
        if clock == "stale":
            scaled = unscaled = realtime = 0
        visible = realtime >= 1.5
        sentinel = f"{32 + frame},{80 + frame},{128 + frame},255"
        interior = "255,0,255,255" if visible else sentinel
        if stale:
            interior = "3,5,7,255"
        lines.append(
            f"[fixed-replay] F{frame} realtime={realtime} time={scaled} "
            f"unscaled={unscaled} visible={str(visible)} interior={interior} control={sentinel}"
        )
        if delay and frame == 2:
            lines.append("[fixed-replay] wall-delay requested-ms=4000 elapsed-ms=4000")
        if final_boundary and frame == FRAMES - 1:
            lines.append("[fixed-replay] summary frames=24")
        if visible and draws and not zero_draws:
            cumulative_lists += 1
            cumulative_draws += 1
            cumulative_tags += 1
        lines.append(f"[gpu] report after frame {frame}")
        lines.append(ZERO_CAMERA_CENSUS)
        if error and frame == 7:
            lines.append(f"[gpu] {error}")
        if readbacks:
            cumulative_reads += 1
            lines.append(f"[gpu] pixel reads answered {cumulative_reads}")
        lines.append(
            f"[gpu] draw lists {cumulative_lists}, draws recorded {cumulative_draws}, "
            f"draws left out for want of a pass, texture or channel 0"
        )
        if not omit_tags:
            lines.append(f"[gpu] renderer lists: planned draws with pass tag SRPDefaultUnlit: {cumulative_tags}")
        lines.append(f"[gpu] refused whole: {refused} frames or flushes with 0 records")
    lines.append("[player] ran 24 frames")
    lines.append(ZERO_CAMERA_CENSUS)
    lines.append(f"[gpu] draw lists {cumulative_lists}, draws recorded {cumulative_draws}, draws left out for want of a pass, texture or channel {terminal_left_out}")
    if not omit_tags:
        lines.append(f"[gpu] renderer lists: planned draws with pass tag SRPDefaultUnlit: {cumulative_tags}")
    lines.append(f"[gpu] pixel reads answered {cumulative_reads}")
    lines.append(f"[gpu] refused whole: {refused} frames or flushes with 0 records")
    return "\n".join(lines)


class FixedStepReplayParserTests(unittest.TestCase):
    def assertRejected(self, log, *, fixed=True, require_delay=False):
        with self.assertRaises(AssertionError):
            fixed_step_replay.observations(
                log, "negative", expect_fixed=fixed, require_delay=require_delay
            )

    @unittest.skipUnless(os.environ.get(ARCHIVED_PLAY_LOG_ENV), "set archived log path to enable")
    def test_archived_real_candidate_diagnostic_is_accepted(self):
        log = Path(os.environ[ARCHIVED_PLAY_LOG_ENV]).read_text(encoding="utf-8")
        rows = fixed_step_replay.observations(log, "archived-candidate", expect_fixed=True)
        self.assertEqual([(row["frame"], row["draw_delta"]) for row in rows[11:]],
                         [(frame, 1) for frame in range(11, 24)])
        self.assertEqual([row["interior"] for row in rows[11:]], [(255, 0, 255, 255)] * 13)

    def test_complete_candidate_evidence_is_accepted(self):
        rows = fixed_step_replay.observations(
            replay_log(fixed=True, delay=True), "candidate", expect_fixed=True, require_delay=True
        )
        self.assertEqual(len(rows), FRAMES)
        self.assertEqual([row["unscaled"] for row in rows], [(frame + 1) / 8 for frame in range(FRAMES)])
        self.assertEqual([row["time"] for row in rows], [frame / 16 for frame in range(FRAMES)])

    def test_complete_pristine_run_may_have_no_plain_draws_or_tag_census(self):
        rows = fixed_step_replay.observations(
            replay_log(fixed=False, zero_draws=True, omit_tags=True, realtime_step=0.01),
            "pristine-plain", expect_fixed=False
        )
        self.assertEqual(len(rows), FRAMES)
        self.assertEqual(sum(row["draw_delta"] for row in rows), 0)

    def test_tag_census_is_required_after_any_cumulative_draw(self):
        log = replay_log().replace(
            "[gpu] renderer lists: planned draws with pass tag SRPDefaultUnlit: 1\n",
            "", 1
        )
        self.assertRejected(log)

    def test_native_gpu_diagnostics_are_rejected(self):
        for diagnostic in (
            "errors: queue submission failed",
            "failures: invalid pipeline",
            "pixel reads refused: no staging buffer: 1",
        ):
            with self.subTest(diagnostic=diagnostic):
                self.assertRejected(replay_log(error=diagnostic))

    def test_nonzero_terminal_draws_left_out_are_rejected(self):
        self.assertRejected(replay_log(terminal_left_out=1))

    def test_camera_census_cannot_hide_missing_or_unrelated_draws(self):
        log = replay_log()
        positions = (log.index(ZERO_CAMERA_CENSUS), log.rindex(ZERO_CAMERA_CENSUS))
        for label, position in zip(("F0", "terminal"), positions, strict=True):
            for replacement in (
                "",
                ZERO_CAMERA_CENSUS[:-1] + "1",
                "[gpu] camera renders 1, draws recorded 1, draws left out for want of a pass 0",
            ):
                with self.subTest(block=label, camera_census=replacement):
                    self.assertRejected(log[:position] + replacement
                                        + log[position + len(ZERO_CAMERA_CENSUS):])

    def test_play_final_frame_summary_and_terminal_census_order_is_accepted(self):
        rows = fixed_step_replay.observations(
            replay_log(final_boundary=True), "play-order", expect_fixed=True
        )
        self.assertEqual(rows[-1]["frame"], 23)

    def test_incorrect_native_clock_progression_is_rejected(self):
        self.assertRejected(replay_log(clock="stale"))

    def test_missing_final_boundary_is_rejected(self):
        self.assertRejected(replay_log(final_boundary=False))

    def test_gpu_errors_failures_and_refusals_are_rejected(self):
        for diagnostic in ("ERROR queue submission failed", "draw failure: invalid pipeline"):
            with self.subTest(diagnostic=diagnostic):
                self.assertRejected(replay_log(error=diagnostic))
        self.assertRejected(replay_log(refused=1))
        refused_flush = replay_log().replace(
            "[gpu] report after frame 7", "[gpu] flush 3: whole-frame refusals 1\n[gpu] report after frame 7"
        )
        self.assertRejected(refused_flush)

    def test_managed_exception_fails_even_if_player_completion_is_present(self):
        self.assertRejected(replay_log().replace(
            "[player] ran 24 frames", "[managed] Exception: fixture failed\n[player] ran 24 frames"
        ))

    def test_blit_only_pixels_and_missing_or_stale_readback_are_rejected(self):
        self.assertRejected(replay_log(draws=False))
        self.assertRejected(replay_log(stale=True))
        self.assertRejected(replay_log(readbacks=False))

    def test_missing_startup_and_missing_delay_are_rejected(self):
        self.assertRejected(replay_log(startup=False))
        self.assertRejected(replay_log(delay=False), require_delay=True)

    def test_missing_per_frame_list_census_is_rejected(self):
        log = replay_log().replace(
            "[gpu] draw lists 2, draws recorded 2, draws left out for want of a pass, texture or channel 0\n",
            "",
            1,
        )
        self.assertRejected(log)

    def test_delay_must_be_exactly_once_between_f2_and_f3_and_affect_pristine_clock(self):
        marker = "[fixed-replay] wall-delay requested-ms=4000 elapsed-ms=4000"
        duplicate = replay_log(fixed=False, delay=True).replace(marker, marker + "\n" + marker)
        self.assertRejected(duplicate, fixed=False, require_delay=True)
        misplaced = replay_log(fixed=False, delay=True).replace(marker + "\n", "", 1)
        misplaced = misplaced.replace("[fixed-replay] F2", marker + "\n[fixed-replay] F2", 1)
        self.assertRejected(misplaced, fixed=False, require_delay=True)
        no_realtime_change = replay_log(
            fixed=False, delay=True, delay_changes_realtime=False
        )
        self.assertRejected(no_realtime_change, fixed=False, require_delay=True)

    def test_renderer_list_row_must_follow_its_managed_row_and_previous_header(self):
        log = replay_log()
        row = "[fixed-replay] F12 realtime=1.625 time=0.75 unscaled=1.625 visible=True interior=255,0,255,255 control=44,92,140,255"
        shifted = log.replace(row + "\n[gpu] report after frame 12", "[gpu] report after frame 12\n" + row)
        self.assertRejected(shifted)

    def test_pristine_delay_and_candidate_pairs_are_compared_by_ordered_evidence(self):
        pristine_plain = fixed_step_replay.observations(
            replay_log(fixed=False), "pristine-plain", expect_fixed=False
        )
        pristine_delayed = fixed_step_replay.observations(
            replay_log(fixed=False, delay=True), "pristine-delayed", expect_fixed=False, require_delay=True
        )
        candidate_plain = fixed_step_replay.observations(
            replay_log(), "candidate-plain", expect_fixed=True
        )
        candidate_delayed = fixed_step_replay.observations(
            replay_log(delay=True), "candidate-delayed", expect_fixed=True, require_delay=True
        )
        fixed_step_replay.compare_pairs(pristine_plain, pristine_delayed, candidate_plain, candidate_delayed)
        self.assertTrue(any(row["draw_delta"] for row in candidate_plain))
        with self.assertRaises(AssertionError):
            fixed_step_replay.compare_pairs(
                pristine_plain, pristine_plain, candidate_plain, candidate_delayed
            )

    def test_pristine_difference_before_wall_pause_cannot_qualify(self):
        plain = fixed_step_replay.observations(
            replay_log(fixed=False, realtime_step=0.49), "pristine-plain"
        )
        delayed = fixed_step_replay.observations(
            replay_log(fixed=False, delay=True, realtime_step=0.45),
            "pristine-delayed", require_delay=True,
        )
        self.assertEqual(
            [i for i, (left, right) in enumerate(zip(plain, delayed, strict=True))
             if (left["draw_delta"], left["interior"]) != (right["draw_delta"], right["interior"])],
            [2],
        )
        fixed = fixed_step_replay.observations(replay_log(), "candidate-plain", expect_fixed=True)
        fixed_delayed = fixed_step_replay.observations(
            replay_log(delay=True), "candidate-delayed", expect_fixed=True, require_delay=True
        )
        with self.assertRaisesRegex(AssertionError, "before the wall delay"):
            fixed_step_replay.compare_pairs(plain, delayed, fixed, fixed_delayed)

    def test_synthetic_player_staging_matches_empty_v22_fixture_shape(self):
        scratch = Path(__file__).parent / ".work"
        scratch.mkdir(exist_ok=True)
        try:
            with tempfile.TemporaryDirectory(dir=scratch) as temporary:
                stage = fixed_step_replay.stage_empty_player(Path(temporary))
                manager = (stage / "globalgamemanagers").read_bytes()
                level = (stage / "level0").read_bytes()
        finally:
            scratch.rmdir()
        self.assertEqual(manager, level)
        self.assertEqual(len(manager), 96)
        header = struct.unpack(">8sI4sB3sIQQQ", manager[:48])
        self.assertEqual(header[1], 22)
        self.assertEqual(header[5:], (38, 96, 96, 0))

    def test_failed_player_arm_retains_log_exit_receipt_and_private_profile(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            binary = root / "fake-player"
            binary.write_text(
                "#!/usr/bin/env python3\n"
                "import os\n"
                "print('FIXTURE_ENV_HOME=' + os.environ['HOME'])\n"
                "print('FIXTURE_ENV_TARGET=' + os.environ['CARGO_TARGET_DIR'])\n"
                "print('FIXTURE_ENV_FFI=' + os.environ['DISUNITY_FFI_LIBRARY'])\n"
                "print('FIXTURE_ENV_FIXED=' + os.environ['FIXED_REPLAY_EXPECT_FIXED'])\n"
                "print('FIXTURE_ENV_CARGO=' + os.environ['CARGO'])\n"
                "print('FIXTURE_ENV_DELAY=' + os.environ['FIXED_REPLAY_DELAY_MS'])\n"
                "raise SystemExit(17)\n",
                encoding="utf-8",
            )
            binary.chmod(0o755)
            libraries = root / "libraries"
            libraries.mkdir()
            (libraries / "libworldrunner_disunity_ffi.so").write_bytes(b"ffi")
            (libraries / "libworldrunner_silent_wwise.so").write_bytes(b"audio")
            dotnet = root / "dotnet"
            dotnet.write_bytes(b"sdk host")
            output = root / "output"
            output.mkdir()
            (output / "PortableFixture.dll").write_bytes(b"one shared assembly")
            stage = fixed_step_replay.stage_empty_player(root)
            arm_log, exit_code = fixed_step_replay.run(
                binary, libraries, stage, root, output, "baseline-plain", 0, False, dotnet
            )
            arm = output / "runs/baseline-plain"
            self.assertEqual(exit_code, 17)
            self.assertEqual((output / "baseline-plain.log").read_text(), arm_log)
            self.assertEqual((output / "baseline-plain.exit").read_text(), "17\n")
            self.assertIn(f"FIXTURE_ENV_HOME={arm / 'home'}", arm_log)
            self.assertIn(f"FIXTURE_ENV_TARGET={arm / 'target'}", arm_log)
            self.assertIn(f"FIXTURE_ENV_FFI={libraries / 'libworldrunner_disunity_ffi.so'}", arm_log)
            self.assertIn("FIXTURE_ENV_FIXED=0", arm_log)
            self.assertIn("FIXTURE_ENV_CARGO=/bin/false", arm_log)
            self.assertIn("FIXTURE_ENV_DELAY=0", arm_log)
            self.assertEqual(
                (arm / "synthetic-empty-player_Data/Managed/PortableFixture.dll").read_bytes(),
                (output / "PortableFixture.dll").read_bytes(),
            )

    def test_cli_refuses_existing_output_without_touching_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / "existing"
            output.mkdir()
            marker = output / "keep"
            marker.write_text("untouched", encoding="utf-8")
            command = [
                sys.executable, str(Path(__file__).with_name("fixed-step-replay.py")),
                "--baseline", "/pinned/baseline", "--candidate", "/pinned/candidate",
                "--baseline-libraries", "/pinned/base-libs", "--candidate-libraries", "/pinned/candidate-libs",
                "--baseline-workspace", "/pinned/base-src", "--candidate-workspace", "/pinned/candidate-src",
                "--fixture-source", "/pinned/fixture-src", "--engine-reference", "/pinned/engine.dll",
                "--dotnet", "/pinned/dotnet", "--output", str(output),
            ]
            result = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("private SDK homes are not prepared", result.stderr)
            self.assertEqual(marker.read_text(encoding="utf-8"), "untouched")

    def test_prepared_cli_dispatches_four_arms_to_the_pinned_workspaces(self):
        replay = fixed_step_replay
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            flags = {name: root / name for name in (
                "baseline", "candidate", "baseline-libraries", "candidate-libraries",
                "baseline-workspace", "candidate-workspace", "fixture-source", "engine-reference", "dotnet",
            )}
            args = ["fixed-step-replay.py", "--output", str(root)]
            for name, path in flags.items():
                args.extend((f"--{name}", str(path)))
            stage = root / "staged"

            def arm_output(_binary, _libraries, _stage, _workspace, _output, _name, delay, fixed, _dotnet):
                return replay_log(fixed=fixed, delay=bool(delay), realtime_step=0.01), 0

            with (patch.object(sys, "argv", args), patch.object(replay, "validate_sdk_homes"),
                  patch.object(replay, "stage_empty_player", return_value=stage),
                  patch.object(replay, "build_fixture"), patch.object(replay, "run", side_effect=arm_output) as run):
                replay.main()

            self.assertEqual(run.call_args_list, [
                call(flags[pin], flags[f"{pin}-libraries"], stage, flags[f"{pin}-workspace"],
                     root, f"{pin}-{variant}", delay, pin == "candidate", flags["dotnet"])
                for pin in ("baseline", "candidate")
                for variant, delay in (("plain", 0), ("delayed", replay.DELAY_MS))
            ])

    def test_sdk_prepare_uses_five_distinct_real_cli_homes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            calls = root / "output/calls.jsonl"
            dotnet = root / "dotnet"
            dotnet.write_text(
                "#!/usr/bin/env python3\nimport json, os, sys\nfrom pathlib import Path\n"
                "home = Path(os.environ['DOTNET_CLI_HOME'])\n"
                "with open(home.parents[1] / 'calls.jsonl', 'a') as f: f.write(json.dumps([sys.argv[1:], str(home)]) + '\\n')\n"
                "(home / '.dotnet').mkdir(exist_ok=True)\n"
                "(home / '.dotnet' / '8.0.dotnetFirstUseSentinel').write_text('sdk')\n",
                encoding="utf-8",
            )
            dotnet.chmod(0o755)
            fixed_step_replay.prepare_sdk_homes(root / "output", dotnet)
            records = [json.loads(line) for line in calls.read_text().splitlines()]
            homes = [Path(record[1]) for record in records]
            self.assertEqual(len(records), 5)
            self.assertEqual({tuple(record[0]) for record in records}, {("build", "--version")})
            self.assertEqual(len(set(homes)), 5)
            self.assertTrue(all(home.is_relative_to(root / "output") for home in homes))

    def test_sdk_init_failure_stops_before_any_fixture_or_play_launch(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            calls = root / "output/calls"
            dotnet = root / "dotnet"
            dotnet.write_text(
                "#!/usr/bin/env python3\nimport os, sys\nfrom pathlib import Path\n"
                "home = Path(os.environ['HOME'])\n"
                "with open(home.parents[1] / 'calls', 'a') as f: f.write(str(home) + '\\n')\n"
                "if os.environ['DOTNET_CLI_HOME'].endswith('candidate-delayed'):\n"
                " print('init failed', file=sys.stderr); raise SystemExit(9)\n"
                "(home / '.dotnet').mkdir(exist_ok=True)\n"
                "(home / '.dotnet' / '8.0.dotnetFirstUseSentinel').write_text('sdk')\n",
                encoding="utf-8",
            )
            dotnet.chmod(0o755)
            output = root / "output"
            with self.assertRaisesRegex(RuntimeError, "SDK CLI home initialization failed"):
                fixed_step_replay.prepare_sdk_homes(output, dotnet)
            self.assertEqual(len(calls.read_text().splitlines()), 5)
            self.assertFalse((output / "managed-build.log").exists())
            self.assertFalse((output / "sdk-homes/candidate-delayed/.dotnet").exists())

    def test_prepared_cli_home_is_wired_to_fixture_and_player(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            dotnet = root / "dotnet"
            dotnet.write_text(
                "#!/usr/bin/env python3\nimport json, os\nfrom pathlib import Path\n"
                "Path(os.environ['HOME'], 'envcapture.json').write_text(json.dumps([os.environ['HOME'], os.environ['DOTNET_CLI_HOME']]))\n",
                encoding="utf-8",
            )
            dotnet.chmod(0o755)
            source = root / "source"
            (source / "csharp/PortableFixture").mkdir(parents=True)
            (source / "csharp/PortableFixture/FixedStepReplayFixture.cs").write_text("// fixture\n")
            engine = root / "engine.dll"
            engine.write_bytes(b"engine")
            output = root / "output"
            cli_home = output / "sdk-homes/fixture"
            cli_home.mkdir(parents=True)
            fixed_step_replay.build_fixture(source, engine, output, dotnet, cli_home)
            self.assertEqual(json.loads((cli_home / "envcapture.json").read_text()), [str(cli_home), str(cli_home)])

            arm = output / "runs/candidate-plain"
            arm.mkdir(parents=True)
            libraries = root / "libraries"
            libraries.mkdir()
            (libraries / "libworldrunner_silent_wwise.so").write_bytes(b"audio")
            stage = root / "stage"
            stage.mkdir()
            for name in ("globalgamemanagers", "level0"):
                (stage / name).write_bytes(b"stage")
            binary = libraries / "player"
            binary.write_bytes(b"player")
            icd = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
            if not icd.exists():
                self.skipTest("lavapipe ICD is unavailable")
            misplaced = root / "another-player"
            misplaced.write_bytes(b"player")
            with self.assertRaisesRegex(ValueError, "beside the candidate"):
                fixed_step_replay._player_environment(
                    misplaced, libraries, stage, arm, True, 0, dotnet,
                    sdk_home=output / "sdk-homes/candidate-plain",
                )
            environment = fixed_step_replay._player_environment(
                binary, libraries, stage, arm, True, 0, dotnet,
                sdk_home=output / "sdk-homes/candidate-plain",
            )
            self.assertNotIn("DISUNITY_FFI_LIBRARY", environment)
            self.assertEqual(environment["DOTNET_CLI_HOME"], str(output / "sdk-homes/candidate-plain"))


if __name__ == "__main__":
    unittest.main()
