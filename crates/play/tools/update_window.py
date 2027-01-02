"""Summarize one inclusive frame range from a single Play timer log."""

import argparse
import json
import math
import re
from statistics import median

from selected_adapter import MARKER, parse_adapter

PHASES = ("game", "scene", "render", "wait", "other")
DETAILS = ("gap", "advance", "sync_drain", "sync_drain_exclusive", "build", "snapshot",
           "scene_fetch", "presentation_prepare", "scene_tables", "ui_prepare",
           "ui_update", "adapt", "adapter_mapping", "managed_render", "viewer_render",
           "viewer_acquire", "viewer_offscreen_admit", "viewer_scene_encode",
           "viewer_submit", "viewer_finish", "viewer_poll", "gpu_submit",
           "surface_acquire", "present", "read_resolve", "offscreen_offer", "offscreen_poll",
           "play_scene", "viewer_scene", "game_loop", "host_advance", "driver_step",
           "presentation_snapshot", "sync_snapshot", "material_uploads", "admission", "encode",
           "apply_cpu_results", "reclaim_poll", "compute_read_resolve", "read_cpu_convert",
           "settle", "presentation_export", "presentation_read", "lights_camera",
           "sync_render_drain")
ADDITIVE_DETAILS = ("offscreen_offer_targets", "offscreen_offer_plan",
                    "offscreen_offer_pack_constants", "offscreen_offer_upload",
                    "offscreen_offer_finish")
DETAILS += ADDITIVE_DETAILS
LIST_TIMINGS_NS = {
    "renderer_list_ns": "renderer_list", "mesh_list_ns": "mesh_list",
    "renderer_list_plan_ns": "renderer_list_plan", "mesh_list_plan_ns": "mesh_list_plan",
    "adapt_register_ns": "adapt_register", "adapt_setup_ns": "adapt_setup",
    "adapt_records_ns": "adapt_records", "adapt_cull_ns": "adapt_cull",
    "adapt_renderers_ns": "adapt_renderers", "adapt_finish_ns": "adapt_finish",
}
COUNTERS = ("drains", "lists_replayed", "lists_built", "draws_replayed", "draws_planned",
            "renderer_list_calls", "mesh_list_calls", "renderer_list_plan_calls",
            "mesh_list_plan_calls", "adapt_cull_calls", "list_hits", "list_miss_no_held",
            "list_miss_context", "list_miss_candidate_revision", "list_miss_usability",
            "list_miss_materials", "list_miss_override_material", "list_miss_mesh_bounds")
# The renderer cache counters of `mapper_counters`, summed within an update. The window reports
# each as a sum over its updates and as the spread of the per-update values.
RENDERER_CACHE_COUNTERS = (
    "renderers_reused", "renderers_remapped", "remap_view", "remap_mesh", "remap_slots",
    "remap_readings", "remap_new", "renderer_cache_dropped", "renderer_cache_prev",
    "renderer_cache_now", "per_draw_builds", "main_light_picks", "renderer_mappings",
    "light_agreements")
COUNTERS += RENDERER_CACHE_COUNTERS
ENCODE_COUNTERS = ("operations_validated", "operations_reused", "draws_validated",
                   "draws_fresh_checked", "draws_packet_reused", "draws_recorded",
                   "bundles_built", "bundles_executed", "passes_begun",
                   "draw_ops_fresh", "draw_ops_unremembered", "draw_ops_changed")
BUILD_COUNTS = ("lists_replayed", "lists_built")
REPLAY_FIELDS = tuple(f"replay_{name}" for name in (
    "eligible", "disabled", "missing_none", "missing_ordinary", "missing_sync", "effects",
    "effects_imports", "effects_tracker", "effects_constants", "stamp_list", "stamp_list_shape",
    "stamp_list_draws", "stamp_list_values", "stamp_globals", "stamp_globals_reads",
    "stamp_globals_rest", "stamp_globals_no_plan", "stamp_globals_repack", "stamp_globals_effects",
    "global_diffs", "stamp_state_names", "stamp_record", "stamp_draws", "stamp_world", "repacked"))
BUILD_FIELDS = BUILD_COUNTS + REPLAY_FIELDS
BUILD_KEYS = BUILD_FIELDS + ("replay_sync",)
BUILD_START = "offscreen_offer_targets"
BUILD_KINDS = {"0": "ordinary", "1": "synchronous", None: "unclassified"}
HOST_STAGES = ("scheduler", "dispatch", "check", "resume", "render_frame")
HOST_FIELDS = HOST_STAGES + ("total_inclusive", "remainder")
TIMER_HEADER = re.compile(r"\[upd\] F(?P<update>\d+) |\[advance-phase\] f(?P<host>\d+)\b|"
                          r"\[drain-phase\] f(?P<drain>\d+)\b|"
                          r"\[list-runs\] F(?P<runs>\d+)\b")
ADVANCE_STAGE = re.compile(r"(\w+) calls=\d+ ns=(\d+)")
ADVANCE_FOOTER = re.compile(r"total ns=(\d+) remainder_ns=(\d+)")
INTEGER_TOKEN = re.compile(r"[+-]?[0-9]+\Z")
FLOAT_TOKEN = re.compile(r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?\Z")


def integer_value(key, value):
    if not INTEGER_TOKEN.fullmatch(value):
        raise ValueError(f"invalid {key}")
    return int(value)


def float_value(key, value):
    if not FLOAT_TOKEN.fullmatch(value):
        raise ValueError(f"invalid {key}")
    return float(value)


def stats(values, include_p95=False):
    ordered = sorted(values)
    result = {"samples": len(ordered), "sum": math.fsum(ordered),
              "median": median(ordered) if ordered else None,
              "p90": ordered[-1 - len(ordered) // 10] if ordered else None}
    if include_p95:
        result["p95"] = ordered[-1 - len(ordered) // 20] if ordered else None
    return result


def build_value(key, value):
    if key == "replay_sync":
        if value not in ("0", "1"):
            raise ValueError(f"invalid {key}")
        return value
    count = integer_value(key, value)
    if count < 0:
        raise ValueError(f"negative {key}")
    return count


def build_groups(line):
    """Split one update row into the build detail groups Play writes, one per offer."""
    groups = []
    current = None
    explicit = False
    for token in line.split():
        key, _, value = token.partition("=")
        if key == BUILD_START:
            groups.append(current := {})
            explicit = True
        elif key in BUILD_KEYS and current is None:
            groups.append(current := {})
        elif key in BUILD_KEYS and key in current:
            if explicit:
                raise ValueError(f"repeated {key} within marked build")
            groups.append(current := {})
        if key in BUILD_KEYS:
            current[key] = build_value(key, value)
    return groups


def fields(line, frame=None):
    values = {}
    offers = []
    prefix = []
    timers = prefix
    target_groups = []
    for token in line.split():
        key, _, value = token.partition("=")
        if key in COUNTERS or key in ENCODE_COUNTERS or key in LIST_TIMINGS_NS:
            count = integer_value(key, value)
            if count < 0:
                raise ValueError(f"negative {key}")
            values[key] = values.get(key, 0) + count
            if key in ("renderer_list_plan_ns", "mesh_list_plan_ns"):
                timers.append((key, count))
        elif key in ADDITIVE_DETAILS:
            number = float_value(key, value) * 1000
            if not math.isfinite(number) or number < 0:
                raise ValueError(f"invalid {key}")
            total = values.get(key, 0) + number
            if not math.isfinite(total):
                raise ValueError(f"invalid {key}")
            values[key] = total
            if key == BUILD_START:
                timers = []
                target_groups.append(([], timers))
            elif key == "offscreen_offer_plan":
                if target_groups:
                    target_groups[-1][0].append(number)
                else:
                    timers = []
                    offers.append((number, timers))
        elif key in PHASES + DETAILS + ("total", "dropped"):
            number = (integer_value(key, value) if key == "dropped"
                      else float_value(key, value) * 1000)
            if key in values or not math.isfinite(number) or number < 0:
                raise ValueError(f"invalid or repeated {key}")
            values[key] = number
    for nanoseconds, name in LIST_TIMINGS_NS.items():
        if nanoseconds in values:
            values[name] = values.pop(nanoseconds) / 1_000_000
    for key in PHASES + ("total", "dropped"):
        if key not in values:
            raise ValueError(f"missing {key}")
    values["build_groups"] = build_groups(line)
    validate_repacked(values["build_groups"])
    if (offers or target_groups) and not values["dropped"]:
        add_unattributed_list_plan(values, frame, offers, prefix, target_groups)
    return values


def validate_repacked(groups):
    for group in groups:
        repacked = group.get("replay_repacked")
        if repacked is None:
            continue
        for bound in ("lists_replayed", "replay_eligible"):
            if bound in group and repacked > group[bound]:
                raise ValueError(f"replay_repacked exceeds {bound}")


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


def timer_headers(line):
    """Search between adapter records without treating JSON string data as timers."""
    start = 0
    while (marker := line.find(MARKER, start)) >= 0:
        yield from TIMER_HEADER.finditer(line, start, marker)
        try:
            _, start = json.JSONDecoder().raw_decode(line, marker + len(MARKER))
        except (ValueError, RecursionError):
            # A malformed record has no reliable end. Leave its status to parse_adapter.
            return
    yield from TIMER_HEADER.finditer(line, start)


def read_window(lines, first, last, adapter_lines=None):
    updates, host = {}, {}
    marker = MARKER.encode("ascii")
    for line in lines:
        binary = isinstance(line, bytes)
        adapter = line.startswith(marker if binary else MARKER)
        if adapter and adapter_lines is not None and len(adapter_lines) < 2:
            adapter_lines.append(line)
        if binary:
            if b"[upd]" not in line and b"[advance-phase]" not in line:
                continue
            try:
                line = line.decode("utf-8")
            except UnicodeDecodeError:
                if adapter:
                    continue
                raise
        headers = list(timer_headers(line))
        for header in headers:
            if header.lastgroup not in ("update", "host"):
                continue
            frame = int(header[header.lastgroup])
            if not first <= frame <= last:
                continue
            if len(headers) != 1 or MARKER in line:
                raise ValueError(f"multiple timer headers on one line at F{frame}")
            body = line[header.end():]
            if header.lastgroup == "host":
                record_host(host.setdefault(frame, {}), frame, body)
            elif frame in updates:
                raise ValueError(f"duplicate update F{frame}")
            else:
                updates[frame] = fields(body, frame)
    return updates, host


def add_unattributed_list_plan(row, frame, offers, prefix, target_groups):
    # Only a single unmarked plan can own leading timers. Validate it even
    # when later builds have explicit markers and coverage is mixed.
    if len(offers) == 1:
        offers[0][1].extend(prefix)
    complete = not prefix or len(offers) == 1
    if target_groups:
        complete = not offers and not prefix
        # Preserve the ordinal of each build, including those missing a plan.
        offers.extend((plans[0] if len(plans) == 1 else None, timers)
                      for plans, timers in target_groups)
    residual_ns = 0
    for index, (plan_ms, timers) in enumerate(offers):
        if plan_ms is None or len(timers) != 2 or timers[0][0] == timers[1][0]:
            complete = False
            continue
        # The six-place seconds field rounds each offer independently to a microsecond.
        scaled_plan = plan_ms * 1_000_000
        if not math.isfinite(scaled_plan):
            raise ValueError(f"invalid list plan at F{frame} offer0={index}")
        remaining = round(scaled_plan) - sum(ns for _, ns in timers)
        if remaining < -500:
            raise ValueError(f"list planning exceeds offer time at F{frame} offer0={index}")
        residual_ns += max(0, remaining)
    if complete:
        row["unattributed_list_plan"] = residual_ns / 1_000_000


def bucket(groups):
    """Sum each build field over the builds that report it; None when none of them do."""
    result = {"builds": len(groups),
              "without_replay_detail": sum(
                  any(key not in group for key in REPLAY_FIELDS) for group in groups)}
    for key in BUILD_FIELDS:
        present = [group[key] for group in groups if key in group]
        result[key] = sum(present) if present else None
    return result


def build_split(rows):
    """Ordinary, synchronous and unflagged builds, with a total over all of them."""
    groups = [group for row in rows for group in row["build_groups"]]
    split = {name: bucket([group for group in groups
                           if BUILD_KINDS[group.get("replay_sync")] == name])
             for name in BUILD_KINDS.values()}
    split["total"] = bucket(groups)
    return split


def summarize(lines, first, last):
    if first < 0 or last < first:
        raise ValueError("expected 0 <= first <= last")
    adapter_lines = []
    updates, host = read_window(lines, first, last, adapter_lines)
    selected_adapter = parse_adapter(adapter_lines)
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
        "selected_adapter": selected_adapter,
        "elapsed_ms": math.fsum(row["total"] for row in updates.values()),
        "update_ms": stats((row["total"] for row in kept.values()), include_p95=True),
        "phases_ms": group(kept.values(), PHASES),
        "details_ms": group(kept.values(), DETAILS + tuple(LIST_TIMINGS_NS.values()) +
                             ("unattributed_list_plan",)),
        "encode_counters": group(kept.values(), ENCODE_COUNTERS),
        "host_ms": group(kept_host, HOST_FIELDS),
        "host_incomplete_frames": sorted(incomplete_host),
        "counters_per_update": group(kept.values(), RENDERER_CACHE_COUNTERS),
        "builds": build_split(kept.values()),
        "counters": {key: sum(row.get(key, 0) for row in kept.values())
                     for key in COUNTERS if any(key in row for row in kept.values())},
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=argparse.FileType("rb"))
    parser.add_argument("first", type=int)
    parser.add_argument("last", type=int)
    args = parser.parse_args()
    try:
        print(json.dumps(summarize(args.log, args.first, args.last), indent=2))
    except ValueError as error:
        parser.error(str(error))
