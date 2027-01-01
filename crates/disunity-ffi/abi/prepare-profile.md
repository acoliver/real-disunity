# Prepare profile

`disunity_presentation_prepare_profile(world, output)` copies out one
`DisunityPrepareProfile` describing the world's last
`disunity_presentation_prepare_from_base` or `disunity_presentation_screen`, whichever ran
later. It is a read; it changes nothing.

The native image records the profile only while the calling thread's update is profiled (after
`disunity_profile_graphics_update`, the same switch the graphics timings use). A prepare that
runs unprofiled leaves `valid` at zero, so a normal run reads no clock and counts no feed row.
Every prepare or screen refresh replaces the stored record, so a later unprofiled one also
clears it. A screen refresh that fails leaves it cleared.

Fields of `DisunityPrepareProfile`:

- `valid`: 1 when the last prepare was profiled, otherwise 0 and every other field is 0.
- `decision`: 0 full (no usable base, the whole frame was extracted), 1 same (the stored frame was
  reused), 2 changed (the base matched but the feed held rows that need the whole frame again),
  3 ui (the feed held only UI rows, so only the UI of the stored frame was rebuilt), 4 screen
  (`disunity_presentation_screen` refreshed the UI, camera and lights over the stored world
  plan). Values 0, 1 and 2 are the prepare's own status; 3 is reported as status 2.
- `feed_objects`, `feed_transforms`, `feed_renderers`, `feed_lights`, `feed_cameras`, `feed_ui`:
  the world feed rows since the supplied base, by change kind. They are 0 when the base could not
  be used, because no delta exists then, and for a screen refresh, which has no base.
- `world_ns`, `ui_orders_ns`, `meshes_ns`, `lights_ns`: the time of the parts of the full
  extraction (world plan, UI preparation, mesh objects, lights and shadow switch). A UI rebuild
  or a screen refresh fills only `ui_orders_ns`; a reuse fills none.
- `ui_sync_ns`, `ui_refresh_ns`, `ui_assemble_ns`: the parts of `ui_orders_ns` spent syncing the
  canvas cache with the world's change log, refreshing the changed canvas partitions and
  assembling the partitions into the frame. Play prints them as `extract_ui_sync`,
  `extract_ui_refresh` and `extract_ui_assemble`.
- `compose_ns`: the time to compose the UI into the world plan (full extraction, UI rebuild and
  screen refresh).

`DisunityHost::presentation_prepare_profile` reads this record and the UI work counts from the
same prepare in one native read. Play adds the counts to `[upd]` alongside `extract_ui_refresh`.
The counts are available to Rust callers only. The C record keeps the layout above.

- `ui_leaf_patches`: objects whose own rows were patched successfully. This includes canvas
  and group hosts when the edit leaves shared inputs intact. Several changes to one object
  in a patch count once. A failed patch contributes no objects.
- `ui_whole_refreshes`: partitions refreshed in full, including fallbacks. A whole refresh
  supersedes any queued leaf patches for that partition.
- `ui_fallbacks`: whole refreshes triggered by failed leaf patches. Subtract this number from
  `ui_whole_refreshes` to count direct whole refreshes.

All three counts are zero on reuse. `feed_ui` counts changes since the base and does not
identify the refresh path.

The same read also describes the canvases. A canvas here is one partition of the canvas cache.

- `ui_canvases`: canvases in the cache after the prepare.
- `ui_draws`: graphic rows those canvases hold, changed or not. Rows from the separate text list
  are not included.
- `ui_changed`: one `handle/kind/flags/changed_objects/draws/nodes` entry per canvas refreshed or
  patched, separated by commas, or `none`. `handle` is the canvas object's handle, or 0 when it has
  none. `kind` is `whole`, `patch` or `fallback`. `flags` adds 1 for rows, 2 for layout, 4 for
  groups, 8 for clips and 16 for topology; a patch and a fallback always report 1.
  `changed_objects` is the number of objects patched, and 0 for the other kinds. `draws` and
  `nodes` are the canvas's graphic rows and objects after the refresh.

Reuse by `prepare_from_base` (decision 1) runs no UI preparation, so it reports 0, 0 and `none`.

The host can time the prepare and row copy separately with `prepare_presentation_from_base`
and `read_prepared_presentation`. Their combined behavior is unchanged.
