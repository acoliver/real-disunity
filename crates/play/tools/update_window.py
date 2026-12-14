"""Summarize one inclusive frame range from a single Play timer log."""

import argparse
import json
import math
import re
from statistics import median

PHASES = ("game", "scene", "render", "wait", "other")
DETAILS = ("gap", "advance", "sync_drain", "sync_drain_exclusive", "build", "snapshot",
           "scene_fetch", "presentation_prepare", "scene_tables", "ui_prepare",
           "ui_update", "adapter_mapping", "managed_render", "viewer_submit", "read_resolve")
COUNTERS = ("drains", "lists_replayed", "lists_built", "draws_replayed", "draws_planned")
HOST_STAGES = ("scheduler", "dispatch", "check", "resume", "render_frame")
HOST_FIELDS = HOST_STAGES + ("total_inclusive", "remainder")
UPDATE = re.compile(r"\[upd\] F(\d+) (.*)")
ADVANCE = re.compile(r"\[advance-phase\] f(\d+)\b(.*)")
ADVANCE_STAGE = re.compile(r"(\w+) calls=\d+ ns=(\d+)")
ADVANCE_FOOTER = re.compile(r"total ns=(\d+) remainder_ns=(\d+)")


def stats(values):
    ordered = sorted(values)
    return {"samples": len(ordered), "sum": math.fsum(ordered),
            "median": median(ordered) if ordered else None,
            "p90": ordered[-1 - len(ordered) // 10] if ordered else None}


def fields(line):
    values = {}
    for token in line.split():
        key, _, value = token.partition("=")
        if key in COUNTERS:
            count = int(value)
            if count < 0:
                raise ValueError(f"negative {key}")
            values[key] = values.get(key, 0) + count
        elif key in PHASES + DETAILS + ("total", "dropped"):
            number = int(value) if key == "dropped" else float(value) * 1000
            if key in values or not math.isfinite(number) or number < 0:
                raise ValueError(f"invalid or repeated {key}")
            values[key] = number
    for key in PHASES + ("total", "dropped"):
        if key not in values:
            raise ValueError(f"missing {key}")
    return values


def record_host(row, frame, line):
    text = line.strip()
    if match := ADVANCE_FOOTER.fullmatch(text):
        if "total_inclusive" in row:
            raise ValueError(f"duplicate host footer at F{frame}")
        row["total_inclusive"] = int(match[1]) / 1_000_000
        row["remainder"] = int(match[2]) / 1_000_000
    elif (match := ADVANCE_STAGE.fullmatch(text)) and match[1] in HOST_STAGES:
        stage = match[1]
        if stage in row:
            raise ValueError(f"duplicate host stage {stage} at F{frame}")
        row[stage] = int(match[2]) / 1_000_000


def read_window(lines, first, last):
    updates, host = {}, {}
    for line in lines:
        match = UPDATE.search(line) or ADVANCE.search(line)
        if not match:
            continue
        frame = int(match[1])
        if not first <= frame <= last:
            continue
        if match.re is ADVANCE:
            record_host(host.setdefault(frame, {}), frame, match[2])
        else:
            if frame in updates:
                raise ValueError(f"duplicate update F{frame}")
            updates[frame] = fields(match[2])
    return updates, host


def summarize(lines, first, last):
    if first < 0 or last < first:
        raise ValueError("expected 0 <= first <= last")
    updates, host = read_window(lines, first, last)
    if len(updates) != last - first + 1:
        raise ValueError(f"incomplete range F{first}..F{last} ({len(updates)} updates)")
    dropped = sorted(frame for frame, row in updates.items() if row["dropped"])
    kept = {frame: row for frame, row in updates.items() if not row["dropped"]}
    incomplete_host = {frame for frame, row in host.items() if len(row) != len(HOST_FIELDS)}
    kept_host = [row for frame, row in host.items() if frame in kept and frame not in incomplete_host]

    def group(rows, keys):
        return {key: stats(samples) for key in keys
                if (samples := [row[key] for row in rows if key in row])}

    return {
        "first": first, "last": last, "included": len(kept), "dropped_frames": dropped,
        "elapsed_ms": math.fsum(row["total"] for row in updates.values()),
        "update_ms": stats(row["total"] for row in kept.values()),
        "phases_ms": group(kept.values(), PHASES),
        "details_ms": group(kept.values(), DETAILS),
        "host_ms": group(kept_host, HOST_FIELDS),
        "host_incomplete_frames": sorted(incomplete_host),
        "counters": {key: sum(row.get(key, 0) for row in kept.values())
                     for key in COUNTERS if any(key in row for row in kept.values())},
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=argparse.FileType("r", encoding="utf-8"))
    parser.add_argument("first", type=int)
    parser.add_argument("last", type=int)
    args = parser.parse_args()
    try:
        print(json.dumps(summarize(args.log, args.first, args.last), indent=2))
    except ValueError as error:
        parser.error(str(error))
