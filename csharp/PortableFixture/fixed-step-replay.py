#!/usr/bin/env python3
"""Compare a built-player fixed replay with and without an injected wall delay."""

import argparse
import os
import re
import shutil
import subprocess
from pathlib import Path

FRAMES = 24
UPDATE = re.compile(
    r"^\[fixed-replay\] F(\d+) realtime=([0-9.eE+-]+) time=([0-9.eE+-]+) "
    r"unscaled=([0-9.eE+-]+) keep=(True|False) readback=(\d+)$",
    re.MULTILINE,
)


def run(binary: Path, libraries: Path, stage: Path, workspace: Path, output: Path, name: str, delay: int, fixed: bool) -> str:
    data = output / f"{name}_Data"
    shutil.copytree(stage, data)
    shutil.copy2(output / "PortableFixture.dll", data / "Managed/PortableFixture.dll")
    (data / "ScriptingAssemblies.json").write_text(
        '{"names":["PortableFixture.dll"],"types":[16]}\n', encoding="utf-8"
    )
    (data / "RuntimeInitializeOnLoads.json").write_text(
        '{"root":[{"assemblyName":"PortableFixture","nameSpace":"PortableFixture",'
        '"className":"FixedStepReplayFixture","methodName":"Install","loadTypes":0}]}\n',
        encoding="utf-8",
    )
    target = binary.parent.parent
    ffi = libraries / "libworldrunner_disunity_ffi.so"
    audio = libraries / "libworldrunner_silent_wwise.so"
    sdk = Path("/home/acoliver/.dotnet")
    icd = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
    for required in (binary, ffi, audio, sdk / "dotnet", icd):
        if not required.is_file() or not os.access(required, os.R_OK):
            raise FileNotFoundError(f"missing headless player dependency: {required}")
    env = {key: value for key, value in os.environ.items()
           if key in ("LANG", "LOGNAME", "USER") or key.startswith("LC_")}
    env.update(
        HOME=os.environ["HOME"],
        PATH=f"{sdk}:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        CARGO="/bin/false",
        CARGO_TARGET_DIR=str(target),
        DISUNITY_FFI_LIBRARY=str(ffi),
        DOTNET_ROOT=str(sdk),
        DOTNET_HOST_PATH=str(sdk / "dotnet"),
        DOTNET_CLI_TELEMETRY_OPTOUT="1",
        DOTNET_NOLOGO="1",
        DOTNET_PerfMapEnabled="0",
        VK_DRIVER_FILES=str(icd),
        WGPU_BACKEND="vulkan",
        XDG_RUNTIME_DIR=str(stage.parent / "runtime"),
        TMPDIR=str(stage.parent / "tmp"),
        DOTNET_CLI_USE_MSBUILD_SERVER="0",
        MSBUILDDISABLENODEREUSE="1",
        UseSharedCompilation="false",
        FIXED_REPLAY_EXPECT_FIXED="1" if fixed else "0",
        FIXED_REPLAY_DELAY_MS=str(delay),
    )
    result = subprocess.run(
        [str(binary), "--player", str(data), "--frames", str(FRAMES), "--fixed-dt", "250", "--report-each-frame"],
        cwd=workspace,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=False,
    )
    (output / f"{name}.log").write_text(result.stdout, encoding="utf-8")
    if result.returncode:
        raise RuntimeError(f"{name} exited {result.returncode}; inspect {output / f'{name}.log'}")
    return result.stdout


def observations(log: str, name: str) -> list[tuple[float, float, float, bool, int]]:
    matches = UPDATE.findall(log)
    if len(matches) != FRAMES:
        raise AssertionError(f"{name}: expected {FRAMES} F0/F1 rows, found {len(matches)}")
    frames = [int(row[0]) for row in matches]
    if frames != list(range(FRAMES)):
        raise AssertionError(f"{name}: update rows are out of order: {frames}")
    rows = [(float(rt), float(t), float(u), keep == "True", int(readback))
            for _, rt, t, u, keep, readback in matches]
    if any(row[4] != 1 for row in rows):
        raise AssertionError(f"{name}: every frame must complete one known-color readback")
    if "[fixed-replay] summary kept=" not in log:
        raise AssertionError(f"{name}: missing threshold summary")
    return rows


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--libraries", type=Path, required=True)
    parser.add_argument("--stage", type=Path, required=True)
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    build = subprocess.run(
        ["/home/acoliver/.dotnet/dotnet", "build", "csharp/PortableFixture/PortableFixture.csproj", "--no-restore", "--warnaserror", "-o", str(args.output)],
        cwd=args.workspace,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=False,
    )
    (args.output / "managed-build.log").write_text(build.stdout, encoding="utf-8")
    if build.returncode:
        raise RuntimeError(f"managed fixture build failed; inspect {args.output / 'managed-build.log'}")

    baseline_plain = run(args.baseline, args.libraries, args.stage, args.workspace, args.output, "baseline-plain", 0, False)
    baseline_delayed = run(args.baseline, args.libraries, args.stage, args.workspace, args.output, "baseline-delayed", 4000, False)
    candidate_plain = run(args.candidate, args.libraries, args.stage, args.workspace, args.output, "candidate-plain", 0, True)
    candidate_delayed = run(args.candidate, args.libraries, args.stage, args.workspace, args.output, "candidate-delayed", 4000, True)
    base_a = observations(baseline_plain, "baseline-plain")
    base_b = observations(baseline_delayed, "baseline-delayed")
    cand_a = observations(candidate_plain, "candidate-plain")
    cand_b = observations(candidate_delayed, "candidate-delayed")

    def keeps(rows: list[tuple[float, float, float, bool, int]]) -> tuple[bool, ...]:
        return tuple(row[3] for row in rows)

    if keeps(base_a) == keeps(base_b):
        raise AssertionError("baseline logical threshold decisions did not change under verified wall delay")
    if keeps(cand_a) != keeps(cand_b) or not any(keeps(cand_a)):
        raise AssertionError("candidate fixed replay decisions were not equal and positive")
    if cand_a != cand_b:
        raise AssertionError("candidate clock and readback outputs changed under wall delay")
    for name, log in (("baseline-delayed", baseline_delayed), ("candidate-delayed", candidate_delayed)):
        delay = re.search(r"wall-delay requested-ms=4000 elapsed-ms=([0-9]+)", log)
        if delay is None or int(delay.group(1)) < 4000:
            raise AssertionError(f"{name}: wall delay was not verified")
    for name, rows in (("baseline-plain", base_a), ("baseline-delayed", base_b),
                       ("candidate-plain", cand_a), ("candidate-delayed", cand_b)):
        print(f"FIXED_REPLAY_RESULT {name} keep={sum(row[3] for row in rows)}/{FRAMES} readbacks={sum(row[4] for row in rows)}")
    print("FIXED_REPLAY_CAUSAL_COMPARISON_OK")


if __name__ == "__main__":
    main()
