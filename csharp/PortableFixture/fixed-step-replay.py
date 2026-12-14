#!/usr/bin/env python3
"""Compare fixed-step renderer-list delivery with pristine wall-time behavior."""

import argparse
import math
import os
import re
import shutil
import struct
import subprocess
from pathlib import Path
from xml.sax.saxutils import quoteattr

FRAMES = 24
THRESHOLD = 1.5
DELAY_MS = 4000
DELAY_AFTER_FRAME = 2
DRAW_PIXEL = (255, 0, 255, 255)
SDK_HOME_NAMES = (
    "fixture",
    "baseline-plain",
    "baseline-delayed",
    "candidate-plain",
    "candidate-delayed",
)
STARTUP = re.compile(r"^\[fixed-replay\] startup realtime=([0-9.eE+-]+)$", re.MULTILINE)
UPDATE = re.compile(
    r"^\[fixed-replay\] F(\d+) realtime=([0-9.eE+-]+) time=([0-9.eE+-]+) "
    r"unscaled=([0-9.eE+-]+) visible=(True|False) interior=([0-9,]+) control=([0-9,]+)$",
    re.MULTILINE,
)
REPORT = re.compile(r"^\[gpu\] report after frame (\d+)$", re.MULTILINE)
SUMMARY = re.compile(r"^\[fixed-replay\] summary frames=24$", re.MULTILINE)
PLAYER_DONE = re.compile(r"^\[player\] ran 24 frames$", re.MULTILINE)
CAMERA_TOTALS = re.compile(
    r"^\[gpu\] camera renders (\d+), draws recorded (\d+), draws left out for want of a pass (\d+)$",
    re.MULTILINE,
)
LIST_TOTALS = re.compile(
    r"^\[gpu\] draw lists (\d+), draws recorded (\d+), "
    r"draws left out for want of a pass, texture or channel (\d+)$", re.MULTILINE
)
TAG_TOTAL = re.compile(
    r"^\[gpu\] renderer lists: planned draws with pass tag SRPDefaultUnlit: (\d+)$",
    re.MULTILINE,
)
READBACK_TOTAL = re.compile(r"^\[gpu\] pixel reads answered (\d+)$", re.MULTILINE)
REFUSAL_TOTAL = re.compile(r"^\[gpu\] refused whole: (\d+) frames or flushes with 0 records$", re.MULTILINE)
REFUSAL_DETAIL = re.compile(r"^\[gpu\].*whole-frame refusals (\d+)\b", re.MULTILINE)
DELAY = re.compile(r"^\[fixed-replay\] wall-delay requested-ms=4000 elapsed-ms=(\d+)$", re.MULTILINE)
GPU_FAILURE = re.compile(
    r"^\[(?:gpu|player)\].*\b(?:errors?|failed|failures?|omitted|skipped|pixel reads refused)\b",
    re.IGNORECASE | re.MULTILINE,
)
MANAGED_EXCEPTION = re.compile(
    r"(?:\bmanaged exception\b|\bscript exception\b|\bException(?::|\b)|\b[A-Za-z_][A-Za-z0-9_.]*Exception(?::|\b))",
    re.IGNORECASE,
)


def _pixel(value: str, label: str) -> tuple[int, int, int, int]:
    try:
        parts = tuple(int(channel) for channel in value.split(","))
    except ValueError as error:
        raise AssertionError(f"invalid {label} RGBA bytes: {value}") from error
    if len(parts) != 4 or any(channel < 0 or channel > 255 for channel in parts):
        raise AssertionError(f"invalid {label} RGBA bytes: {value}")
    return parts


def _finite(value: str, label: str) -> float:
    result = float(value)
    if not math.isfinite(result):
        raise AssertionError(f"{label} is not finite: {value}")
    return result


def _sentinel(frame: int) -> tuple[int, int, int, int]:
    """The cleared-target readback the fixture writes while the camera is hidden."""
    return (32 + frame, 80 + frame, 128 + frame, 255)


def _cumulative(block: str, pattern: re.Pattern, label: str, name: str, frame: int) -> int:
    matches = list(pattern.finditer(block))
    if len(matches) != 1:
        raise AssertionError(f"{name} F{frame}: expected one {label} reading, found {len(matches)}")
    return int(matches[0].group(1))


def _check_camera_census(block: str, name: str, stage: str) -> None:
    matches = CAMERA_TOTALS.findall(block)
    if len(matches) != 1 or any(map(int, matches[0])):
        raise AssertionError(f"{name} {stage}: expected no camera renders, draws or omissions; got {matches}")


def _report_counts(log: str, name: str, rows: list[dict]) -> None:
    markers = list(REPORT.finditer(log))
    if [int(marker.group(1)) for marker in markers] != list(range(FRAMES)):
        raise AssertionError(f"{name}: expected ordered per-frame GPU reports")
    row_matches = list(UPDATE.finditer(log))
    if any(not row_matches[frame].end() < markers[frame].start() for frame in range(FRAMES)):
        raise AssertionError(f"{name}: each managed row must precede its matching report")
    if any(markers[frame - 1].start() >= row_matches[frame].start() for frame in range(1, FRAMES)):
        raise AssertionError(f"{name}: each managed row must follow the previous report header")

    previous_lists = previous_draws = previous_tags = previous_reads = 0
    for frame, marker in enumerate(markers):
        terminal = PLAYER_DONE.search(log, marker.end()) if frame == FRAMES - 1 else None
        end = terminal.start() if terminal else (markers[frame + 1].start() if frame + 1 < FRAMES else len(log))
        block = log[marker.end():end]
        _check_camera_census(block, name, f"F{frame}")
        lists = _cumulative(block, LIST_TOTALS, "renderer-list census", name, frame)
        draws = int(LIST_TOTALS.search(block).group(2))
        left_out = int(LIST_TOTALS.search(block).group(3))
        tag_matches = list(TAG_TOTAL.finditer(block))
        if len(tag_matches) > 1:
            raise AssertionError(f"{name} F{frame}: duplicate tagged renderer-list census")
        if not tag_matches and draws > 0:
            raise AssertionError(f"{name} F{frame}: missing tagged renderer-list census after draws")
        tags = int(tag_matches[0].group(1)) if tag_matches else previous_tags
        reads = _cumulative(block, READBACK_TOTAL, "pixel-read census", name, frame)
        refused = _cumulative(block, REFUSAL_TOTAL, "whole-flush refusal census", name, frame)
        visible = rows[frame]["visible"]
        expected_draw = int(visible)
        deltas = (lists - previous_lists, draws - previous_draws, tags - previous_tags, reads - previous_reads)
        if deltas != (expected_draw, expected_draw, expected_draw, 1):
            raise AssertionError(f"{name} F{frame}: renderer/readback deltas {deltas}, expected {(expected_draw, expected_draw, expected_draw, 1)}")
        if left_out != 0 or refused != 0:
            raise AssertionError(f"{name} F{frame}: GPU omitted {left_out} draws or refused {refused} flushes")
        rows[frame]["draw_delta"] = draws - previous_draws
        rows[frame]["tag_delta"] = tags - previous_tags
        previous_lists, previous_draws, previous_tags, previous_reads = lists, draws, tags, reads

    completion = list(PLAYER_DONE.finditer(log))
    if len(completion) != 1 or completion[0].start() <= markers[-1].end():
        raise AssertionError(f"{name}: missing terminal player completion after F23 report")
    tail = log[completion[0].end():]
    _check_camera_census(tail, name, "terminal")
    terminal_lists = list(LIST_TOTALS.finditer(tail))
    if len(terminal_lists) != 1 or int(terminal_lists[0].group(2)) != previous_draws:
        raise AssertionError(f"{name}: terminal recorded draw count does not match per-frame totals")
    terminal_left_out = int(terminal_lists[0].group(3))
    if terminal_left_out != 0:
        raise AssertionError(f"{name}: terminal GPU census left out {terminal_left_out} draws")
    terminal_tags = list(TAG_TOTAL.finditer(tail))
    if len(terminal_tags) > 1 or (not terminal_tags and previous_draws > 0):
        raise AssertionError(f"{name}: missing or duplicate terminal tagged-list census")
    terminal_tag_count = int(terminal_tags[0].group(1)) if terminal_tags else previous_tags
    terminal_values = (
        int(terminal_lists[0].group(1)),
        terminal_tag_count,
        _cumulative(tail, READBACK_TOTAL, "terminal pixel-read census", name, FRAMES),
        _cumulative(tail, REFUSAL_TOTAL, "terminal refusal census", name, FRAMES),
    )
    if terminal_values != (previous_lists, previous_tags, FRAMES, 0):
        raise AssertionError(f"{name}: terminal census {terminal_values} does not match per-frame totals")


def observations(log: str, name: str, *, expect_fixed: bool = False, require_delay: bool = False) -> list[dict]:
    if MANAGED_EXCEPTION.search(log):
        raise AssertionError(f"{name}: managed exception was logged")
    if GPU_FAILURE.search(log):
        raise AssertionError(f"{name}: GPU/player error, failure or omission was logged")
    if any(int(match.group(1)) != 0 for match in REFUSAL_DETAIL.finditer(log)):
        raise AssertionError(f"{name}: a GPU flush refused whole-frame work")
    startup = list(STARTUP.finditer(log))
    if len(startup) != 1:
        raise AssertionError(f"{name}: expected exactly one startup realtime observation, found {len(startup)}")
    startup_time = _finite(startup[0].group(1), f"{name} startup realtime")
    if expect_fixed and startup_time != 0:
        raise AssertionError(f"{name}: fixed startup realtime was {startup_time}, expected zero")
    if not expect_fixed and startup_time <= 0:
        raise AssertionError(f"{name}: pristine startup realtime was {startup_time}, expected wall time")

    matches = list(UPDATE.finditer(log))
    if len(matches) != FRAMES or [int(match.group(1)) for match in matches] != list(range(FRAMES)):
        raise AssertionError(f"{name}: expected the 24 ordered managed updates")
    reports = list(REPORT.finditer(log))
    if len(reports) != FRAMES:
        raise AssertionError(f"{name}: expected 24 GPU report headers")
    if not startup[0].start() < matches[0].start() < reports[0].start():
        raise AssertionError(f"{name}: startup/F0/report order is invalid")
    summaries = list(SUMMARY.finditer(log))
    if len(summaries) != 1 or not matches[-1].end() < summaries[0].start() < reports[-1].start():
        raise AssertionError(f"{name}: F23 managed summary must precede its GPU report")

    rows = []
    realtime_values = [startup_time]
    for frame, match in enumerate(matches):
        realtime = _finite(match.group(2), f"{name} F{frame} realtime")
        time = _finite(match.group(3), f"{name} F{frame} scaled time")
        unscaled = _finite(match.group(4), f"{name} F{frame} unscaled time")
        if unscaled != (frame + 1) / 8 or time != frame / 16:
            raise AssertionError(f"{name} F{frame}: scaled/unscaled clocks are {time}/{unscaled}")
        if expect_fixed and realtime != unscaled:
            raise AssertionError(f"{name} F{frame}: fixed realtime {realtime} differs from unscaled {unscaled}")
        if not expect_fixed and realtime <= realtime_values[-1]:
            raise AssertionError(f"{name} F{frame}: pristine realtime is not monotonic")
        realtime_values.append(realtime)
        visible = match.group(5) == "True"
        if visible != (realtime >= THRESHOLD):
            raise AssertionError(f"{name} F{frame}: camera visibility did not follow realtime")
        sentinel = _sentinel(frame)
        interior = _pixel(match.group(6), f"{name} F{frame} interior")
        control = _pixel(match.group(7), f"{name} F{frame} control")
        if interior != (DRAW_PIXEL if visible else sentinel) or control != sentinel:
            raise AssertionError(f"{name} F{frame}: stale or unexpected readback pixels {interior}, {control}")
        rows.append({"frame": frame, "realtime": realtime, "time": time, "unscaled": unscaled,
                     "visible": visible, "interior": interior, "control": control})

    _report_counts(log, name, rows)
    delays = list(DELAY.finditer(log))
    if require_delay:
        if len(delays) != 1 or int(delays[0].group(1)) < DELAY_MS:
            raise AssertionError(f"{name}: the requested wall delay was not measured exactly once")
        if not matches[DELAY_AFTER_FRAME].end() < delays[0].start() < delays[0].end() < matches[DELAY_AFTER_FRAME + 1].start():
            raise AssertionError(
                f"{name}: wall sleep did not occur between F{DELAY_AFTER_FRAME} and F{DELAY_AFTER_FRAME + 1}"
            )
        if not expect_fixed and rows[DELAY_AFTER_FRAME + 1]["realtime"] - rows[DELAY_AFTER_FRAME]["realtime"] < int(delays[0].group(1)) / 1000:
            raise AssertionError(f"{name}: measured delay is absent from pristine realtime")
    elif delays:
        raise AssertionError(f"{name}: unexpected wall delay in the plain run")
    return rows


def compare_pairs(pristine_plain: list[dict], pristine_delayed: list[dict],
                  candidate_plain: list[dict], candidate_delayed: list[dict]) -> None:
    if any(len(rows) != FRAMES for rows in (pristine_plain, pristine_delayed, candidate_plain, candidate_delayed)):
        raise AssertionError("paired replay needs 24 rows from each arm")
    evidence = lambda row: (row["draw_delta"], row["tag_delta"], row["visible"], row["interior"], row["control"])
    for frame in range(DELAY_AFTER_FRAME + 1):
        if evidence(pristine_plain[frame]) != evidence(pristine_delayed[frame]):
            raise AssertionError(
                f"pristine arms already differ at F{frame}, before the wall delay"
            )
    if not any(
        delayed["draw_delta"] > 0 and delayed["interior"] == DRAW_PIXEL
        and plain["draw_delta"] == 0 and plain["interior"] == _sentinel(plain["frame"])
        for plain, delayed in zip(pristine_plain[DELAY_AFTER_FRAME + 1:],
                                  pristine_delayed[DELAY_AFTER_FRAME + 1:], strict=True)
    ):
        raise AssertionError(
            "pristine wall delay never showed a post-delay frame where the delayed arm "
            f"had authored draws and magenta pixels while the plain arm stayed cleared"
        )
    candidate_pixels = lambda result: tuple((row["visible"], row["interior"], row["control"]) for row in result)
    if candidate_pixels(candidate_plain) != candidate_pixels(candidate_delayed):
        raise AssertionError("candidate ordered pixel results changed under wall delay")
    candidate_lists = lambda result: tuple((row["draw_delta"], row["tag_delta"]) for row in result)
    if candidate_lists(candidate_plain) != candidate_lists(candidate_delayed):
        raise AssertionError("candidate ordered renderer-list deliveries changed under wall delay")
    if any(sum(row["draw_delta"] > 0 for row in result) < 2
           for result in (candidate_plain, candidate_delayed)):
        raise AssertionError("each candidate arm needs multiple positive renderer-list draws")


def _player_environment(binary: Path, libraries: Path, stage: Path, arm: Path, fixed: bool, delay: int,
                        dotnet: Path, *, sdk_home: Path) -> dict[str, str]:
    # Only the pinned wall-clock baseline predates the single-image player.
    if fixed and binary.resolve().parent != libraries.resolve():
        raise ValueError("plugin libraries must be beside the candidate player")
    ffi = libraries / "libworldrunner_disunity_ffi.so"
    audio = libraries / "libworldrunner_silent_wwise.so"
    icd = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
    inputs = [binary, audio, dotnet, icd, stage / "globalgamemanagers", stage / "level0"]
    if not fixed:
        inputs.append(ffi)
    for required in inputs:
        if not required.is_file() or not os.access(required, os.R_OK):
            raise FileNotFoundError(f"missing pinned replay input: {required}")
    home = arm / "home"
    runtime = arm / "runtime"
    temporary = arm / "tmp"
    target = arm / "target"
    for path in (home, runtime, temporary, target):
        path.mkdir(parents=True, exist_ok=True)
    env = {key: value for key, value in os.environ.items()
           if key in ("LANG", "LOGNAME", "USER") or key.startswith("LC_")}
    env.update(
        HOME=str(home), PATH=f"{dotnet.parent}:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        CARGO="/bin/false", CARGO_TARGET_DIR=str(target),
        DOTNET_ROOT=str(dotnet.parent), DOTNET_HOST_PATH=str(dotnet), DOTNET_CLI_HOME=str(sdk_home),
        DOTNET_CLI_TELEMETRY_OPTOUT="1", DOTNET_NOLOGO="1", DOTNET_PerfMapEnabled="0",
        VK_DRIVER_FILES=str(icd),
        WGPU_BACKEND="vulkan", XDG_RUNTIME_DIR=str(runtime), TMPDIR=str(temporary),
        DOTNET_CLI_USE_MSBUILD_SERVER="0", MSBUILDDISABLENODEREUSE="1", UseSharedCompilation="false",
        FIXED_REPLAY_EXPECT_FIXED="1" if fixed else "0", FIXED_REPLAY_DELAY_MS=str(delay),
    )
    if not fixed:
        env["DISUNITY_FFI_LIBRARY"] = str(ffi)
    env.update(_offline_restore(sdk_home))
    return env


def stage_empty_player(root: Path) -> Path:
    stage = root / "synthetic-empty-player"
    (stage / "Managed").mkdir(parents=True, exist_ok=True)
    metadata = bytearray(b"6000.3.15f1\0")
    metadata.extend(struct.pack("<iBiiiii", 19, 0, 0, 0, 0, 0, 0))
    metadata.extend(b"\0")
    data_offset = (48 + len(metadata) + 15) & ~15
    header = struct.pack(
        ">8sI4sB3sIQQQ", bytes(8), 22, bytes(4), 0, bytes(3), len(metadata), data_offset, data_offset, 0
    )
    empty_file = header + metadata + bytes(data_offset - len(header) - len(metadata))
    for filename in ("globalgamemanagers", "level0"):
        (stage / filename).write_bytes(empty_file)
    return stage


def run(binary: Path, libraries: Path, stage: Path, workspace: Path, output: Path, name: str,
        delay: int, fixed: bool, dotnet: Path) -> tuple[str, int]:
    arm = output / "runs" / name
    arm.mkdir(parents=True)
    data = arm / "synthetic-empty-player_Data"
    shutil.copytree(stage, data)
    assembly = output / "PortableFixture.dll"
    shutil.copy2(assembly, data / "Managed/PortableFixture.dll")
    if (data / "Managed/PortableFixture.dll").read_bytes() != assembly.read_bytes():
        raise AssertionError(f"{name}: managed fixture bytes differ from shared assembly")
    (data / "ScriptingAssemblies.json").write_text(
        '{"names":["PortableFixture.dll"],"types":[16]}\n', encoding="utf-8"
    )
    (data / "RuntimeInitializeOnLoads.json").write_text(
        '{"root":[{"assemblyName":"PortableFixture","nameSpace":"PortableFixture",'
        '"className":"FixedStepReplayFixture","methodName":"Install","loadTypes":0}]}\n',
        encoding="utf-8"
    )
    env = _player_environment(
        binary, libraries, data, arm, fixed, delay, dotnet,
        sdk_home=output / "sdk-homes" / name,
    )
    log = output / f"{name}.log"
    receipt = output / f"{name}.exit"
    try:
        result = subprocess.run(
            [str(binary), "--player", str(data), "--frames", str(FRAMES), "--fixed-dt", "250", "--report-each-frame"],
            cwd=workspace, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=False,
        )
    except OSError as error:
        log.write_text(f"player launch failed: {error}\n", encoding="utf-8")
        receipt.write_text(f"not-started: {error}\n", encoding="utf-8")
        return log.read_text(encoding="utf-8"), 127
    log.write_text(result.stdout, encoding="utf-8")
    receipt.write_text(f"{result.returncode}\n", encoding="ascii")
    return result.stdout, result.returncode


def _sdk_home(output: Path, name: str) -> Path:
    if name not in SDK_HOME_NAMES:
        raise ValueError(f"unknown SDK home: {name}")
    return output / "sdk-homes" / name


def _has_sdk_first_use_sentinel(sdk_home: Path) -> bool:
    state = sdk_home / ".dotnet"
    return state.is_dir() and any(state.glob("*.dotnetFirstUseSentinel"))


def _offline_restore(sdk_home: Path) -> dict[str, str]:
    output = sdk_home.parent.parent
    return {"NUGET_PACKAGES": str(output / "packages"),
            "RestoreSources": str(output / "offline-feed"), "NuGetAudit": "false"}


def _sdk_environment(sdk_home: Path, temporary: Path, dotnet: Path) -> dict[str, str]:
    return {
        "HOME": str(sdk_home), "TMPDIR": str(temporary),
        "DOTNET_CLI_HOME": str(sdk_home),
        "PATH": f"{dotnet.parent}:/usr/local/bin:/usr/bin:/bin",
        "DOTNET_ROOT": str(dotnet.parent), "DOTNET_CLI_TELEMETRY_OPTOUT": "1",
        "DOTNET_NOLOGO": "1", **_offline_restore(sdk_home),
    }


def prepare_sdk_homes(output: Path, dotnet: Path) -> None:
    if output.exists():
        raise ValueError(f"SDK preparation output must not exist: {output}")
    output.mkdir(parents=True, mode=0o700)
    for name in SDK_HOME_NAMES:
        sdk_home = _sdk_home(output, name)
        temporary = sdk_home / "tmp"
        temporary.mkdir(parents=True, mode=0o700)
        result = subprocess.run(
            [str(dotnet), "build", "--version"], cwd=temporary,
            env=_sdk_environment(sdk_home, temporary, dotnet),
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=False,
        )
        if result.returncode:
            raise RuntimeError(
                f"SDK CLI home initialization failed for {name} (exit {result.returncode}):\n"
                f"{result.stdout}"
            )
        if not _has_sdk_first_use_sentinel(sdk_home):
            raise RuntimeError(f"SDK first-use call did not initialize private home for {name}")


def validate_sdk_homes(output: Path) -> None:
    homes = [_sdk_home(output, name) for name in SDK_HOME_NAMES]
    if any(home.is_symlink() for home in homes) or len({home.resolve() for home in homes}) != len(homes):
        raise ValueError("each replay lane requires a distinct private SDK home")
    missing = [str(home) for home in homes if not _has_sdk_first_use_sentinel(home)]
    if missing:
        raise RuntimeError("private SDK homes are not prepared: " + ", ".join(missing))


def build_fixture(fixture_source: Path, engine_reference: Path, output: Path,
                  dotnet: Path, sdk_home: Path) -> None:
    source = (fixture_source / "csharp/PortableFixture/FixedStepReplayFixture.cs").resolve()
    project = output / "fixture-build/PortableFixture.csproj"
    project.parent.mkdir(parents=True)
    project.write_text(
        '<Project Sdk="Microsoft.NET.Sdk">'
        '<PropertyGroup><TargetFramework>net8.0</TargetFramework>'
        '<AssemblyName>PortableFixture</AssemblyName><ImplicitUsings>enable</ImplicitUsings>'
        '<Nullable>enable</Nullable><TreatWarningsAsErrors>true</TreatWarningsAsErrors>'
        '<EnableDefaultCompileItems>false</EnableDefaultCompileItems></PropertyGroup>'
        '<ItemGroup><Compile Include=' + quoteattr(str(source)) + '/>'
        '<Reference Include="Disunity.Engine"><HintPath>' + str(engine_reference.resolve())
        + '</HintPath></Reference></ItemGroup></Project>', encoding="utf-8"
    )
    intermediates = output / "fixture-build/obj"
    command = [
        str(dotnet), "build", str(project), "--warnaserror", "--nologo", "-v", "quiet",
        "-p:NuGetAudit=false", "-p:RestoreIgnoreFailedSources=true",
        f"-p:BaseIntermediateOutputPath={intermediates}/",
        f"-p:MSBuildProjectExtensionsPath={intermediates}/",
        f"-p:BaseOutputPath={output / 'fixture-build/bin'}/",
        "-o", str(output),
    ]
    temporary = project.parent / "tmp"
    temporary.mkdir(mode=0o700)
    env = _sdk_environment(sdk_home, temporary, dotnet)
    env.update(DOTNET_CLI_USE_MSBUILD_SERVER="0", MSBUILDDISABLENODEREUSE="1",
               UseSharedCompilation="false")
    result = subprocess.run(command, cwd=fixture_source, env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True, check=False)
    (output / "managed-build.log").write_text(result.stdout, encoding="utf-8")
    if result.returncode:
        raise RuntimeError(f"managed fixture build failed; inspect {output / 'managed-build.log'}")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--prepare-sdk-homes", action="store_true")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--baseline-libraries", type=Path)
    parser.add_argument("--candidate-libraries", type=Path)
    parser.add_argument("--baseline-workspace", type=Path)
    parser.add_argument("--candidate-workspace", type=Path)
    parser.add_argument("--fixture-source", type=Path)
    parser.add_argument("--engine-reference", type=Path)
    parser.add_argument("--dotnet", type=Path, required=True, help="absolute offline .NET 8 SDK host")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.prepare_sdk_homes:
        if not args.output.is_absolute() or not args.dotnet.is_absolute():
            parser.error("SDK preparation paths must be absolute")
        try:
            prepare_sdk_homes(args.output, args.dotnet)
        except (OSError, RuntimeError, ValueError) as error:
            parser.error(str(error))
        return
    required = (
        "baseline", "candidate", "baseline_libraries", "candidate_libraries",
        "baseline_workspace", "candidate_workspace", "fixture_source", "engine_reference",
    )
    missing = ["--" + name.replace("_", "-") for name in required if getattr(args, name) is None]
    if missing:
        parser.error("runner requires " + ", ".join(missing))
    pinned_paths = (
        args.baseline, args.candidate, args.baseline_libraries, args.candidate_libraries,
        args.baseline_workspace, args.candidate_workspace, args.fixture_source,
        args.engine_reference, args.dotnet, args.output,
    )
    if any(not path.is_absolute() for path in pinned_paths):
        parser.error("all pinned artifact, source and output paths must be absolute")
    if not args.output.is_dir():
        parser.error(f"SDK homes must be prepared before runner launch: {args.output}")
    try:
        validate_sdk_homes(args.output)
    except (RuntimeError, ValueError) as error:
        parser.error(str(error))
    stage = stage_empty_player(args.output)
    build_fixture(args.fixture_source, args.engine_reference, args.output, args.dotnet,
                  _sdk_home(args.output, "fixture"))
    arms = (
        ("baseline-plain", args.baseline, args.baseline_workspace, args.baseline_libraries, 0, False),
        ("baseline-delayed", args.baseline, args.baseline_workspace, args.baseline_libraries, DELAY_MS, False),
        ("candidate-plain", args.candidate, args.candidate_workspace, args.candidate_libraries, 0, True),
        ("candidate-delayed", args.candidate, args.candidate_workspace, args.candidate_libraries, DELAY_MS, True),
    )
    outputs = {}
    failures = []
    for name, binary, workspace, libraries, delay, fixed in arms:
        try:
            output, code = run(binary, libraries, stage, workspace, args.output, name, delay, fixed, args.dotnet)
            outputs[name] = output
            if code:
                failures.append(f"{name} exited {code}; inspect {args.output / f'{name}.log'}")
        except Exception as error:
            (args.output / f"{name}.log").write_text(f"arm setup failed: {error}\n", encoding="utf-8")
            (args.output / f"{name}.exit").write_text(f"not-started: {error}\n", encoding="utf-8")
            failures.append(f"{name}: {error}")
    if failures:
        raise RuntimeError("; ".join(failures))
    rows = {
        "baseline-plain": observations(outputs["baseline-plain"], "baseline-plain"),
        "baseline-delayed": observations(outputs["baseline-delayed"], "baseline-delayed", require_delay=True),
        "candidate-plain": observations(outputs["candidate-plain"], "candidate-plain", expect_fixed=True),
        "candidate-delayed": observations(outputs["candidate-delayed"], "candidate-delayed", expect_fixed=True, require_delay=True),
    }
    compare_pairs(rows["baseline-plain"], rows["baseline-delayed"],
                  rows["candidate-plain"], rows["candidate-delayed"])
    for name, result in rows.items():
        print(f"FIXED_REPLAY_RESULT {name} visible={sum(row['visible'] for row in result)}/{FRAMES} frames={len(result)}")
    print("FIXED_REPLAY_CAUSAL_COMPARISON_OK")


if __name__ == "__main__":
    main()
