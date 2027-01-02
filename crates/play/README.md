# Playing the original games

`worldrunner-play` runs Snake, Pong or Breakout from its original Unity scene in a window.
It fetches the game with `worldrunner-original-games`, plans the scene with `unity-import`, compiles the game's scripts unchanged with `csharp/OriginalGames`, and loads the scene through the `csharp/Disunity.Play` bridge.
Each frame advances the world and shows its presentation in the retained host's window from `worldrunner-scene-viewer` (`play_game_window`, which applies a `RetainedUpdate::World` per frame).

## Command line

```sh
cargo build -p worldrunner-disunity-ffi
cargo run -p worldrunner-play -- pong
cargo run -p worldrunner-play -- breakout --frames 300 --fixed-dt 20 --key 30:a:down --key 90:a:up --capture 120:breakout.png
```

- `--size WxH`: Window size in pixels; 960x540 by default.
- `--frames N`: Close the window after N frames.
  Without it the game runs until the window is closed.
- `--fixed-dt MS`: Advance every frame by MS milliseconds instead of the measured frame time.
- `--key FRAME:KEY:down|up`: Press or release a key before frame FRAME.
  Keys are lowercase names: letters, digits, `f1` to `f12`, `space`, `enter`, `escape`, `backspace`, `tab`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `arrowup`, `arrowdown`, `arrowleft`, `arrowright`, `shift`, `control` and `alt` (the left keys), `capslock`, `numlock`, `scrolllock`, `pause` and the punctuation keys.
  They reach the game as the standard `KeyCode` values.
- `--capture FRAME:FILE`: Write the frame presented after game frame FRAME to an RGB PNG.
  The game waits for the capture, so the image is that game frame's, with that frame's UI.
  Play writes each file when the capture arrives and prints `frame N captured to FILE` only after it finishes the PNG and flushes the output buffer.
  If a write or flush fails, the run stops with an error naming the frame and file. The failed file may be incomplete. Earlier successful files are kept.
  The run also fails if a requested frame never arrives.
  For a windowed run, Play rejects captures outside `--frames` before the game starts.
- `--seed N`: Seed the game's `Random` before the scene loads, so runs with `--fixed-dt` and the same keys repeat exactly.
  Without it, as in Unity, each run differs.
- `--font FILE`: The TrueType file to use for Unity's built-in Arial.
- `--move FRAME X Y`: move to `(X,Y)` before game update FRAME without pressing a button.
- `--click FRAME X Y`: move to `(X,Y)`, press left before game update FRAME, then release before FRAME+1. For a windowed run with `--frames`, the release must fall within the run.
  Both commands use physical pixels from the top left of the client area, with no DPI division. Play requires `0 <= X < width` and `0 <= Y < height`.
  The default size is 960×540 for built-in games and 1920×1080 for `--player`. `--size` overrides either default.
- `--wheel FRAME DX DY`: deliver a signed line-unit wheel delta before game update FRAME. Pointer scripts work in a window or a `--player` session. Play rejects them with `--screen` and `--read-target`.
  On Linux the default is the font `fc-match Arial` selects, usually Liberation Sans, whose metrics match Arial.
- `--button FRAME:BUTTON:down|up`: press or release `left`, `middle` or `right` at the current
  pointer position before game update FRAME. Schedule the release explicitly.

Pointer events on the same frame run in command-line order. For example,
`--move 2 23 17 --button 2:right:down --move 3 31 19 --button 4:right:up`
presses the right button at `(23,17)`, drags to `(31,19)` and releases on frame 4.

With `--key`, `--move`, `--button`, `--click` or `--wheel`, the script supplies all game input. Desktop
keyboard, pointer and focus events do not affect the game during that run. An
interactive run without those flags takes input from the window and cancels held
input on focus loss. Both use the same world input queue.
Pong's left paddle uses W and S, and Breakout's paddle uses A and D.

The `play` executable is the engine: it links `disunity-ffi` and exports the ABI, and the managed side binds to those exports in the same process, so there is no separate engine library to build or find. Linking uses `-rdynamic` on Linux and `-Wl,-export_dynamic` on macOS (`crates/play/build.rs`). On Windows MSVC the `disunity-ffi` object that the executable links carries one `/EXPORT:name` linker directive per ABI function, so the build script passes nothing there.
Builds go to `target/play/<game>`.
The command needs the .NET 8 SDK and system Git, and network access the first time a game is fetched.

Settings the engine does not reproduce and input axes it cannot deliver are printed when the scene loads.
Snake is steered with W, A, S and D.

## Built Unity players

`play --player <data directory>` starts a scene of a built Unity player, the `<Game>_Data` directory beside its executable, without a window:

```sh
cargo run -p worldrunner-play -- --player /path/to/Game_Data --scene level0 --frames 60
```

It writes the script layouts of the player's game assemblies with `csharp/Disunity.Layouts`, plans the scene file with `unity-import`'s `plan_player_scene`, and boots the same `Disunity.Play` bridge.
The bridge resolves the player's assemblies in its load context, runs the player's startup hooks in Unity's phase order around the scene, loads the scene's plan and the host advances `--frames` frames (one by default) of `--fixed-dt` milliseconds (1/60 s by default).
`--scene` names the scene file, `level0` by default.

With `--player DATA --session SOCKET`, the windowless player accepts one client on a Unix socket.
Choose an unused path in a private directory. Play refuses to bind over an existing file or socket.
The player and viewer use `--size` or default to 1920×1080.
Send one UTF-8 JSON command per line and read each reply before sending the next command.
Session updates use a fixed 1/60-second step by default. `--fixed-dt` sets a positive step in milliseconds. `--session` requires `--player` and rejects `--screen`, `--read-target` and `--update-phase-timers` before loading the player.

The portable `session-ui.fixture` tests use the labels `Press` and `Clicked`. This example steps once to show the controls, clicks the button, and captures the result:

```jsonl
{"command":"step","ticks":1}
{"command":"ui_tree"}
{"command":"find","label":"Press"}
{"command":"click_label","label":"Press","nth":0}
{"command":"run_until","condition":{"kind":"label_present","label":"Clicked"},"timeout_ticks":5}
{"command":"capture","path":"clicked.png"}
{"command":"quit"}
```

Check `error` on every reply. On success it is `null`. `tick` counts completed updates, and `frame` numbers the resulting images from zero.
`ui_tree` lists visible labels in `value`. Each entry has `object`, `text`, `screen_rect` (`x`, `y`, width, height) and `visible`.
`find` and `click_label` prefer exact text. If there is no exact match, they look for a case-insensitive substring.
`nth` selects a match counting from zero and defaults to the first. A successful `click_label` reply identifies the target and queues a move, press and release at its centre.
Use `run_until` to check the result after presentation. Its conditions are `label_present`, `label_absent`, `label_text_matches` and `tick_reached`.

`timeout_ticks` includes the final update. If the condition holds when Play presents that update, the wait succeeds. A limit of zero times out immediately without advancing.
A failed wait returns an error such as `condition timed out: label_present:Clicked`. Read `ui_tree` and request a `capture` to inspect that tick before stepping again.
A `step` or `run_until` reply arrives only after the viewer's presentation of its own final update, so the reply describes the image just presented. If the viewer refuses that update, Play replies once with `settings refused: update discarded before presentation` and discards the rest of the step or wait without replaying it; the consumed tick stays counted and later commands work normally.
Step at least once before sending `capture`. An earlier request returns an error and leaves scheduled files untouched.
Capture paths are relative to the player process unless absolute.
Play reports success only after writing the PNG. If the write fails, the reply names the frame and path, then Play ends the session with the same error.
If the viewer cancels a capture, Play replies with an error. A later capture of the same frame writes only its own file.

Direct input commands acknowledge the input when Play accepts it. Use `step` or `run_until` to observe its effect.

```jsonl
{"command":"key","name":"space","action":"tap"}
{"command":"text","text":"café"}
{"command":"pointer","x":24,"y":16}
{"command":"click","x":24,"y":16,"button":"left"}
{"command":"button","button":"left","action":"down"}
{"command":"button","button":"left","action":"up"}
{"command":"wheel","dx":0,"dy":-2}
```

Key actions are `down`, `up` and `tap`. `shift`, `control` and `alt` press the left key; `rightshift`, `rightcontrol` and `rightalt` press the right one.
`button` presses or releases a button where the pointer is, so a drag is a press, some `pointer` moves with steps between them, and a release. `wheel` scrolls by lines.
Buttons are `left`, `middle` and `right`. An unknown key or button returns one error and leaves the connection open.

`--key`, `--move`, `--button`, `--click`, `--wheel` and `--capture` run at their scheduled game frames and produce no socket replies.
A failed scheduled write stops Play and closes the socket without replying to the unfinished command. Play reports the frame and path.
For example, with `--capture 0:first.png`, sending `{"command":"step","ticks":2}` writes `first.png` at frame 0 and returns one reply at frame 1, tick 2.

In a session, `--frames` limits neither scheduled input nor captures. The client controls how far Play advances.
For example, with `--frames 1 --click 1 32 32`, step three ticks to process the press at frame 1 and the release at frame 2.
Quit or disconnect ends the session. Play reports any unwritten scheduled files after closing the socket.
To finish, send `{"command":"quit"}` and read the final reply. Play closes the connection after that reply, so the client can read to EOF without closing its end first.
Closing the connection during a long step ends the session without waiting for the remaining ticks. Closing only the client’s write end still lets it read the pending reply. On shutdown, Play removes the path only if it still identifies the original socket. If writing a reply takes more than one second, Play closes the connection.

`--player-font NAME=FILE` supplies bytes for a built player's font with the exact plan name when that font has a zero-length embedded range, for example `--player-font LegacyRuntime=/path/to/font.ttf`. Repeat it for additional names; duplicate or empty names and missing file paths are rejected. Embedded font bytes remain authoritative. A zero-length font uses its exact-name override when supplied, otherwise the bridge's bundled Liberation Sans Regular 2.1.5 face. The font is embedded in `Disunity.Play.dll`, so built players do not depend on host font installation or font discovery. The supplied file path is read by the managed player loader. This option applies only to `--player`; project `--font FILE` behavior is unchanged.

The bundled face is unmodified Liberation Sans Regular from Ubuntu `fonts-liberation` 1:2.1.5-3build1. Its copyright, reserved font names and complete SIL Open Font License 1.1 are embedded beside it in `Disunity.Play.dll` and are available as `Disunity.Play.Assets.LiberationSans-OFL-1.1.txt`; the asset provenance is in `Disunity.Play.Assets.LiberationSans-provenance.txt`.
Each `--arg VALUE` (repeatable; each value is one argument, in order) is part of the player's command line: `Environment.GetCommandLineArgs()` returns the player's executable path first, then the `--arg` values, for example `--arg game.zip --arg -headless` for a game that loads the save named on its command line.
`--seed N` seeds the game's `UnityEngine.Random` before the player's startup hooks and scene run, so two runs of one seed start from the same generator state; without it the generator seeds itself differently on each run.
`--trace-lifecycle SCRIPT` adds managed callback begin/outcome rows for every component whose full script type exactly matches `SCRIPT` (ordinal comparison) to standard error, capped at 512 rows. For example, `--trace-lifecycle NetworkComponent`; the option travels in the host's Play request and does not change the player's command line. Each line is limited to 512 characters, and exception text is excluded.
The executable path is the engine's choice: the data directory's parent joined with the data directory's name without its `_Data` suffix, plus `.exe` for a Windows player.
The run logs it as `command line: ...`.
Each step prints a `[player]` line, along with what the plan or the loader leaves out, so the last line before an error is the step that failed, and the error names the hook, component or frame.
A built player also logs `[startup] <stage> <ms> ms` wall-clock durations measured with monotonic clocks.
In a window `pre_first_update` spans from CLI entry to the first update; `first_dispatch` covers that update's scheduler and managed callbacks, excluding the render call.
After game update 30 completes (frame 30 in `--capture` numbering), `[startup] f30 <ms> ms` reports elapsed time from CLI entry; runs with fewer than 31 frames have no `f30` line.
Substages are inclusive where nested: import reads and decodes are part of planning, managed load stages are part of `run_slice`, and player shader totals cover work before the first update.
Player scripts reuse field names from their decoded layouts during planning, including in arrays of records. Resource plans and their sidecar JSON keep the same format.
Once the scene and resource plans exist, each distinct plan difference that concerns a shader (a material that names no shader, a material whose shader reference did not resolve, or a shader that did not plan) is printed as a `[player] shader:` line, up to 40, followed by a count of the rest.
These are the causes of the materials that load with the fallback `Hidden/InternalErrorShader`.
Builds go to `target/play/player`, and game assemblies that give native code delegates for `[MonoPInvokeCallback]` static methods are rewritten into `target/play/player/callback-cache` so those delegates stay callable (see `docs/csharp-games.md`).

Play reuses a stamped bridge only when its build inputs match and its runtime files are present.
The active target in `Disunity.Play.deps.json` must list the bridge, `Disunity.Engine`, `Mono.Cecil` and `System.Configuration.ConfigurationManager` as runtime assemblies.
Play checks for each runtime DLL beside the bridge and for `Disunity.Play.runtimeconfig.json`.
An incomplete cache triggers one build. If the output is still incomplete, preparation fails before the managed host starts and leaves no build stamp.

Player resource catalogs and their sidecars are reused from complete generations under `target/play/player/resource-cache`.
The generation key uses the exact script layout bytes, the resource importer revision, the running executable's path, size and modification time, and the input paths, sizes and modification times, including external and stream files.
A `[startup] resource_cache hit` skips resource planning when all key fields match and the generation is complete; a missing, incomplete or changed-key generation reports `miss` and is rebuilt.
After an atomic publish, the cache retains only the new generation and its publish lock, removing older generations and staging entries.
Delete `target/play/player/resource-cache` manually to reclaim disk space or after replacing input bytes while preserving their sizes and timestamps.

A player that imports a native library it does not ship for this platform, such as Old World's Wwise `AkSoundEngine`, loads its own `Plugins` file when there is one and otherwise the engine's substitute from the engine library's directory (the silent Wwise library, which `--player` builds there).
See "Player native plugins" in `docs/unity-projects.md`.

`--report-each-frame` prints the GPU report after every game frame of a run, in a window or not, not only at the end (the counts are the run's so far, except the stand-in census, which is the frame's own). It also enables the dispatch texel probe, including its extra render variants and texture readbacks; without the flag, dispatch traces retain their CPU-side fields and omit texel counts.

`--update-phase-timers` is off by default. For a windowed `--player` run, `[upd]` reports phase wall time per submitted update. `advance` is inclusive of dispatch, synchronous drains and managed rendering; `sync_drain` and `drains` give inclusive drain time and count. `total` runs from the previous submission, `gap` is time before the update, and `screen=current` means the submission wrote the game screen. `[upd-summary]` reports midpoint median and nearest-rank p90 by phase. Updates marked `dropped` are excluded from the summary.

Each synchronous drain lends its renderer, material and camera tables to successive segment builds.
The `sync_build_counts` row of `[drain-phase]` includes the number of completed segment builds and the renderer and material table sizes.
A synchronous segment's record slots use its original record extent, captured before refusal recovery prunes records, and carry surviving original ordinals through texture and record filtering.
Recovery checks of individual textures and records do not use slot mappings; only the compacted retry build does.
An ordinary build retried after reclaim remains unmapped because it rebuilds the full frame.
Refusal handling can filter the segment’s records and texture inputs without altering the next segment.

Each scene mapping adds one group of counters to `[upd]`.
`renderer_list_ns` measures the time Play spends resolving renderer and shadow lists.
`mesh_list_ns` measures the shared list builder for direct and batched mesh draws.
`renderer_list_calls` and `mesh_list_calls` count attempts, including those that return no draws or report an error.
A batch rejected by the layer mask counts as one mesh attempt.
These counters describe mapping. A single call can produce several draws, and a mapped list can later be replayed.

The same group reports whether the renderer cache that Play keeps from one update to the next hit.
`renderers_reused` counts the renderers whose view, mesh, material slots and texture readings were unchanged, so only their placement was recomputed.
`renderers_remapped` counts the renderers mapped from scratch. `remap_new`, `remap_view`, `remap_mesh`, `remap_slots` and `remap_readings` split it by reason and sum to it.
`remap_new` is a renderer with no cache entry, `remap_view` one whose view changed apart from its placement, `remap_mesh` one whose mesh resolves differently, `remap_slots` one whose material slots map to other materials and `remap_readings` one whose texture readings changed.
`renderer_cache_dropped` is 1 when at least one held mapping was discarded because its renderer left the snapshot. The other mappings stay. `renderer_cache_prev` and `renderer_cache_now` are the previous and current renderer counts.
The first update has nothing to drop and reports 0.
`per_draw_builds` counts per-draw layers built, `main_light_picks` and `light_agreements` count the main-light picks and camera light agreements worked out rather than taken from the memo, and `renderer_mappings` counts renderer slot lists mapped rather than taken from the drain's cache. `retained_lists`, `retained_candidates` and `retained_culls` report the retained list, candidate and cull counts after the pass. `retained_drop_ns` measures nanoseconds spent dropping stale retained entries during that pass.

During the subsequent offscreen build, `renderer_list_plan_ns` and `mesh_list_plan_ns` measure attempts to plan lists that missed replay.
Each timer includes the replay check and excludes nested constant packing.
`renderer_list_plan_calls` and `mesh_list_plan_calls` count these attempts, including refusals in the initial offer.
Replay hits, empty lists, camera UI and lists with mixed producers contribute to neither pair.
Recovery uses separate measurements. The attempt counts can therefore differ from `lists_built`.

Each update also reports `encode_counters` groups after the viewer has admitted and encoded its frame: `operations_validated`, `operations_reused`, `draws_validated`, `draws_fresh_checked`, `draws_packet_reused`, `draws_recorded`, `bundles_built`, `bundles_executed`, `passes_begun`, `draw_ops_fresh`, `draw_ops_unremembered` and `draw_ops_changed`.
`operations_reused` counts operations admitted without their own checks because the same operation was admitted unchanged before, and `operations_validated` counts those checked in full.
A draw operation checked in full is also counted by why its remembered admission did not apply: `draw_ops_fresh` when its recording was never admitted before (the operation was authored this update), `draw_ops_unremembered` when it was admitted once and nothing is remembered yet, and `draw_ops_changed` when it differs from what its recording remembers.
`draws_recorded` counts draws recorded one at a time. `bundles_built` and `bundles_executed` count draw lists recorded as render bundles and replayed in a pass, so a hit on the replay shows as `bundles_executed` with few `draws_recorded`.
Each thread that admits and encodes reports its own counts: the render thread reports at the end of every frame it draws, the offscreen build thread reports after each profiled job, and main reports when the update completes. The waiting thread merges the offscreen build thread's group into its current update, so an update can carry several groups per thread. The render thread's groups land in the update that is current when main collects its finished frames, so an update can carry the groups of several frames, or none. Groups collected into an update that is then refused for its memory budget are discarded with it. A group appears only when update timers are on.
The window report gives each key's per-update samples, sum, median and p90 under `encode_counters`; a key absent from the log has no entry.

For a reused draw operation, `draws_fresh_checked` counts distinct packets checked for fresh geometry and bindings. `draws_packet_reused` counts distinct packets whose earlier check still applies.
For example, one operation can draw A, B, A, B. Its first reused admission checks two packets and reports `(2, 0)`. With both checks cached and the backing unchanged, the next admission reports `(0, 2)`.
The registry still checks declared accesses and versions. Replacing a backing invalidates cached freshness checks. These counts measure work, not elapsed time.

The list planning timers are part of `offscreen_offer_plan`, which also covers other records in the initial offer.
Read `offscreen_offer_pack_constants` separately for packing. `offscreen_offer_targets`, `offscreen_offer_upload` and `offscreen_offer_finish` cover target preparation, upload planning and the final assembly steps.
All five `offscreen_offer_*` timings use seconds on `[upd]`.
The window report sums repeated fields within each update, converts times to milliseconds in `details_ms` and sums calls in `counters`.
Adding these nested timings to `build` would double count them. They do not predict the savings from a cache change.
For complete per-offer coverage, `details_ms.unattributed_list_plan` is `offscreen_offer_plan` minus both list-planning timers, summed per update and excluding dropped updates.
Each `offscreen_offer_targets` starts a new build. The report emits this residual only when every build has one plan and both list timers. A timer from another build cannot fill a gap.
A cache comparison requires all three terms to reconcile, and over-attribution beyond 500 ns of seconds-field rounding per offer is an error.

Each offscreen build can append a group of counters to `[upd]`, including builds during synchronous drains.
For a complete update, sum `lists_replayed` and `lists_built` across all groups on that line. `[drain-phase]` repeats the drain details.
These counters count `Draws` records, including lowered mesh draws. Diagnostic checks during recovery add no lists. The successful rebuild contributes its lists even though `offscreen_offer_plan` and `offscreen_offer_finish` cover only the initial attempt. Use `build` for the time including recovery.

For each complete update, Play prints a separate `[list-runs]` line for each offscreen build, including builds with no lists.
Match `F42 offer0=0` to the first group of counters on `[upd] F42`. The index starts at zero each frame and continues across drains.
Dropped updates omit these lines. The numeric groups on `[upd]` and `[drain-phase]` keep their original format.

`list_runs` identifies the positions of `Draws` records in the successful build after recovery.
Positions start at zero and each range excludes its end. For example, `0:1,3:5` covers slots 0, 3 and 4.
A dash means no lists. A build without lists can still draw a camera. Check `draws_planned` on that offer.
Use `records_planned` plus `records_reused` for the total record count. Matching positions alone do not establish reuse.

`replay_sync` identifies the current build: 0 for an ordinary frame, 1 for a synchronous segment. Check each group before summing:

- `replay_eligible + replay_disabled = lists_replayed + lists_built`. Eligible lists attempted a lookup, including misses.
- `lists_built` equals `replay_disabled` plus all `replay_missing_*` counts, `replay_effects`, and the `replay_stamp_*` counts other than the three parts of `replay_stamp_list`.
- `replay_effects` equals `replay_effects_imports + replay_effects_tracker + replay_effects_constants`.
- `replay_stamp_list` equals `replay_stamp_list_shape + replay_stamp_list_draws + replay_stamp_list_values`.

`replay_missing_none`, `replay_missing_ordinary` and `replay_missing_sync` count absent entries by the build kind that kept the lists a lookup consulted. An ordinary frame consults the last ordinary build and a synchronous segment the last segment. A kind that has not published yet counts as `none`, so an ordinary frame after a segment never reports `replay_missing_sync`.
Consecutive ordinary builds with equal list counts look up lists in draw order. Other transitions use the record index.
`list_runs` always reports current record positions, including when a list moved and replayed.
A missing entry alone cannot establish that the preceding build of the same kind had a reusable entry there.
For a present entry, only the first differing stamp input counts. `replay_effects` counts matching stamps whose effects could not be applied.
Its parts name the first check that refused them: `replay_effects_imports` when a texture or buffer import gave another allocation, `replay_effects_tracker` when an allocation the list touched was at other writes or versions, and `replay_effects_constants` when the list's constant blocks would not land where they did.
`replay_stamp_list` counts entries whose retained list differs from the frame's list. Its parts name the reason: `replay_stamp_list_shape` when the record is not a draw list or its camera UI, target, raster, front face or number of draws differ, `replay_stamp_list_draws` when the draws are as many but one differs in renderer, slot, material override, pass or instances (a reordering counts here), and `replay_stamp_list_values` when shape and draws agree but values in the draws' layers or the list's layer differ in names that more than constants read.
`replay_repacked` counts replayed lists whose only changed inputs were values their constants read: a global, a per-draw value, a renderer property block, a material property or the list view. They kept their operation and packed those constants again. They are part of `lists_replayed` and `replay_eligible`, and are not misses.

For a windowed retained update, `prior_submission` follows the oldest incomplete frame ticket at tick entry.
Its values are `none_pending`, `completed_during_tick` and `still_pending`.
On the first offscreen build that enters `OverBudget` recovery during that tick,
`budget_submission` independently follows the oldest incomplete ticket at refusal until recovery returns.
It reports `none_pending`, `completed_during_recovery` or `still_pending` once, including on retry failure.
Only submitted updates emit `[upd]`. Completion reflects callback observation and depends on device polling.
Neither sample waits or polls the device, measures GPU execution time or contributes to phase totals.

The ordered graphics fields appended to `[upd]` report exclusive wall time in seconds.
Ordered graphics building, submission, and CPU result application count toward `render`; snapshot and adapter work count toward `scene`, and read resolution and settling count toward `wait`.
`sync_drain_exclusive` counts toward `render` and excludes time in nested spans.
`driver_step` counts retained driver setup, diagnostics, and capture bookkeeping toward `scene`.
`other` is the time outside the named spans, including the unmeasured part of `gap`.
`mesh_rows_reused=true` means Play kept the mesh rows of the last accepted presentation.
Play still checks resource generations and revisits the scene tables for changed resources or unresolved objects. The scene tables keep an entry for each listed object and update in time proportional to the objects that changed: they compare an unchanged frame with the last one by walking both lists together, and they place again only objects whose view changed, new objects, objects using a changed texture or a mesh whose content appeared or went, and objects the viewer does not show yet. Removed objects are dropped from the same entries, with no per-frame set of all ids.
The parts of the scene step, `presentation_export`, `scene_fetch`, `ui_prepare`, `scene_tables`, `ui_update` and `lights_camera`, nest inside `play_scene` and report their exclusive wall time in the scene phase. `play_scene` keeps only the time outside them and outside `snapshot` and `adapt`.

For the UI work inside `extract_ui_refresh`, `[upd]` reports `ui_leaf_patches` in objects and `ui_whole_refreshes` in partitions. `ui_fallbacks` counts the subset of whole refreshes that followed a failed patch. `ui_canvases` and `ui_draws` give the totals, and `ui_changed` lists each canvas that was refreshed. See the [prepare profile](../disunity-ffi/abi/prepare-profile.md) for the counting rules.

`[advance-phase]` partitions the host advance into scheduler, dispatch, callback check/resume and trailing render. The `managed_attribution` JSON rows report nested managed timings: `ticks` excludes timed children and `inclusive` includes them. The `native_textures|readable|alive`, `native_textures|unreadable|alive`, `native_textures|readable|collected`, `native_textures|unreadable|collected`, `native_textures|readable|destroyed` and `native_textures|unreadable|destroyed` rows report texture counts in `calls` and native main-memory bytes in `value`; they exclude GPU memory and managed copies. Camera bins use the first and last explicit camera and the first read as boundaries. `[update-views]` counts views the offscreen build cache actually made and reused during advance. `[native-mutate]` samples one in 1024 mutations and separates store-lock acquisition from work under the lock. Managed and native attribution is emitted after advance. Timings are update-thread wall time; CPU reads and polls can include GPU waits. Example: `play --player /path/to/Game_Data --size 1280x720 --update-phase-timers`. For each synchronous drain, `[drain-phase]` lists the drain's spans in order, from its snapshot to the drain end. A synchronous pixel read stages only the requested rectangle for ordinary color formats, and publishes its result before managed code can issue the next blit.

`--screen FRAME:FILE.png` (repeatable, like `--capture`, and several files may name one frame) plays the run in a windowless host with no display and writes the image after game frame FRAME (counting from 0) to FILE as an RGB PNG: the newest image of the screen with the game's UI over it, at `--size` (the window's default, 1920x1080, when it is not given).
Each file is written when its frame's capture is delivered (`frame N captured to FILE`), and the run fails naming any frame that was not written.
It takes `--frames` (one by default) and `--fixed-dt` (60 Hz by default) like a window run, and no `--key` or `--capture`, which make a window.
The screen is what a command buffer's `CameraTarget` draws into when no camera texture names it, so the option needs a game whose scripts draw into the screen.
A FRAME that is not among the `--frames` run is refused before the scene starts.
A FRAME whose work drew nothing into the screen gets the image of the last frame that did, and an error (`no screen image after frame N`) when none has.
A frame or flush the GPU refuses whole, or whose work goes without an allocation the storage budget refuses (a render texture; a texture or mesh upload the budget refuses is asked for again, see "The storage budget"), ends the run at that frame with an error naming the refusal and a non-zero exit, and writes no screen file for that frame or after it: the image such a frame would show is the last good one, which looks valid.
The report still prints, and `refused whole` and `failures` keep counting what was refused.
The UI is the screen-space overlay the world holds at FRAME, laid out for the screen's size (see "Windowless runs" below); a world with no overlay canvas gives the screen as it is.
The player reads the same size as its `Screen`.
A plain `--player` run without `--session`, `--screen`, `--size`, `--capture`, `--read-target` or scripted input has no viewer and no screen. It advances the game and does its offscreen work on the player's own device.

### Reading a record's target

`play --player DATA --read-target FRAME:RECORD:FILE.png` (repeatable) writes the target of one record of a frame as it stands right after that record, to compare each pass of a frame with an original capture:

```sh
cargo run -p worldrunner-play -- --player OW_Data --frames 43 --size 1920x1080 --read-target 42:0:first.png
cargo run -p worldrunner-play -- --player OW_Data --frames 43 --size 1920x1080 --read-target 42:17:opaque.png --read-target 42:23:fog.png
```

- `FRAME` counts from 0 like `--screen`; `RECORD` is the index into the frame's adapted records, the numbering of `[gpu] frame F record R ...` lines.
  The two numbers and `FILE` are split at the first two colons, so `FILE` may be `C:\out\a.png`; it must end in `.png`.
- For every frame that has a `--read-target`, the run prints one `[gpu] frame F record R KIND ...` line for each record of the frame on standard error, before the frame is built, with the record's kind, its target texture, size and depth bits, and the id, size and depth bits of the depth attachment when that is another texture than the target. A depth read is the depth the record rendered with, so a record that draws into a colour texture with a depth texture of its own reads that depth texture.
  Run once with any record to find the numbers, then ask for the ones you want.
  The numbering follows the frame path only: a script's flushes build their own, smaller record lists, which are not numbered.
  The numbers stay the same between runs of one player, scene, flags and `--fixed-dt`, and may change with the game or the engine.
- When target reads select a frame, the run also reports admitted raster rows: color and resolve views, attachment effects, per-draw slot state and a fullscreen row, each with its frame, stage, occurrence, `original-record` and `source-id-trust`. Join a row to the adapted record list by frame and original record only when the row marks that origin as trusted; an untrusted origin leaves the join unresolved.
  Attachment rows describe load (including clear), store and resolve destination. Draw rows show the checked geometry ranges and, per bound slot, the color write mask and effective blend state. Attachment effects stay separate from draw eligibility.
  Write eligibility is `true` only for a checked nonempty mask with nonempty element and instance ranges, and `false` only for a checked empty mask or empty range. An absent checked target state prints `write-eligible=unavailable`, `write-mask=unavailable` and `blend=unavailable`: unavailable evidence is unresolved, not false. A disabled blend alone does not make a draw ineligible.
  A permitted write cannot establish fragment coverage or that any pixel changed. These rows are printed before submission; require a successful capture before treating them as evidence of execution.
  Standalone copies, resolves and compute writes are outside the raster report. Missing or unavailable rows cannot establish that a texture was unchanged.
- For the selected standalone frame, `[gpu] frame=F admitted packet` lines describe the declared work before submission. Match the stage, level and occurrence to `op`, the zero-based position in the full packet. Detached reads share the `trailing-consumer` position after the last operation.
  For each allocation, `first` and `last` include both endpoints. `peak` counts simultaneous allocation spans. Each `hazard` names the two positions and the allocation they share. These observations do not establish that storage can be reused.
  `unused` counts candidate producers whose outputs have no declared consumer. The report protects readback destinations and leased resources. A raw raster callback, incomplete export information or a failed check makes the count unavailable. The report never skips or reorders work.
- The read takes the record's target at mip 0, layer 0: the target of a camera render, a blit or a copy, the texture mips are generated for, or the first colour of a clear, a draw list or a procedural draw.
  A read is a copy recorded in the frame's own submission right after the record, so it sees what the records up to that one drew, and the final image of the frame is the same with or without it.
- Colour goes to `FILE` as an 8-bit RGBA PNG, top row first.
  A float target (`Rgba16Float` and the like) has its red, green and blue clamped to 0..1 and encoded as sRGB, so linear 0.5 becomes 188; an 8-bit target is written as stored.
  Values above 1 clip.
  Alpha is never sRGB encoded: a float alpha is clamped to 0..1 and rounded to 8 bits, so 0.5 becomes 128, and an 8-bit alpha is written as stored.
  A format with no alpha channel writes alpha 255, and a one-channel float target is grey with alpha 255.
- Depth goes beside it, to `FILE.depth.png` (for `a.png`, `a.depth.png`), as a 16-bit grey PNG of the stored value: 1 is near and 0 is far, because every player run draws with reversed depth, and the value is not linearised.
  The target must have a depth buffer whose depth aspect can be copied (`Depth32Float`, `Depth32FloatStencil8`, `Depth16Unorm`); a 24-bit depth buffer cannot be.
- Two reads may not write the same file. A read whose colour or depth file is another read's colour or depth file is refused before the scene starts, in either order: `--read-target 1:0:a.png --read-target 1:1:a.depth.png` is refused because both write `a.depth.png`. Paths are compared as written, so `out/a.png` and `out/./a.png` count as different files.
- Play prints `[player] read-target frame F record R KIND colour|depth WxH FORMAT -> FILE` for each colour or depth PNG it finishes and flushes successfully.
- A read that cannot be made is named and counted in the report's errors, never skipped silently: a `Globals` record (it draws nothing), a record past the end of the frame, a frame with no work, a depth buffer that is missing or cannot be copied, and a frame the build refused records of (it is built again without the reads, since removing records changes the numbering).
  A read that wrote a file but not the other one (no depth buffer, or a depth-only target with no colour) does not fail the run; a read that wrote no file makes the run exit with an error after the other files are written.
- The option needs `--player` and a run with no viewer: it takes no `--screen`, `--key` or `--capture`, which show their frames through the viewer, and a FRAME that is not among the `--frames` run is refused before the scene starts.
  `--size` sets the size of the screen the player's `Screen` reports and the run draws its screen in, 1920x1080 when it is not given.
- Stand-ins, time and `--global` values change a frame: use the same flags and `--fixed-dt` as the run you compare with.
  Do not take frame timings from a run that has reads.

### Depth range

Every player run draws with reversed depth: near is 1 and far is 0, depth clears to 0, a pass's `ZTest LEqual` is `GreaterEqual` (and `Less` is `Greater`), a shadow lookup's comparison is `GreaterEqual`, and a camera's `unity_MatrixVP` maps near to w and far to 0.
There is no setting for it, so the GPU side and the managed side cannot disagree:

- `prepare_player`: Stops at startup with `NoSpirvPrograms` when a player has shaders but none with Vulkan, and writes `"reversed_z_buffer": true` into the bridge's request, so the managed `PlayerDevice` declares a reversed depth buffer (`SystemInfo.usesReversedZBuffer`).
- `OffscreenState`: Clears depth to `1 - d`, reverses depth tests and the shadow comparison, and negates the constant and slope terms of a depth bias.
- `clip_from_gl`: The adapter builds the clip space of every camera render and renderer list view with it.
  It also negates clip Y, ahead of the negation every compiled player stage applies, so the scene's up lands in the last rows and a render texture's rows are bottom first like a stored texture's (a shader's texture coordinate, a pixel read and a blit then agree on which row is which).

Forward depth gives constant camera textures.
The evidence is an Old World RomeTurn42 run, frame 16 (board 133, posts 3214, 3220 and 3238).
With forward depth (clear 1, `ZTest LEqual` as `LessEqual`), every camera texture held one value across the screen: the normals were exactly (0, 0, -1, 0) and the depth 0.0076.
With reversed depth and the request field declaring it to the managed side, the normals varied across the screen (mean z -0.99) and real geometry won the depth test.

`_ZBufferParams` is the projection's near and far planes as `(f/n - 1, 1, (f/n - 1)/f, 1/f)`, the reversed-depth pair, and `unity_MatrixInvV` is the inverse of `unity_MatrixV` (see `builtins` for the captured run's evidence and for what is still left missing). `glstate_matrix_projection` shares `unity_MatrixVP`'s reversed depth. It also shares its clip Y, for every camera: one that renders to a texture and one that presents to the screen get the same matrix. Command-buffer setup preserves the existing attachments and `CameraTarget` binding. Render textures and the screen both store color and depth bottom first and use `_ProjectionParams.x = -1` for screen-space sampling.
A depth clear record maps its value d to 1 - d, so a record that clears to 1 stores 0.
A windowed player run (`--size`, `--capture` or `--key`) draws the same way.

### Supplying a named global for one run

`play --player DATA --global NAME=v0,v1,v2,v3` gives the global `NAME` a value for one run of a player's offscreen work, headless or in a window, for example `--global unity_LightData=1,1,1,1`.
The option is repeatable, one name each (a name given twice is refused), and it is off by default: a run without it is unchanged.
`NAME` is letters, digits and `_`, not starting with a digit.
The value is one to four finite floats, comma separated; the components left out are 0.
A malformed name or value is refused at startup, naming the option and the text it refused.

Each value goes into the globals a frame starts from, as a fallback exactly as the host's main light does (`Mapper::new`).
A name the world's own globals already hold keeps the world's value, and a `SetGlobal` the script records replaces the supplied value from the place in the frame where it is recorded.
A global the script writes directly (`Shader.SetGlobalTexture`, `SetGlobalFloat`, `SetGlobalVector`, `SetGlobalMatrix`, `EnableKeyword` and the like) reaches the host the same way: the world puts a `SetGlobal` or `SetGlobalKeyword` for each name written since the previous record in front of the next record, so a draw reads the value the script had set when it recorded the draw and not the one the frame ends with.
A global an executed command buffer sets (`CommandBuffer.SetGlobalTexture`, `SetGlobalFloat`, `EnableShaderKeyword` and the like) is such a direct write, so it also stays in the state every later take starts from.
Only a global set to a temporary render texture is a recorded `SetGlobal` that ends with its take.
`tests/persistent_globals_gpu.rs` (in `offscreen/tests`) checks this on a real adapter with two takes: the first sets a global to a filled render texture and the second draws two quads that sample it, with no stand-in.
The world also puts a record for each name written after the frame's last record at the end of the work, and the state the frame starts from is the world's global state as it was before the frame's first write, so a draw before a write reads the value the script had set when it recorded the draw.
A supplied name that is also `_MainLightColor` or `_MainLightPosition` takes the place of the host's light for that name.
A value a draw reads for a name comes from the first of these that has one: a `SetGlobal` recorded before the draw, the world's own global, the `--global` value, the host's main light (for the two light names), and last the default the shader declares for the property.
The declared defaults of the two light names and of every supplied name sit below the globals for that reason (`Material::below_globals`); the declared default of any other name keeps its place above them.
The value is stored as a four-component vector, so any constant-buffer member of one to four floats that reads the name packs its leading components.
The option does not say what any name means or holds; it only puts the value you give where a constant no layer sets would otherwise pack as zero.
`unity_LightData` is the exception to that example: in a frame with a directional light every draw sets it itself, per draw and above the globals, so `--global unity_LightData=` reaches only the draws of a frame with no directional light.

The run's GPU summary has one line when any value is supplied, for example `[gpu] globals supplied for this run: unity_LightData=(1, 1, 1, 1)`, which lists each name with the components given.
A windowed player (`--size`, `--capture` or `--key`) installs the same offscreen host on the viewer's device and applies the values as a headless run does, so `--global` is accepted there.
A run that is not a `--player` run (an original game) has no offscreen work, so `--global` is refused there too instead of being dropped.
The path is `PlayerLaunch::globals` to `PreparedPlayer::globals` to `PlayerGpu::headless` (`PlayerGpu::shared` for a window, through `window_gpu`) to `Settings::supplied` to `Mapper::new`.
`tests/supplied_gpu.rs` draws a synthetic shader that writes a constant-buffer member named `unity_LightData` as colour on lavapipe: it reads 0 with no option, the supplied value with the option, and the recorded value when the script records the same name.

## Windowless runs

`play --player DATA --screen FRAME:FILE.png` runs the window's driver without a window.
`play_player_windowless` makes the viewer's `SharedGpu` (`SharedGpu::headless`, so there is no event loop and no display), builds `PlayerGpu` on its device with `window_gpu` and `SharedDevice`, and plays the scene in `RetainedHost::windowless` with the same `PlayerRetainedDriver` and `WindowScript` that `play_player_window` runs, so there is one path from the world to a captured frame.
The loop calls `WindowlessRetained::frame` and `poll` until the script closes the session, and fails when no frame is submitted for five minutes or a capture does not arrive in that time.

The viewer and Play's program storage share one device memory census, which tracks live and reserved allocations. Play sets no separate limit on the viewer. Settings that need more than the free device capacity are refused. Play reports the refused generation, required bytes and available bytes. The last published scene stays available, and Play offers a later lighting update through the normal retained path.
The last published scene stays available. On the next update Play resends the UI overlay, even if the camera still has to wait for drawable geometry or a usable lens.
After a settings refusal, a direct session capture waits for the next submitted frame without advancing the game. It captures that frame unless newer work is queued. Scheduled captures keep their accepted generation.
If the UI plan and viewport are unchanged, Play reuses the prepared frame. Play offers new lighting when it changes.
A resize changes the presentation peak, so Play also tries the refused lighting again at the new size.
When the run ends, Play names requested frames lost to refused settings, including captures requested only in memory.
It also names frames whose captures were still pending when the viewer shut down, for example when the window was closed first.

The viewer renders at a fixed time (`RenderClock::Fixed`), so a frame does not depend on the wall clock.

Frame N is the image after game frame N.
The script counts game frames, not the viewer's updates.
After it asks for the capture of frame N it holds the game, the lights, the UI and the camera as they are until the capture arrives, so the image is N's even when the viewer takes several frames to be ready for it, and `--frames` counts game frames.
The UI is the frame's `UiPresentation` converted by `PlayerUi`, as in a window, with the render textures it reads offered from the player's device (`PlayerGpu::ui_offers`).
The viewer samples the screen in its opaque pass and draws the UI over it in the same submission, and nothing is copied through the CPU between them.
A windowless run that asks for a frame no work had drawn the screen by fails with `no screen image after frame N`: the viewer would show its stock scene in the screen's place, which is not a frame of the game.
A window shows the stock scene until the game draws.
While the player offers a game screen, the viewer draws the screen in place of the stock scene, so Play sends it none of the stock scene's meshes, mesh textures or objects, and converts only the textures the UI draws.
When the screen appears after a scene was sent, Play removes the objects and replaces the viewer's resource tables with the opening scene's white texture and material and no meshes (`SceneTables::release`), drops its converted meshes and the converted textures the UI does not draw, and the viewer frees what it held.
The viewer's scene keeps what the screen's frame still reads: its effects and lights, the camera (the window keeps following the game's camera, counted from the frame's own object list) and the UI overlay. Play does not read the viewer's picking.
If the screen goes away (a resize replaces its texture, say), the next update converts and sends the stock scene again from the start, so a screen that comes and goes repeatedly costs a full upload each time it returns to the stock scene.
Without a game screen the stock scene is sent as before. The viewer's bytes count against the storage budget (see "The storage budget"), so a scene Play does not send leaves that much of the card to the game.

With `test-support`, `play_player_windowless_paired_diagnostic` compares two stages of a frame listed in `PlayerWindow::capture_frames` or `PlayerWindow::capture_files`.
Pass two distinct `[x, y]` points from the top left, first the suspect pixel and then a control. Play matches the completed display capture to the original submission and reads its staged game screen on the same device, without requesting another capture or rendering again.
The result includes the ordinary captures and `PairedCaptureEvidence`. Compare `terminal_rgba8_srgb[i]` (the screen before the viewer draws UI) with `display.display_composite_srgb8[i]` (the displayed RGB) at the same index. Play accounts for the screen's bottom-first storage. Use `play_player_windowless_display_diagnostic` instead if you need to keep the unresolved terminal image.

The run prints `[player] ran N frames` and `[player] frame time: first X, mean Y, slowest Z, N frames` as a headless run does.
The time of a game frame runs from its update to its presented frame, or to its capture when it asked for one, and the viewer overlaps the GPU's work with the next update, so it is not the time of a submit-and-wait run.

## Offscreen work from a player

`worldrunner_play::offscreen` maps the offscreen work a player's scripts record in the world (camera renders into render textures, `Graphics.Blit` and `Graphics.CopyTexture`) onto `worldrunner-render-program`'s `OffscreenFrame`, so the player's own shaders draw it.
It is in `play` because it needs the world's types (`world-simulation`), the importer's readers for the player's serialized files (`unity-import`, a Tool crate) and render-program; `scene-viewer`, the one Host crate, may not depend on the importer.

- `GraphicsSnapshot`: `worldrunner_world_simulation::graphics::GraphicsSnapshot` holds what the frame's records reach: the cameras they name with their pose, the renderers those cameras may draw (every layer a camera's mask admits, not only the screen camera's), the set of renderers each camera render drew when the script called it (`renderer_sets`; an object a script switched on only around `Camera.Render` is in its set though it is inactive when the snapshot is taken), the materials and shaders of those renderers and of the blits, the render textures with their samplers, the global state, and the compute shaders and buffers the dispatches name.
  `DisunityHost::graphics_snapshot()` takes it directly from the engine image's world without serialization, and `GpuFlush::snapshot()` does the same inside a flush.
  Each call drains pending work.
  Both callers share the world's retained global section when replay starts from the same live global generation; an edit leaves held snapshots unchanged.
  Play reuses the mapped starting state while the world's global generation, the lights, the environment, the supplied globals and the texture revisions are unchanged. A new generation maps it again, even when the values are the same.
  Direct writes keep their place in the work list. Play compares the resulting shader values by bits, so a change from positive to negative zero reaches the next draw and a repeat of negative zero needs no new globals record.
  If several writes restore the previous values and keywords before the next record, Play omits the redundant globals record. This keeps later draw lists at their original replay positions. A draw between the writes still sees the intermediate state, including during a synchronous flush.
  A frame with no work still lists every live render texture, because the host gives back the render textures a snapshot omits.
- `OffscreenAdapter::adapt`: Loads each shader (`ShaderLoader`, or any `ShaderSupply`), uploads the meshes and stored textures the frame names through `Assets` (implemented for `DisunityHost`), and maps the snapshot with `adapt`.
  For ordinary frames and synchronous drains, the adapter scans material, renderer and global texture slots once. One pass over recorded work finds the meshes, stored textures and render targets to keep before uploads start. Stored textures and render targets can share a number without sharing an identity. Allocating a temporary again under the same name gives it a distinct identity, so earlier draws keep their own target.
  After registration, the mapper borrows mesh bounds, sub-mesh counts and texture availability from the adapter. Each call sees the latest replacements and evictions. Texture revisions and refusal reasons apply only to textures the snapshot requests.
  The adapter forgets empty and malformed meshes on the first snapshot that omits them. Uploaded meshes survive an idle frame unless the budget requires eviction. A generated mesh keeps its identity while resident and gets a fresh one when it returns after eviction.
  A mesh keeps its vertex channels under the numbers the host stored them with (0 position, 1 normal, 2 tangent, 3 colour, 4 to 11 texture coordinate sets 0 to 7; 12 blend weights and 13 blend indices of a skinned mesh), each as 1 to 4 floats, and its ranges become the sub-meshes by range number; a range that draws and is not triangles refuses the mesh by the name of its topology (`QuadTopology`, `LineTopology`, `LineStripTopology`, `PointTopology`).
  A stored 2D texture uploads all its stored mip levels in its sRGB or linear format, using native blocks where supported and decoding each level to RGBA8 where needed and supported.
  A record with no mip count uploads its base level; the offscreen uploader does not generate source levels.
  A stored texture is uploaded with its wrap along u, v and w, its filter and its anisotropy level as render-program's `SamplerState`; a stored 2D array (the record's `dimension` 5, of one layer or more) is uploaded as one source array holding every level of each layer, a stored cube (`dimension` 4) as one source cube of six square faces in the order +X, -X, +Y, -Y, +Z, -Z, each holding its whole mip chain, and a stored 3D texture (`dimension` 3) as one source volume of `depth` slices whose bytes are its mip levels one after another, each level as wide, as high and as deep as the base level halved and at least one texel.
  The four-byte `GraphicsFormat` 87 (the terrain atlases' normal, metallic and roughness maps, which has no `TextureFormat`) is stored blue, green, red, alpha: every array, cube and volume that holds it goes up as sRGB RGBA8 with bytes 0 and 2 of each texel exchanged, so a shader reads its red from the stored red byte (a plain 2D texture has no `TextureFormat` for 87 and is refused as unsupported), and `GraphicsFormat` 88 (a four-byte data volume) goes up in the order it is stored.
  A cube that is not six square faces (`CubeFaces`), a volume with more levels than its size has (`VolumeMips`), a cube or volume whose bytes are not exactly its levels (`Layers`, `Levels`) and a block-compressed volume (`Unsupported`) are refused by name, counted by format, and left out with the draws that read them; a draw whose shader declares a dimension the stored texture does not have (a cube slot over a 2D texture, a 2D slot over a cube or a volume, and the other pairs) is left out as `SlotDimensionMismatch`; a render texture brings the same from its `WorldSampler` wherever a property names it.
  Mirror once is read as mirror; an anisotropy level of 0 and 1 both read as none, a level above 16 as 16, and the sampler applies it only to a trilinear filter.
  The mip bias is not carried, since wgpu samplers have none, and a render texture read as the source of a blit or a copy is read with the fixed sampler.
  A blit of every pass (-1) becomes one record for each pass of the material's shader, in order.
  A blit, mesh draw or procedural draw reads its material as it stood when the script recorded it: the snapshot holds a copy of each earlier state of a material the script edited after drawing with it, under an id of its own, and the adapter maps it as a material (`tests/blit_material_gpu.rs` draws two blits of one material with a texture changed between them and reads each target).
  The adapter reuses mapped material layers while the material, shader and bound resource revisions match, and drops entries absent from the snapshot. Render-target usage and texture diagnostics are carried into each frame. World globals, property overrides and transforms are mapped for each frame.
  A blit with a material has no renderer and no camera, so the adapter gives it the identity as `unity_ObjectToWorld`, `unity_WorldToObject` and `unity_MatrixVP` (`blit_layer`, the frame's `blit_values`): its quad is in clip space, and a pass that places the quad by those matrices drew nothing before.
  A record that names a destroyed texture, camera or material, or something the host cannot supply, is skipped and counted by reason in the `Report`.
  A renderer the cameras can see that the frame leaves out is counted in `Report::renderers_skipped` (the `[gpu] skipped renderers:` line of `play`) by cause: `MeshUnavailable`, `EmptySlot` (a slot with no usable material before one that has), `NoMaterial` (no slot names a material), and, when the slots name materials but none of them can be drawn, the cause of the first one left out, `ShaderUnavailable` (the material's shader has no source or failed to load) or `StaleMaterial`. A skinned renderer with no root bone in the world has no placement and is counted as `SkinnedNotDrawn`.
  A dispatch is not a frame record: `Adapted::placements` says how many records come before it, and the render textures its properties name are in the frame.
  Only the synchronous flush runs a placed dispatch (see "Wiring a frame").
- Renderer sets (`GraphicsSnapshot::record_sets`): A camera render becomes a render-program `Camera` whose `renderers` holds its set (a renderer's id is its index in the snapshot's `renderers`), so the camera draws those renderers that its mask also admits.
  A camera render with no set, which the world leaves for a camera it cannot read, is skipped as a stale camera.
  Records that share a set share a camera of the frame, and the probe's scratch renders of a camera draw the same set.
  A culling record keeps the renderers of its set whose layer its mask admits and that are inside its planes (the world applied the mask when it made the set); a culling with no set keeps nothing.
  The set is what makes a bake work whose objects are active only around `Camera.Render`.
- Mesh draws (`OffscreenWork::DrawMesh`): A command buffer's mesh draw is drawn like one renderer of a renderer list with one sub-mesh, into the render target bound at its place in the frame (`SetRenderTarget`, an optional `ClearRenderTarget`) with the view and projection of the last `SetViewProjection` or camera setup.
  The host reads the mesh by the record's identity through `Assets`, as it reads a renderer's mesh, and the draw takes the mesh's channels, the material's constants and textures, the shader pass by index and the render state of the pass as a list draw does.
  The record's matrix is the object's `unity_ObjectToWorld` (and its inverse `unity_WorldToObject`); `unity_MatrixV`, `unity_MatrixVP` and `_WorldSpaceCameraPos` come from the view, and are missing before any view is set.
  The sub-mesh number is the mesh's range number.
  A `pass` of -1 draws every pass of the material's shader in order inside one draw, so a later pass blends over an earlier one; any other pass draws that one.
  A mesh draw is left out and counted in `Report::skipped` (and `skipped_by_kind` as `DrawMesh: <reason>`) as `MeshUnavailable` (the store does not hold the mesh, or it failed to upload), `EmptyMesh` (the mesh has nothing to draw, which also adds the `mesh with nothing to draw` census line when the mesh is read, or the sub-mesh has no indices), `NoSuchSubmesh` (the sub-mesh number is past the mesh's ranges), `NoSuchPass` (the pass is past the shader's passes), `UnboundTarget`, `PartialViewport`, `StaleMaterial` or `ShaderUnavailable`.
- Batch draws (`OffscreenWork::DrawMeshBatch`): A batch from a renderer list records its draw range's ordinary layer and the owning list.
  The ordinary layer must be in both the list's layer mask and its culling result's camera mask; a shadow list has only the camera mask.
  The managed drawing list separately checks the draw range's rendering-layer mask.
  The registered handle identifies the material at draw time.
  Batch and ordinary draws use the material's enabled keywords and the global keywords in force for the draw; batches also request `DOTS_INSTANCING_ON`.
  The missing and defaulted vertex channel counts only include inputs declared by the selected vertex stage.
- Viewports (`OffscreenWork::SetViewport`): A command buffer's viewport is the rectangle in pixels of the bound render targets that the draws after it cover.
  One rectangle applies to every colour attachment and to the depth of the bound set, which share the first colour's size at the bound mip (or the depth's, when no colour is bound).
  `SetRenderTarget` and a camera setup reset it to the whole target, and a binding that leaves nothing bound leaves the draws unbound before any viewport is looked at.
  A `DrawRendererList`, `DrawMesh` or `DrawProcedural` that reaches the target while the rectangle lies inside it (x and y at least 0, width and height above 0, x + width and y + height within the target's size at the bound mip) carries the rectangle in its `DrawRaster`, and the render program maps the draws' clip space to it with the pass's viewport; a rectangle that covers the target draws as if none were set, and one that has no area or reaches outside the target leaves the draw out, counted in `Report::skipped` (and `skipped_by_kind` as `<kind>: PartialViewport`).
  The host clears whole targets, so a `ClearRenderTarget` while the rectangle leaves part of the target uncovered is left out the same way.
  `Blit` and `CopyTexture` ignore it.
- Scissor and depth bias (`OffscreenWork::EnableScissor`, `DisableScissor`, `SetDepthBias`): A command buffer's scissor is a rectangle in pixels of the bound targets, from the bottom left as a viewport is, that clips the draws after it until a disable, a `SetRenderTarget` or a camera setup.
  Each `DrawRendererList`, `DrawMesh` and `DrawProcedural` record carries the scissor and the depth bias in force at its place in the frame as its `DrawRaster`, and the render program rounds the rectangle to whole texels of the attachments' mip, drops the part outside them and clips the pass's draws to it; a rectangle with no texel left draws nothing.
  A clear ignores the scissor, and `Blit` and `CopyTexture` do too.
  The depth bias is the pair (constant, slope) of the last `SetDepthBias`, held across target changes until the next one; the pipelines of the triangle draws take them as the constant and slope-scale terms of their depth bias as given (negated when depth is reversed), and a line draw has none.
  The units of the constant are the pipeline's and may not match the units a script means.
- `build`: `OffscreenState::build` for the adapted frame.
  When the budget refuses the frame as `ProgramError::OverBudget`, the host first gives back what the snapshot does not name and builds the frame once more (see "The storage budget"); only a frame that is still refused goes through the isolation below.
  When the state refuses the frame for a record (the refusal's `record` is the index of the record it was planning), that record is built alone with the globals in force for it through `OffscreenState::check`, left out and counted by the error's name if it is refused alone too, and the frame is built again, so a frame with k refused records costs k builds alone and k+1 builds of the frame.
  A record that builds alone was refused for what the records do together, and a refusal that names no record (a render texture, the frame's reads after its records) builds each render texture and then each record alone; the ones refused are left out and counted by the error's name, and the rest are built together.
  Isolation checks reuse the frame’s renderer, material and camera tables and substitute only the work under test.
  `check` plans a frame as `build` does and counts nothing as written, so a build that is never run does not make a render texture look written to a later frame, which would bind it with no stand-in and read zeros.
  `tests/rebuild.rs` holds these claims.
- `ShaderLoader`: Opens the serialized file a `ShaderSource` names under the data directory (a path that leaves it is refused), decodes the shader object, takes the chunks of its Vulkan platform and builds the `ProgramShader`.
  Sources are cached, failures included.
- `builtins`, `camera`, `light_data`: The per-draw values (`unity_ObjectToWorld`, `unity_WorldToObject`, and `unity_LightData`, which is `(0, 0, z, 0)` with `z` 1 when the main light affects the renderer and 0 when it does not; `light_data` has the rule: the main light is the first directional light whose culling mask shares a layer with the culling mask of the camera or culling result the draw comes from, and it affects the layers of its own culling mask) and per-camera values (`unity_MatrixV`, `unity_MatrixVP`, `_WorldSpaceCameraPos`).
  The module documentation gives the evidence for each name, how it is computed, and the names left missing with the number of the player's variants that hold them.
  `<texture>_TexelSize` is not one of the names left to the host: render-program fills any constant buffer member of that name with (1 / width, 1 / height, width, height) of the first level of the texture the draw binds under `<texture>`, unless a layer sets the member (Old World's terrain PVT normal pass reads `_GlobalTerrainLastHeightmap_TexelSize`, which the game never sets).

`play shader-census <player data directory>` loads every shader of a player through the loader and prints counts.
All 171 shader objects of the Old World player (Unity 6000.3.15f1) load as programs, with 663 passes.
It also prints how many loaded shaders have no pass with a `LightMode` tag and the passes by `LightMode`: in the Windows build's data 147 of the 171 shaders have none, and 603 of the 664 passes have no `LightMode`; `DepthOnly` (9), `SHADOWCASTER` (10), `UniversalForward` (13) and `DepthNormals` (8) are the largest tagged groups, and no pass is tagged `SRPDefaultUnlit`.

`unity-import player-shader-builtins <player data directory>` is the aggregate measurement the built-in names rest on; see [the importer guide](../../docs/unity-projects.md).

Vector arrays and matrix arrays (`PropertyValue::VectorArray` and `MatrixArray`) are carried by name like the single values.
An array the global state holds when the frame starts, one a command sets with `OffscreenWork::SetGlobal` (a direct write is ordered in front of the next record as one) and one a dispatch holds is copied into the constant buffer member of its name in element order, each matrix column by column.
A command's array applies to the records after it until another command sets that name.
A pass that declares fewer elements than the array holds is not drawn: its record is left out and counted as `record:Blit:Constant` (the record kind, then the error), with the cause `record:Blit:Constant/ArrayTooLong` and, in the example, the shader and pass of the record followed by the property and the given and declared counts.
A dispatch in that case is left out as `dispatch:Constants`.
`DispatchTrace::constants` lists an array by its element count.
The same mapping serves the values of a material and of a property block.
`tests/global_arrays.rs` (in `offscreen/tests`) checks this on a real adapter with a blit pass that shows one element in each half of its target and a kernel that copies its array constants into a buffer; the matrices it uses have rows that differ from the columns shown, so a transposed matrix changes the result.

### Compute and the GPU flush

`OffscreenHost` is the player's side of a device: the `ProgramRuntime` and its arena (made once), the `OffscreenState`, the `OffscreenAdapter` and a `ComputeAdapter`.
`ComputeAdapter` asks a `ComputeSupply` for the `StageProgram` of a kernel, the way `ShaderSupply` gives a shader's passes, and keeps it until the shader's generation rises.
A dispatch is prepared by name: the properties pack into the kernel's constant buffers, the textures the properties name bind to the texture parameters the kernel declares (`StageProgram::texture_targets`), and the kernel's named storage buffers bind to game buffers from a pool shared by frame offers and synchronous flushes (`StageProgram::buffer_targets`).
Ordinary frames, terminal frames and synchronous flushes start one pool update per snapshot before mapping draws.
Play passes the adapter the handles it obtained for materials, batches and indirect arguments and counts upload failures under `materialbuffer:BufferUpload`. A missing buffer is handled separately as a stale reference.
The pool skips uploads at an unchanged snapshot generation, writes changed data in queue order, and replaces the allocation when the data outgrows it.
Released storage remains held until the submission authority reports completion.
A reference to a missing buffer retires it immediately. Since snapshots only include referenced buffers, an unreferenced buffer expires after three idle offers.
Dispatches and draws in the same flush share GPU writes in command order. After a changed or failed readback, the next offer reconciles the buffer with the CPU snapshot.
The synchronous flush reads back only the buffers a dispatch bound writable, which the kernel's program layout reports per binding (`Storage { read_only }`); a binding the layout does not describe counts as writable.
A buffer a kernel only reads is neither copied back nor compared, and keeps its snapshot generation, so the next offer does not upload it again. A buffer any dispatch of the flush binds writable is read back even if another dispatch binds it read-only.

A dispatch that cannot run is left out and counted as `dispatch:` and the cause (`StaleShader`, `NoCompiledCode`, `ProgramLayout`, `MissingTexture`, `TextureUnavailable`, `UnboundBuffer`, `StaleBuffer`, `BufferUpload`, `Constants`).

`OffscreenHost::flush` runs a snapshot's work to completion in call order, offscreen records and dispatches alike.
Each run of records is built, admitted and encoded into one frame of the runtime's authority, followed by the dispatch after it, and that frame is submitted.
A last submission copies every compute buffer a dispatch bound, and the call waits for that submission alone.
The buffers whose bytes changed come out as `BufferWrite`s, and `FlushOutcome::apply` hands them to a `BufferSink` (`GpuFlush::write_compute_buffer` in a flush, `World::set_compute_buffer_data` in a test).
Each run is its own submission because the buffer the runs' constants share is rewritten for the next run.
On an error nothing is written and the managed engine returns the contents the CPU holds.

`tests/flush.rs` (in `offscreen/tests`) runs a synthetic world on a real adapter: a camera clears an R16 float render texture to 0.25 and draws 0.5 over its left half, a kernel multiplies each texel by a constant-buffer vector (2) and writes a storage buffer, and the flush writes back sixteen values of 0.5 and 1.0 that the test predicts from those numbers.
A second test puts a dispatch before and one after the camera render and checks that only the second buffer changes.

A planned draw holds its constants, bindings and texture views until its build is submitted, so a flush that holds hundreds of camera renders of thousands of draws each would hold every draw at once.
`OffscreenHost::set_draw_budget` sets the most draws one build plans, `DRAW_BUDGET` (16,384, about 200 MB) unless a host sets another.
Before it plans a run of records, the flush splits the run where the sum of `OffscreenFrame::planned_draw_bound` over the records would pass the budget, builds and submits each part but the last on its own, and drops its plans, then continues with the next part.
The last part is built with the dispatch or pixel read that follows the run, as before, so records keep their call order and a read sees every earlier part.
A single record whose bound is more than the budget is a part of its own.
The report prints `[gpu] planner: builds N, most draws held in one build N, texture views made N and reused N`, and every `flush` and `frame` line ends with the same counts for that piece of work.
`tests/draw_budget.rs` flushes three cameras with budgets from one draw to unlimited, reads the height maps back through a kernel, and checks that every split draws the same values as the unlimited flush, that the builds and the most draws held are the ones the budget implies, and that a dispatch before the renders still reads zeros.

`PlayerKernels` is the supply `PlayerGpu` uses.
A world compute shader's source names a serialized file and the path id of the compute shader object in it.
The loader decodes the object with `unity-serialized`'s `ComputeShader`, takes the kernel at the dispatch's index from the SPIR-V platform (renderer 21), runs its variant compiled for no keywords and builds the `StageProgram` with `render_program::compute_kernel::kernel_stage`.
A dispatch whose kernel cannot load counts as `dispatch:` and the cause: `Unreadable` for a file or object that does not decode, `NoCompiledCode` for a shader without a SPIR-V platform, `NoSuchKernel`, `NoVariant` for a kernel that has no variant without keywords, and `Program` for a variant the renderer cannot build.
`unity-import player-compute-report <player data directory>` counts the same outcomes over a whole player.
In the Old World player all 76 of its kernel variants become programs with layouts and targets (before storage images were bound, 10 did and the 66 that write storage textures failed by name).
The 66 declare 80 storage images between them, every one write-only: `R32Float` 2D (15), `R32Float` 2D array (4), `R32Uint` 2D (24), `Rg32Float` 2D (17), `Rg32Float` 2D array (4), `Rgba32Float` 2D (2), `Rgba32Float` 3D (6) and `Rgba8Unorm` 2D (8).
Each is a format that a device made with no optional features binds as a write-only storage image, so the report counts no variant as needing device features.

A kernel's storage images bind as its buffers do, by name.
`StageProgram::image_targets` lists the storage image parameters with their prepared set and binding, and the dispatch's texture properties of those names must be render textures (any other texture is left out as `StorageSource`).
Before a flush builds anything, `ComputeAdapter::storage_textures` finds the render textures the snapshot's dispatches bind this way and `OffscreenState::bind_as_storage` marks them: a marked texture is made with storage binding usage when the device binds its format, and a texture that existed without it is made again, empty, the first time it is marked.
A texture stays marked, so later flushes keep its contents.
`ProgramRuntime::check_storage_images` then checks each binding before the dispatch is recorded, so a texture the kernel cannot be given leaves that dispatch out and not the flush: `StorageFormat` when the device cannot bind the render texture's format as storage, `StorageFormatMismatch` when the texture's format is not the one the kernel declares, `StorageUsage`, `StorageDimension` (the view the kernel declares is not the one the record's shape binds through: a 2D view for a plain texture, a 2D-array view for an array, a cube or a cube array, a 3D view for a volume; the reason names both shapes), `StorageSamples`, `StorageAliased` (one texture bound to a storage image that is written and to another binding of the same dispatch) and `StorageUnsupported` (the kernel declares a format or access the device cannot bind) and `StorageLimit` (the kernel binds more storage images in its stage than the device allows).
Two Old World variants bind five storage images, one more than the default limit of four. The player asks for the storage images in a stage that the scene's device asks for, render-gpu's `storage_images_per_stage` (the adapter's count up to 16), so a window's device and a headless one agree; an adapter offering only four leaves those two variants out as `StorageLimit`.
`play compute-census <player data directory>` builds every variant as a compute program on that device and prints the counts and the causes: all 76 of the Old World player's variants build on llvmpipe and on the AMD Radeon 780M, with none left out; with the default limit of four, 74 build and the two with five storage images are refused.
The binding is the first mip level of the texture.
A dispatch's writes are in the texture for every later camera render, blit, copy and pixel read, because the host records the dispatch into the same submission, after the operations before it and before the copy a pixel read wants, and wgpu orders the passes of a submission.
`tests/storage.rs` (in `offscreen/tests`) writes a pattern from a kernel into an RGBA8 render texture and reads it with a pixel read and, after a blit, from the blit's target; the expected floats come from the kernel's formula.
The flush test above reads its kernel through this path, from a serialized compute shader object it writes into a temporary data directory.

The world's record of a render texture states its dimension (2D, 3D, cube, 2D array or cube array) and its volume depth (the slices of a 3D texture, the layers of an array, six faces for each cube of a cube array, 1 for a 2D texture or a cube), and the host makes the texture with that shape the first time a frame names it, before any kernel touches it.
A record maps to render-program's `RenderDimension`: `D2`, `D2Array(layers)`, `D3(depth)`, `Cube` (six layers, square) and `CubeArray(cubes)`.
A dimension code the world does not define is carried as `Unknown(code)` and the state refuses it as `rendertexture:UnknownDimension`, which leaves out that texture and the records that name it.
The depth limit is the device's (`DepthLimit`).
A kernel's binding must match the record: a storage image is bound through a 2D view of a plain texture, a 2D-array view of an array, a cube or a cube array (a storage image has no cube view, so the faces are written as layers) and a 3D view of a volume, and a sampled texture through the view of the record's own dimension (2D, 2D array, 3D, cube, cube array).
A mismatch leaves the dispatch out as `dispatch:StorageDimension` or `dispatch:TextureDimension`, and the report's example for that cause and the dispatch trace's `reason` say both shapes (`the kernel declares a D2Array view and the render texture is D2`).
A 3D texture has one mip and no depth buffer, only kernels read and write it, a record that names one (a blit, copy or camera render) is refused as `VolumeInGraph`, and a pixel read answers its first slice; a kernel samples any layer or slice through a sampled `texture_2d_array` or `texture_3d`.
A cube is sampled by a draw, such as a blit, through a cube view.
`tests/volumes.rs` writes every layer of an array and every slice of a 3D texture from a kernel and reads each back through a second kernel and a pixel read, with the expected values from the formula the kernel writes.
`tests/shapes.rs` checks that each record shape is made with its layers before any kernel touches it (including a one-layer array and a 3D texture of depth 8, written in every slice), that a kernel writes the six faces of a cube through an array view and a blit samples one face through a cube view, that a kernel whose view differs from the record is left out by name with both shapes, and that an unknown dimension code is refused.
The report records, for each dispatch, the `GraphicsFormat` code of each render texture it names with what the kernel declares at that binding (`render texture format C bound as storage image F D`, `render texture format C sampled as K D`), even when the host cannot make that texture, so a code the format table lacks can be mapped from the formats it is paired with and not from a table; it also counts the formats of the render textures each frame holds and the dispatches that ran.
A mesh with no vertices or with no sub-mesh that has an index to draw is skipped without a failure and counted as `mesh with nothing to draw` with its sub-mesh count, topologies and whether it has indices and vertices; a sub-mesh that draws from indices the mesh lacks is the failure `mesh:IndicesMissing`.

`Report` also carries what a run needs to find out why a dispatch read back zeros.
Each dispatch leaves a `DispatchTrace`: the shader and kernel, the variant that runs, the group counts and the thread group size the world holds, the numeric values it sets, the textures the kernel declares with what was bound to each (render, asset, global, none or unset, whether the texture is on the GPU, and how many camera renders before the dispatch wrote it, with the draws they recorded and left out), the buffers with their sizes and non-zero words before and after the flush (after only for a buffer the flush read back), the outcome (`ran` or the name of the cause it was left out) and whether the buffers were read back.
The report also counts camera draws left out for want of a pass by the `LightMode` values the shader's passes have against the ones the camera selects, the partial texture reads by property and pass (`draw:SampledWrittenLevelsOnly`, which the next paragraph explains and which `Report::notes` holds and `Report::failures` does not), and the texture properties that named no texture the frame can read and got no stand-in from the layers, by name and reason.
`play shader-census` counts the player's passes by `LightMode`.
`Settings::cameras()` is what `PlayerGpu` uses: a camera selects `UniversalForward`, `UniversalForwardOnly`, `SRPDefaultUnlit`, `ForwardBase` and `Always`, and a pass with no `LightMode` counts as `Always`, the last choice, so any selected tagged pass wins over it and a pass tagged with another mode (`DepthOnly`, `SHADOWCASTER`, `UniversalGBuffer` and the rest) is never drawn.
The evidence is in the player's data and our runs: 603 of the 664 passes have no `LightMode`, none carries `Always` or `SRPDefaultUnlit`, 147 of 171 shaders have no tagged pass, every shader a camera render met in a 24-frame RomeTurn42 run had one pass without a tag, and in the 7 shaders that mix tagged and untagged passes the tagged ones are depth, shadow, G-buffer and motion-vector passes.
Persistent and command-buffer temporary render textures carry their explicit depth/stencil format into offscreen allocation, including when bound as the camera depth target.

A camera draw whose pass samples a texture no layer names is left out and counted by the texture property (`draws without a texture`), and the rest of the camera's draws are kept; before that, one such draw dropped the whole camera render.
A texture property a material leaves unset reads the default its shader declares for it, in the dimension it declares, when the host supplies that default: `white` (every channel 1), `black` (colour 0, alpha 1, an assumption), `gray`, `grey` and `linearGrey` (one grey, 0.5 with alpha 1) and `bump` ((0.5, 0.5, 1, 0.5): its RGB is the flat tangent-space normal under the `2 * rgb - 1` decode, and how the game's shaders read its alpha is not known here), each as a 2D texture, a cube, a 2D array of one layer or a 3D texture one slice deep (`DefaultTexture::named(name, dimension)`; 4 colours in 4 shapes, 16 textures).
Names match exactly as the shaders declare them.
The Old World player declares `white` for 221 texture properties, `black` for 23, `bump` for 18, `grey` for 12, `linearGrey` for 1 and no default for 43; on the RomeTurn42 save `draw:MissingTexture` fell from 44,489 to 10 with these defaults, and a property with no default name or a cube-array dimension is still left out and counted.
A draw that reads a declared default is counted in the stand-ins census by property and reason (`unset`, `declared-default` or `not-loaded`).
A texture property no material sets that its shader does not declare at all, such as the `_BlitCubeTexture` of the URP blit program or Old World's `_3DNoiseTexture`, reads the grey default of the slot's dimension: a 1x1 2D texture, a 1x1 cube of six faces or a 1x1x1 3D texture (the grey rows of the table: `DefaultTexture::Grey`, `GreyCube` and `Grey3d`), each RGBA (0.5, 0.5, 0.5, 1), the cube and 3D colours being assumed to match the 2D one.
The draws are recorded, not failures, and counted in the stand-ins census by property with the reason `undeclared`.
A stored texture the engine holds no pixels for is counted as `texture:NotStored` the first time a frame names it; one the host already holds unchanged is not.
A camera draw whose mesh lacks a vertex channel the pass reads is left out and counted by channel and shader input (`draws without a mesh channel`), as a draw without a texture is, so one such mesh no longer drops its whole camera render.
A renderer list names its own `LightMode` values (a URP forward list names `UniversalForward`, `UniversalForwardOnly` and `SRPDefaultUnlit`), and for a list a pass with no `LightMode` counts as `SRPDefaultUnlit`, not `Always`: the list admits a renderer whose shader has such a pass only when it names `SRPDefaultUnlit`, draws the pass of the first listed value that any pass has, and leaves out of the draw, counted as `no pass with the list's tags`, a renderer whose shader has none of the listed values.
A pass explicitly tagged `Always` is drawn by a list only when the list names `Always`.
A drawing list also leaves out, counted once for each renderer as `casts shadows only`, a renderer whose shadow casting mode is `ShadowsOnly` (3): it casts a shadow and draws nothing visible.
A shadow list keeps it.

Authored camera lists can draw indexed world-space CanvasRenderer geometry with the live material in slot 0. Canvas geometry uses the same camera bounds, layer and queue filters, and depth/stencil attachments as a mesh renderer. Rectangles without a rectangle parent retain their native transform. Leaves of a sorting canvas share its distance key, so leaves with otherwise equal sort keys draw in hierarchy order. It does not cast shadows. The mesh upload preserves local positions, RGBA, and both four-component UV sets. For rect clipping, the root rectangle must map to an axis-aligned rectangle in leaf XY. The adapter reports and skips a leaf whose relative clip cannot be expressed as `_ClipRect`. Authored shader uploads preserve the raw Alpha8 values of distance field atlases; stock sprite and UI textures still convert those values to coverage.
An explicit `CanvasRenderer` main texture (stored image or render texture) binds as a per-draw `_MainTex` override. With no override, the shader reads the live material. A colour-masked world draw can still sample the explicit texture to write an alpha-shaped stencil; it needs a stencil-capable attachment shared with the later test. Screen-space canvases keep their existing presentation path, and world-space leaves are never emitted into that overlay. The managed `world-canvas.fixture` verifies this route in Play through submitted renderer lists, covering explicit colour, live material fallback, depth occlusion, local clipping, layer exclusion, screen composition and stencil.

Authored world and screen canvas shaders receive the gamma-space vertex colour times the renderer tint, with RGB decoded once before upload and alpha left as the product.
SpriteRenderer tint stays linear, as it does in the stock sprite path.

Authored camera lists draw Simple SpriteRenderers. Sprites use
one indexed quad in local XY, the object's full transform, numeric sorting layer and order, and
straight RGBA vertex tint. The sprite's texture overrides `_MainTex` for that draw only. Full
rectangles and unrotated, unscaled rectangular atlas crops are supported. Non-Simple draws and
unsupported atlas geometry stay out of authored lists; sprites do not cast shadows. Stock 2D
presentation remains separate. An unassigned slot uses a shared per-world material with the
engine's executable `Sprites/Default` pass. An explicitly assigned `Sprites/Default` also uses
that program when no serialized source is present. The untagged pass matches `SRPDefaultUnlit`
in the transparent queue. It multiplies the sprite texture, vertex tint and material `_Color`,
blends with straight alpha, tests depth without writing it, and draws both faces. An explicit
serialized source takes precedence; an unreadable source remains a reported skip. The managed
`world-sprite.fixture` checks the raw camera target and the composed screen, including both
materials, depth occlusion, camera and list masks, and a separate screen canvas.


The `[gpu] renderer lists:` line of `play` counts what the culling records and renderer lists did: culling records, renderers kept by culling (inside the view volume, from the set the world made on the culling record's layer mask), renderers culled by planes, lists made, drawing lists drawn, shadow lists drawn and lists with nothing to draw, then each reason a renderer was left out of a list.
A shadow list casts from the renderers its culling record's layer mask keeps whose bounds meet the split, whether or not the camera sees them, because a caster outside the camera's view can shadow what the camera sees.
`shadow casters outside the camera's view` counts the renderers that the camera's planes dropped and that got at least one caster item in a shadow list, once for each list; a renderer that casts no shadow, lies outside the split's planes or sphere, or has no shadow caster pass is not in that count and is counted by its own reason.

A draw writes the base level of a render texture and no other, so a draw that samples a texture with a mip chain binds only the levels the frame wrote and is counted as `draw:SampledWrittenLevelsOnly` (with the texture property, the levels and the pass in `Report::partial_reads`).
The draw is built, so the count is a note: it is in `Report::notes` and absent from `Report::failures`, and `gpu_player.rs` prints it on a `[gpu] notes:` line.
The row names the property and the pass; the texture's id and size are not at hand where the adapter counts it, since the planner reports the reads by property.
The adapter fills the chain with render-program's `Record::GenerateMips` in two cases.
The script's own `GenerateMips` command (`OffscreenWork::GenerateMips`) becomes the record where the script called it.
A render texture whose `auto_generate_mips` flag is set and that has more than one level gets the record by itself: after the records that write its level 0 (a camera render, a blit or a copy into it, and a clear or a draw while it is the render target at mip 0), once for each run of consecutive writes, before the next record that reads it, and at the end of the frame when it was written and nothing read it first.
A copy and a blit with no material read only their source.
A clear and a generation read nothing.
Every other record (a camera render, a blit with a material, a draw) may read any texture through its materials and globals, so it follows the generation of each flagged texture written before it other than the textures it writes itself, which stay in their run of writes.
A dispatch is placed after the generation of the flagged textures it binds, and a script's own record for a flagged texture stands for its automatic one until the next write.
A flagged texture a dispatch's kernel writes as a storage image is not noticed as written.
Without the flag and without the record the levels stay unwritten and the reads stay counted as before.
Render-program refuses the mips of a 3D texture, a depth-only texture and a format the device does not filter (the 32-bit float formats 49 and 52 unless the device has `FLOAT32_FILTERABLE`, reported by `Available::float32_filterable`).
For a flagged texture the adapter emits nothing in those cases, so the refusal cannot fail the frame, and counts the texture once for the frame as `rendertexture:MipsUnsupported` in `Report::failures`, with the reason in `Report::census` as `auto mips left out: 3D texture`, `auto mips left out: depth-only texture` or `auto mips left out: format C is not filtered`.
A refused explicit record is not checked by the adapter: the frame build refuses it and the record is dropped and counted by the error's name (`record:GenerateMips:MipsOfVolume` or `record:GenerateMips:MipsOfFormat`), as any record that does not build on its own is: the name is `record:`, the record kind and the error's name, and a blit or procedural draw with a material also names its shader and pass at the start of the cause's example.
The records the adapter generated are in `Report::built` and counted in the census as `generated mips of flagged render textures`; the script's own are in `built_by_kind` as `GenerateMips`.
`tests/mips.rs` (in `offscreen/tests`) checks the records' places for each case above, and on a GPU that a camera render into a flagged texture followed by a blit leaves no partial read and holds the 2x2 box average in level 1, that the same work without the flag is still counted, that an explicit record after a blit into an unflagged texture makes the later read bind every level, and that flagged textures render-program refuses leave the frame building.

### The storage budget

The program runtime holds all GPU storage the host makes (stored textures and meshes, render textures, constants and the staging of pixel reads) under one budget.
The budget is a total, not a buffer size: it is not tied to the device's `max_buffer_size`, and the runtime reserves its arena in buffers the device can hold (`ProgramRuntime::arena_allocations_within`). The budget is the capacity of the device memory census, the same figure the viewer's allocations are checked against:

- A positive capacity set with `MemoryCensus::set_capacity` takes precedence. Setting it to zero restores the adapter-based calculation.
- Otherwise the capacity is the memory the adapter can use, less 512 MiB of headroom for the driver. `AdapterMemory::probe` reads the size where the platform publishes it: Linux amdgpu through sysfs, NVIDIA through `nvidia-smi`'s `memory.total` when it is installed, and macOS integrated Apple GPUs as two thirds of `hw.memsize`. An integrated GPU's figure includes the system memory it maps.
- When the reported size is zero or unknown, or the adapter is software, virtual or unclassified, the census assumes 8 GiB, which gives a budget of 7.5 GiB.

The memory the host has free does not change the budget.
`play` has no option for the budget: a run that left one out drew a different frame of the same game than a run that gave it, and the frame looked valid either way.
A known positive size of 512 MiB or less leaves zero usable bytes. The runtime opens an empty arena in that case. Otherwise, it rounds the arena reservation up to the copy alignment without increasing the budget. Opening an arena allocates no buffers.
The runtime checks each allocation against the smaller of its budget and the device capacity, when known. It charges the shared census as storage comes into use and returns the bytes when the storage is released. The viewer's resident scene is counted in the memory census the runtime's submission authority shares with it, so the runtime (built with `ProgramRuntime::count_viewer`) admits an allocation against the budget less the census bytes the runtime does not hold itself (`ProgramRuntime::viewer_bytes`): on a 5 GiB card, the 512 MiB driver allowance leaves 4.5 GiB. If the viewer holds 2 GiB, Play can use 2.5 GiB. A refusal reports `ProgramError::OverBudget` with that smaller budget so the runtime can reclaim storage. `storage_budget()` and the `[gpu]` device line keep the configured budget; the holdings line of a refusal adds `viewer N` for the census bytes. Viewer allocations made outside the census stay uncounted, and the device-failure lowering below covers them.
When the device itself refuses a buffer or texture allocation, the runtime holds nothing for it, returns the reservation and lowers its budget to the bytes it already holds, since the device has no more to give. It reports the failure as `ProgramError::OverBudget` (required is the held bytes plus the failed allocation, budget is the lowered budget), so the reclaim below gives back what the snapshot does not name and asks again, and the process does not fail. The budget never rises again during the run. `storage_budget()` and the holdings line of a refusal report show the lowered budget. A validation failure stays `ProgramError::Gpu`, and a device failure outside the counted storage (a pipeline or a bind group) stays `ProgramError::OutOfDeviceMemory`.

The `[gpu] adapter` report line gives the budget and names the census as its source.
When an allocation would not fit, the host gives back what the snapshot being mapped does not name, least recently named first: stored meshes, stored textures and render textures.
A snapshot names a render texture when a record reads or draws into it, or a property of a material, a renderer or the globals holds it.
A render texture given back is made again, empty, by the next frame that names it.
The host does this before it builds a frame's render textures, when an upload is refused and before the frame that copies the texture for a pixel read begins, so the staging fits.
The build allocates more than the frame's render textures (constants, for one), so a build the budget refuses as `ProgramError::OverBudget` gives back what the snapshot does not name for the bytes the refusal reports above the budget (the same reclaim, so what the snapshot names stays) and builds the whole frame once more before isolation (see `build`) leaves any part out. The retry runs when that gave back storage or the budget holds fewer bytes than before. Without it a frame that sits at the effective ceiling lost the render texture that did not fit, and with it a drained camera list's texture snapshot copy, which refuses the whole flush (`a drained camera list's texture snapshot could not be recorded after <the error that refused the frame>`).
The end-of-run `[gpu]` summary prints `storage budget N bytes, viewer held up to M bytes, effective budget K bytes` after `most storage held after a flush`.
The report counts what was given back as `given back to make room`, and says how much of it was churn on the same line: `given back to make room: N textures, N render textures, N meshes, N bytes; uploaded again after being given back: N textures, N meshes, N bytes; reclaims that waited for the GPU: N`.
The adapter remembers the identity and the budget bytes of each stored texture and mesh a reclaim gives back, and counts an upload of a remembered identity as uploaded again (with the bytes it was given back with) and forgets it; an identity nothing names again, and a fresh identity, is not counted, and the record keeps at most 65,536 identities of each kind, dropping the one given back longest ago.
A generated mesh gets a new identity when it is made again, so it does not count as uploaded again.
A reclaim counts as having waited for the GPU when it ran under `Settling::Wait` (a synchronous flush or a read), even when it found nothing to give back; the viewer's frames only poll and never add to it.
Every `flush N:` and `frame N:` line of the work list at the end of the report ends with the same text for that piece of work, so a slow load can be read flush by flush.
While the run loads, every 25th flush, or a flush at least 10 s after the last line when fewer than 25 ran, prints one `[gpu] budget at flush N: budget B bytes, viewer held V bytes, Play held P bytes, given back G bytes (T textures, R render textures, M meshes), uploaded again U bytes (T textures, M meshes), reclaims that waited W` line with the running totals of the run, so a harness that stops Play at a deadline before the end-of-run report still sees where the budget went. `V` is `viewer_bytes()`, `P` is `live_bytes()` and `B` the budget the runtime has now; the line prints under the same condition as the end-of-run `[gpu]` report (always), with no option or environment switch.
The report also counts a pixel read the budget still has no room for as `pixel reads refused: no copy of the texture could be made: over the storage budget`.
A stored mesh or texture whose upload the budget still refuses is counted as a failure of that snapshot and is asked for again, whole, by the next snapshot that names it, so it is uploaded once room exists even though the engine stores no newer generation of it.
One the host cannot upload for its own sake (a mesh with no position channel, a texture whose bytes are shorter than its base level, a format the host does not decode) is counted once and not read again until the engine stores a new generation.
In both cases the storage of the generation it replaced is given back, so a failed replacement leaves neither old geometry nor old texels to draw from; `tests/mesh_cache.rs` and `tests/texture_cache.rs` (in `offscreen/tests`) hold these claims.

### Seeing the stand-ins a run draws with

A draw that binds a texture the host supplied in place of a real one is a draw with a stand-in: a shader's declared default (`white`, `black`, `grey`, `bump`, in 2D, cube, array or 3D) and the grey that a slot nothing sets and no shader declares reads.
Such a draw is not an error and not a missing texture, so a run can report no failures while many of its draws read stand-ins.
Each recorded draw that binds one is counted, and the report prints two lines (also after every frame when `--report-each-frame` is given; that report counts the draws of the frame, including the flushes it ran, and the summary at the end of the run counts all of them):

```
[gpu] draws with stand-ins N
[gpu] stand-ins by property: <property> <reason> <count>, ...
```

`N` is the number of draws that bound at least one stand-in.
The second line names the properties with the most draws, one entry per property and reason.
A draw that binds stand-ins for two properties is counted once in `N` and once under each property.
When a property block and a material both name the property, the reason is the highest layer's: a block that names a texture the host does not hold over a material's declared default is `exists-not-loaded`, not `unset`.
The reasons are the host's account of why the slot has no real texture:

- `unset`: The shader declares a default for the property and the material lists no slot for it.
- `declared-default`: The slot is null in the game's own data and the shader declares a default for it, so the shader reads that default, as the original does.
  The slot is not `unset`, because the material lists it.
- `not-loaded`: The slot names a texture the engine did not send (kind 5 of `DisunityTextureSlot`, `TextureRef::Unsent`): the managed engine could not carry it as a texture (a destroyed or empty texture, an array, cube or volume it cannot store, or a kind of texture the world does not hold), the importer did not build it (a cube, a volume or a 2D texture it rejects, or a reference the plan does not hold), or it is a render texture that was destroyed.
  The shader reads its declared default in its place.
- `exists-not-loaded`: The slot names a texture the engine knows of and the host holds no pixels of: the engine stored none, the upload failed or went over the storage budget, or the render texture no longer exists.
- `unwritten-render-texture`: The slot names a render texture that nothing has written: no draw, copy or blit of a frame the host built wrote it, so it holds the zeros it was made with.
  A render texture bound as a storage image for a kernel is counted as written, because the host cannot see the kernel's writes.
  The host supplies this texture itself and `--stand-ins magenta` leaves it alone, so it reads zeros.
- `unsupported-format`: The slot names a stored texture whose format the host does not decode.
- `undeclared`: The shader reflects a slot it does not declare and no layer sets it, so the grey of the slot's dimension is read.

A draw whose declared property has no texture and no default the host supplies is left out and counted as `draw:MissingTexture`.

`unsupported-dimension` (a cube, 3D or array texture the engine cannot carry yet) is not reported separately.
The importer plans a texture it does not build (a `Cubemap`, a `Texture3D`, a `Texture2D` it rejects) as a slot marked `unsent` with a line in the plan's differences (`unity-import` `player_materials.rs`, `plan_material`), the managed loader sets it as an empty texture, and `WorldGraphics.TextureOf` sends a named texture it cannot carry as kind 5, `TextureRef::Unsent`.
A slot that is null in the game's data is kind 0, `TextureRef::None`.
The world reads the two alike everywhere except in this report, so `declared-default` says the game left the slot null and `not-loaded` says a texture the game names did not arrive.
The managed engine's own count of what it could not send, with the reason for each property, is printed as `UnsentTextureSummary`.

### Seeing the globals no draw read

The report also lists the texture globals that were set and that no draw's slot asked for, next to the stand-in lines:

```
[gpu] globals set and never read by a draw: <name>, <name>, ... and N more
```

A name is set when the world's globals hold a texture under it at a frame (the names of the `globals at a flush` listing) or when a command of the frame sets one with `SetGlobal`.
A name is read when a planned draw's texture slot looked it up in the layers, whether or not a layer held a texture under it, so a slot that falls back to the grey `undeclared` stand-in counts as a read of its own name.
The names are exact and the engine translates none: a game that sets `Foo` while its shader reads `_Foo` shows `Foo` in this line and `_Foo undeclared` in the stand-ins line.
The line names the first 30 names in name order and counts the rest, and covers the whole run, so `--report-each-frame` prints the run's names so far.
`GlobalReads` in `offscreen/stand_ins.rs` holds the two sets; the lookups come from `OffscreenOperations::looked_up_textures`, which render-program fills when it binds a draw's texture slots.

`--stand-ins magenta` makes every stand-in texture the host supplies read as magenta, RGBA (255, 0, 255, 255), in its own dimension (2D, cube, array and 3D), so a capture shows which draws read stand-ins.
`--stand-ins declared`, the default, leaves the declared colours.
The look is `PlayerLaunch::stand_ins`, which the run's `GpuLaunch` carries into `Settings::with_stand_in_look`.

### The screen

Old World ends each camera's frame by drawing into the camera target, which is the screen.
A `Settings::screen` of a size makes `CameraTarget` mean that screen when the camera set up has no texture (or none is set up, as in a `SetRenderTarget` on its own): `resolve_target` gives the screen's one texture, for colour and for depth alike.
It is a held target of the frame under the name `ids::is_screen` recognizes (the top bit, bit 60 and neither the temporary nor the scratch bit, which no world render texture id has) and is described as a camera's render texture is: `GraphicsFormat` 4 (RGBA8, sRGB) with 24 depth bits, one mip of the screen's size.
A depth target that names the camera target, or a binding that names no depth target, therefore attaches the screen's own depth buffer.
It persists from frame to frame like a render texture of the world, so a draw with no clear keeps the colour and the depth an earlier frame left, until `set_screen` gives another size, which makes it again, empty, and every snapshot names it so it is never given back to make room.
A target that names the camera target with no screen set is left out as `UnboundTarget`, as it was before.
A `CameraRender` record always names a render texture, so it never draws into the screen; a camera with no texture draws through its command buffers.

`OffscreenHost::screen_written` says whether work (a frame or a flush) has written the screen's colour (a draw with an empty colour write mask, or one that planning left out, writes nothing) since the last `OffscreenHost::take_screen_written`, which also starts the count again.
`PlayerGpu::set_screen` sets the size, and `PlayerGpu::frame_for_viewer` and `PlayerGpu::frame` number the screen with the frame whose work or flush drew into it (`PlayerGpu::drawn_screen`).
Tests read the screen back with `OffscreenHost::read_screen`, the copy and read a `ReadPixels` uses, in a submission of its own that it waits for.
The result is a `ScreenImage { width, height, rgba, frame }`: 8-bit RGBA as the sRGB texture stores it, rows top first (the GPU copy is bottom first, so its rows are turned over).
A refusal (no screen, no room in the budget for the staging, a copy that cannot be read, a format that is not four 8-bit channels) is its reason.
Unlike a `ReadPixels`, a read of the screen gives no meshes or textures back to make room for its staging.

The window sets the screen size before the scene loads and applies a resize before advancing the managed update, so a synchronous flush in that update writes the current screen allocation.
The player offers the screen texture to the viewer as `GAME_SCREEN` in the same submission as the admitted operations that write it.
The viewer samples that bottom-first sRGB texture in its opaque pass, then draws the game's UI over it.
A later frame can display a screen written by an earlier submitted viewer frame or by a synchronous player flush; replacing a pending writer discards its write.
Until submitted work writes the current allocation, the stock scene stays visible.
Ordinary window frames require no screen readback or sprite upload.
A requested window capture reads the composed output, including the UI, and holds the game until it arrives.

For each synchronous segment, Play checks the admitted operations for a write to mip 0, layer 0 of the current screen colour texture.
A depth-only clear that loads and stores the colour leaves its previous writer in place, even when both operations share a segment, and so does a pass whose draws all have an empty colour write mask.
A viewer frame's `export_screen` asks the built operations by the same rule, so it names the screen only when the admitted packet has a writer for it.
Only a successful submission publishes that writer with the texture. If a later segment fails, the earlier write still counts.
The handoff carries the allocation, subresource version, operation and its index in the admitted packet, together with the submission serial on the shared authority.
A new allocation inherits no writer, and withdrawing the screen forgets the old one.
The flush uses the existing submission path without adding an export or a wait.

### Wiring a frame

`PlayerGpu` (in `gpu_player.rs`) owns a device, the `OffscreenHost` on it and the counts of a run.
`run_player` makes one and fails naming the missing adapter or device when the machine has none, registers its flush handler with `DisunityHost::set_gpu_flush` before the scene loads, and after each advance calls `PlayerGpu::frame`, which takes `graphics_snapshot()`.
A frame whose snapshot holds no work returns at once and leaves the device alone, so the run is the one it was before.
With work, the records are adapted, built, admitted against a frame of the authority, encoded, submitted and waited for; the counts of records, dispatches, skips and failures print at the end as `[gpu]` lines.
A headless frame counts a dispatch still pending at this point and does not run it.

The flush handler and `PlayerGpu::frame` read meshes, textures and samplers through `StoredAssetReader`, so a mesh or texture the first flush names is read for that flush.
`tests` in `gpu_flush_tests.rs` runs a managed fixture whose flush reads a stored texture, its sampler and a stored mesh with no frame before it.

`play_player_window` (the windowed built player, used when `play --player` gets `--size`, `--capture` or `--key`) runs the same offscreen work and answers the same synchronous flushes as the headless run.
It makes the viewer's `ViewerStart` first and builds its `PlayerGpu` on the one device the viewer makes through `ViewerStart::gpu` (`PlayerGpu::shared`; a machine whose device cannot be made fails the run naming the reason), installs it before the scene loads, calls `PlayerGpu::frame_for_viewer` once per update after the frame's meshes are refreshed and before the frame's UI and textures go to the viewer, and prints the `[gpu]` report when the window closes.
A window's frame with a pending dispatch waits for the render thread and the GPU, as a script flush does: `frame_for_viewer` first calls `DisunityHost::flush_pending_dispatches`, which runs the flush handler over all the pending work, in call order, and the frame then takes what is left.
A flush that fails there is counted in `[gpu] errors:` and the run goes on; one the GPU refuses whole ends the run, as any refused flush does.
A terminal capture (`frame_for_viewer_with_terminal`) with a pending dispatch fails naming it, because a flush would take the work its packet must hold.
Otherwise `frame_for_viewer` builds the frame's operations and returns them without submitting or waiting; the driver hands them to `RetainedHost::offer_program_entries`, and the viewer runs them and samples any exported `GAME_SCREEN` in its opaque pass in the same submission, through the same authority.
Storage the GPU has finished with is freed by the non-blocking `OffscreenHost::collect_completed`, and a frame that must give meshes, textures or render textures back for room collects only what the GPU has finished (`Settling::Poll`): the bytes of the viewer's work still in flight stay counted, and an allocation they leave without room is refused as over budget until a later frame collects them.
The synchronous paths (`PlayerGpu::frame`, which only a run with no viewer uses, and a flush, the one a window's frame starts included) wait (`Settling::Wait`).
The window samples a frame's screen in that same submission.
A script's synchronous flush still runs and waits in its own submission, between the viewer's frames.
A script's `Texture2D.ReadPixels` after a `Graphics.Blit` therefore fills its texture, and `Apply` stores the new texels under a higher generation, which `PlayerTextures::refresh` and the UI's image generations pick up in the same frame.
What the player asks of an adapter (storage images, buffer size from the census capacity, block compression, filterable 32-bit floats) is one function in `gpu_device.rs`, used by the headless player, the compute census and the window.
The window's own textures (sprites, UI graphics and mesh slots, `PlayerTextures`) go to that same device, so a stored DXT1, DXT5 or BC4 texture reaches the viewer as a block-compressed DDS container when the device has `TEXTURE_COMPRESSION_BC` (a quarter or an eighth of the RGBA8 memory and no CPU decode at load) and as decoded RGBA8 texels otherwise. BC7 is decoded on every device, because turning its rows over for the viewer's bottom-first layout would mean re-encoding each block.
The original games' driver (`play_game_window`) draws 2D worlds through `RetainedUpdate::World`, has no player GPU and runs no offscreen work.
Both drivers share the window script (`window_script.rs`): scheduled keys and the step of each game frame, requested captures with the hold that keeps a capture to its frame, and the frame after which the window closes.
A run with no viewer, including one that only reads targets, keeps the player's own device and its submit-and-wait path (`gpu_player/frame.rs`) to measure the game and its GPU work.
Every run that shows a frame, including a `--session` run, goes through the retained host (see "Windowless runs").

`play_player_window` draws built-player mesh objects and screen-space overlay UI
through the retained scene renderer.
Play skips scene-table reconciliation only when it reuses the accepted rows,
all their objects were drawn and no resources changed. Discarding the accepted
base forces reconciliation. If a mesh loses its triangles or fails conversion,
the viewer removes its objects even when the renderer records are unchanged.
When that mesh becomes drawable again, the new geometry replaces the old
geometry under the same handle.
Text coverage and image quads retain native
hierarchy order and pixel clip bounds.
UI replacements track draw changes, image
texture generations and viewport size; unchanged frames reuse the overlay.
An engine-drawn image whose identity has no available sprite texture is left out of the UI frame.
Authored overlay draws use the offscreen program's images, including supported formats such as BC6H that sprite conversion cannot read.
The driver names each unavailable identity once on stderr as
`UI image <id> is left out: <reason>`: a missing scene texture, an identity the
managed host has not stored, or a texture conversion failure.
A texture stored
later becomes visible without changing the UI draw.
A UI draw whose material has a shader of the game's own (a shader with a source
other than `UI/Default`) is drawn by that shader: the player records the runs of such draws
as authored offscreen work at their true screen positions in a screen-sized scratch texture.
The screen projection preserves the pixel scale used by material shaders, including SDF text.
Each run rectangle is copied into its packed slot in a layer atlas that grows up to the device's texture limit.
Play reuses packed layers and the prepared material runs while the admitted draws, screen size
and texture limit agree. It compares shader inputs bit for bit, including the sign of zero.
A change to glyph coverage alone updates the overlay without repacking layers or rebuilding runs.
Play records game shader work on every frame and checks image generations before reusing the overlay.
The overlay shows the slot where each run sorts.
The atlas and scratch textures belong to Play’s UI frame. The offscreen adapter looks them up
alongside the world’s shared render textures without copying the snapshot section.
The run report counts the draws by shader
name in one line, `UI draws with a game material by shader (last frame)`. A run is left out only
when its size cannot be had on the device (a side beyond the texture limit, or a texture
already full at that limit) and is named once as
`UI material <id> (shader <name>) is left out: its run of <w>x<h> pixels does not fit the layer atlas, which grows to at most <n> pixels a side`.

Each material span supplies `_ClipRect` as `[xmin, ymin, xmax, ymax]` in the same lower-left viewport pixels as its mesh vertices.
Without a UI clip, those bounds cover the full viewport. The span supplies the clip even when it has no stored image to bind as `_MainTex`.

Screen Space - Camera spans are authored at an ordinary `DrawRendererList`. The list must
come from a cull of the exact camera component, the culling mask must admit the canvas root's
GameObject layer, and the queue range must include the span's effective material queue. The
last matching draw in the frame wins, including draws drained by a synchronous flush. Each
span uses the globals and keywords from the selected draw. A visible camera span without a
matching list refuses the frame and names the camera. Screen Space - Overlay spans use the globals at the last drawn UI overlay renderer list whose subset includes `UIToolkit_UGUI`. With no such list they use frame-end globals. Synchronous prefixes retain the globals from their last overlay list until the final batch; a final-batch list supersedes the prefix capture.

The atlas is cleared once. Consecutive, non-overlapping runs at the same draw position share a
scratch pass. Each pass copies its run rectangles from the atlas into scratch before drawing
so blending sees destination texels from earlier passes. The pass copies RGBA back unchanged.
RGB-only passes in scratch accumulate source-over coverage in alpha without changing the authored RGB blend or mask.
Passes that use the same standard source-alpha blend for RGB and alpha also use source-over coverage; separate authored alpha blends and stencil-only passes keep their state.
Draws into game render textures keep the authored color mask and blend.
Scratch draws preserve the camera's targets, viewport, view and projection, and raster state.
The viewer composites the atlas rectangles in UI sort order. The depthless UI projection supplies
`_ProjectionParams = (-1, 0, 0, 0)` per span so clip-derived sampling coordinates use the
bottom-first row order of render textures. A synchronous flush saves candidate list globals and
copies the render textures they bind at those draws. The player draws each visible span once,
using the saved state for a winner from a flushed prefix.
An invisible canvas contributes no spans, even if its camera had a matching list before a flush.
A missing list or required camera span image stops live display and capture before either can
publish a partial frame. The error names the frame and the camera.
For authored camera spans, an image accepted by the offscreen source builder does not require a sprite texture.
Draws on the engine's own look (a material with no shader source, or `UI/Default`) are
unchanged.
Other images, text and 3D
objects continue to draw; missing text coverage remains an error.
The renderer's
explicit-texture overlay API still rejects unresolved identities.
Ordinary 2D scene quads and world-space UI remain outside this retained path.

Mouse navigation moves the opening view until a frame both places a mesh object in the
scene and presents a usable perspective camera. A listed renderer with an empty mesh or
failed mesh conversion cannot start camera tracking.

Once Play follows the game camera, a frame without drawable mesh objects or without a
usable camera keeps the last visible pose and lens. On frames with objects, Play reports
a missing or unsupported camera, such as an orthographic camera, on stderr once per change
of reason.

If the viewer refuses a settings change, it also discards camera changes queued behind it.
Play retries when a drawable mesh and a usable camera appear in the same frame, even if
the camera has stayed still. If the lens cannot fit the active shadow cascades, the viewer
keeps its previous view until it can accept matching lighting settings.

### Render textures in the UI

A `CanvasRenderer` over a `RenderTexture` (Old World's minimap) reaches the window and a screen capture as a `UiTexture::Target` draw. Each update, `PlayerGpu::ui_offers` asks the offscreen host for the device texture of every render texture the UI's draws read (`OffscreenHost::render_texture_for_ui`: the texture, if a frame made one, and whether a frame the state built wrote it) and for the sampler the world holds, then `PlayerUi::offer_targets` turns each answer into a `UiTarget` for `RetainedHost::show_ui_textures` or leaves the draw out. A texture no frame has written draws transparent and is named once ("shows nothing until a frame draws it"); a destroyed texture or one the overlay cannot sample is left out and named once with the reason (`destroyed`, `not-2d`, `multisampled`, `not-sampled`, `depth-or-stencil`, `not-filterable`). A run with no GPU work leaves these draws out with `no-gpu`. The viewer runs the update's offscreen operations first and samples the texture in the same submission, so the minimap shows what the camera drew that frame. The read counts as naming the texture for storage reclaiming, so a shown texture is the last one given back. Tests: `offscreen/tests/ui_read.rs`, `offscreen/tests/reclaim.rs`, `gpu_player/ui_offer_tests.rs`, `player_ui_tests.rs` and, in a window on a real adapter, `retained_screen_tests.rs` (the fixture `ui-target-draw.fixture`).

### Lighting the retained scene

The retained scene is lit by the World's main light, chosen in `scene_light.rs`.
These are the
engine's choices:

- The main light is the first directional light the prepared frame lists, in component order.
  `RenderSettings.sun` and the ambient settings live only in managed memory and are not read.
  Without a directional light the scene stays unlit, as before.
- The scene sun shines back along the light's forward axis.
  Its irradiance is the light's
  intensity, at most 10.
  The scene sun has no colour, so the light's colour is not used.
- The ambient light is white, 0.3 from above and 0.15 from below.
  The scene asks for no
  atmosphere, so the game's clear colour stays the background.
- Offscreen draws (camera renders, renderer lists, command-buffer draws) start from an ambient
  default the engine supplies: `unity_SHAr`, `unity_SHAg` and `unity_SHAb` are `(0, 0, 0, 0.3)`,
  `unity_SHBr`, `unity_SHBg`, `unity_SHBb` and `unity_SHC` are zero, and `unity_SpecCube0_HDR` is
  `(1, 1, 0, 0)`.
  The 0.3 is the same constant as the retained scene's ambient from above
  (`AMBIENT_SKY_IRRADIANCE`).
  This is an engine default for a frame in which nothing sets
  these names, and nothing more.
  A world whose scene wrote its RenderSettings gets its ambient
  light from the scene's probe instead (`add_environment`); the default is flat and stands for a
  world that wrote none.
  `(1, 1, 0, 0)` for `unity_SpecCube0_HDR` is a neutral decode chosen without a
  measured convention.
  Like the main light, the values sit in the globals the frame starts from,
  so a world global or a `SetGlobalVector` of the same name replaces them; without them the
  scene shaders of Old World's RomeTurn42 camera output black, because every one of these names
  packed as zero.
- Shadows exist only when the first frame's main light casts them, because the viewer chooses
  its shadow resources when it starts.
  They use three cascades split 10 m, 40 m and 150 m from
  the camera, a 2048-texel map, a depth bias of 0.0005 and a normal bias of 2 cm.
  The light's
  own bias values are not used, since the engine defines no unit for them.
  A light that starts
  casting shadows later lights the scene without them.
- Each frame sends new scene effects only when its lighting changed.
  After a frame has been
  lit, a frame without a directional light keeps the last sun's direction with no irradiance.
- The presented camera's `renderShadows` turns those shadows on and off: each frame publishes
  the camera with the matching shadow policy when the setting changed, at the last accepted
  pose when the camera did not move.
  Until the game's camera is shown that pose is the one the
  window opens with, so the setting applies even when the game presents no camera.
  A camera
  without camera data keeps the published policy.
  A viewer
  that started without shadows ignores the setting, since it cannot add shadow resources.

## Tests

The library's synthetic retained-player UI test runs the managed host and captures
windowless frames.
It requires .NET 8 and a GPU adapter and checks image bytes,
text, clipping and unchanged-frame UI update counts without opening a window.
`retained_gpu_tests.rs` exercises real 2048² and 512² render-target readbacks. The script adds a checker to each mipped `Texture2D`, applies it, and draws a minified, point-sampled UI image. The captured pixels must match the box-filtered color exactly in both frames.

`retained_screen_tests.rs` runs a script that clears `CameraTarget` to yellow.
It checks every pixel of the first and fourth window captures and that the update with the script's clears numbered the screen.
A separate managed readback fixture checks that the first update after a resize flushes into the new screen allocation before any viewer submission.
`offscreen/tests/reclaim/pending_completion.rs` holds completion bookkeeping after GPU execution and checks that an evicted texture remains charged until completion is recorded, then releases exactly its bytes and admits the next upload.
It also holds that record on another thread while `OffscreenHost::settle` and a waiting upload retry run, and checks that both wait for it before they collect.
`offscreen/adapter/reclaim_targets_test.rs` checks that render textures held by global, material, and per-draw properties stay named while an unreferenced texture does not.
Viewer and compositor tests cover row order, UI ordering, dropped writers and resize.
`screen_run_tests.rs` runs the fixtures through `play_player_windowless`.
The first fixture checks every pixel of frames 0 and 2.
A second fixture (`screen-ui.fixture`) puts an overlay canvas with one green rectangle over the yellow screen, and the test checks every pixel of frame 1, the rectangle in the upper left and yellow elsewhere.
A third (`screen-count.fixture`) clears the screen to a different colour and moves the rectangle in every update, so the captures of frames 1 to 3 show which game frame drew them.
A frame with no drawn screen and a frame past the run are refused.
A fourth (`screen-refused.fixture`) asks for a clear that no budget has room for in its second frame, and the run ends at that frame with an error naming the refusal and has written only the file of frame 0.
`retained_screen_tests.rs` checks that the file of a capture exists while the run still has frames to play, and `window_script_tests.rs` that a delivered capture reaches every file asked for its frame and that a file whose frame never arrived fails the run.
`window_script_tests.rs` checks without a game or a viewer which updates advance the game, hold it or end the run.
`offscreen/tests/draw_mesh/screen.rs` draws a mesh over the top half of the screen on a real adapter and reads the top rows back first, then draws again with no clear (what the first left stays), and resizes the screen.
`offscreen/tests/screen.rs` pins the mapping without a device: the camera target binds the screen's colour and depth when a screen is set, the textures are described as held targets of its size, and without a screen the same records are still left out as `UnboundTarget`.

`scene_light` unit tests pin the main-light choice, the sun direction of a turned light, the
irradiance limit, the fixed shadow settings, when a frame sends new effects, which shadow
policy a camera's `renderShadows` publishes and, through sequences of frames, the pose it is
published at, from the window's opening pose, and that a camera the viewer refuses is sent
again.
`camera_start` tests check that empty frames keep the opening view, the first frame with mesh
objects adopts the game's pose and lens, and following resumes after an empty frame. They also
cover late or refused cameras, lens changes, unchanged views and reporting each reason once.
`scene_tables::tests::lit` starts the viewer as `play_player_window` does and checks on a GPU
adapter that a shadow-casting sun draws into the shadow cascades, that no sun, or a sun
without shadows, draws none, and that a camera with `renderShadows` off stops the started
shadows from drawing.

`tests/play_window.rs` plays all three games in a 480x270 window and checks the captured pixels.
It needs an X display; run it as the lavapipe CI job does:

```sh
env -u WAYLAND_DISPLAY xvfb-run --auto-servernum cargo test -p worldrunner-play --test play_window
```

The test starts each game in a child process without `WAYLAND_DISPLAY` itself.
Do the same for the `play` command under `xvfb-run`: with a Wayland session in the environment the window opens there instead, and a window the compositor never shows is never presented.

Set `DISUNITY_OFFSCREEN_ADAPTER_COUNTS=1` to log distinct materials, meshes, and material/shader/pass-selector/mesh/queue keys named by each adapted drain.
The line also reports how many renderer mesh, ordered slot, and queue combinations were mapped.
Renderer transforms and property blocks remain independent even when the slot mapping is shared.
The starting global shader state is shared until an input or a referenced texture changes; ordered writes leave earlier records' state intact.

The offscreen adapter's tests build synthetic worlds and serialized files and need no game data.
The GPU tests run a camera render, a blit of every pass and a copy through the adapter and render-program on a real adapter and compare predicted pixels; run them on lavapipe with:

```sh
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json WGPU_BACKEND=vulkan cargo test -p worldrunner-play --lib offscreen -- --test-threads=1
```

`tests/draw_mesh.rs` (in `offscreen/tests`) binds and clears a render texture and draws synthetic meshes with `DrawMesh` through the flush, with a shader that places its vertices by `unity_ObjectToWorld` and `unity_MatrixVP`: a quad over the left half of clip space under an identity view and projection, the same quad moved by the object matrix, an orthographic 0 to 1 projection, sub-mesh 1 of a two-sub-mesh mesh, and a two-pass shader whose second pass blends over the first.
Each test predicts the 8-bit texels from the matrices, colours and blend factors.
MeshUnavailable, EmptyMesh, NoSuchSubmesh, NoSuchPass and UnboundTarget are checked by name.
Reclamation tests also check that a mesh named only by DrawMesh stays resident, that eviction removes its metadata, and that a later draw reloads it.

## Comparing update intervals

Run Play with `--update-phase-timers` and redirect stderr to one log per run.
Keep the startup lines. When windowed or windowless Play creates the shared viewer device,
it writes one `[gpu] selected_adapter=` JSON record to stderr. The record gives the process
`pid`, adapter `name`, `device_type`, `backend`, numeric `vendor` and `device` IDs,
`device_pci_bus_id`, `driver` and `driver_info`. IDs are decimal. The bus address distinguishes
cards with the same model ID. Some backends leave fields empty.
From the repository root, run `python3 crates/play/tools/update_window.py play.log 99 387` for updates 99 through 387, inclusive.
The report reads `selected_adapter` from the whole log, even when the interval starts later.
`hardware` classifies discrete and integrated GPUs on Vulkan, Metal, Dx12 or Gl, excluding known software renderers.
`identity_complete` also requires nonzero vendor and device IDs, a valid PCI address and both driver fields.
The PCI address uses lowercase hexadecimal `dddd:bb:dd.f`, with device `00` through `1f` and function `0` through `7`.
Vulkan can report `?` for an unavailable driver name or version. Blank or unavailable driver fields and invalid addresses leave the identity incomplete.
The report keeps the raw fields and hardware classification in either case.
The other statuses are `software`, `unknown`, `missing`, `malformed` and `duplicate`.

For a hardware comparison, verify each PID against the process presenting to the measured window.
Match the device, driver, API, save, route, effective settings, sync and focus across uncontended runs.
Use the same external presentation events and clock for both runs. The update intervals below
measure wall time between submissions. They cannot establish GPU time or presentation rate.
`update_ms` reports the median and nearest-rank p90 and p95 for included updates.
Repeat for a steady interval and compare the phase sums, medians and nearest-rank p90 values in milliseconds.
`elapsed_ms` sums every `[upd] total` in the range, including dropped updates, from the submission before the first selected update to the last selected submission.
For the first submission of a run, the interval starts at window-loop startup.
Like `[upd-summary]`, `update_ms` and the phase statistics exclude dropped updates; detail and host statistics and counters also exclude them.
An all-dropped range still reports elapsed time, with zero update samples and `null` for median, p90 and p95.
Only the five entries in `phases_ms` partition `update_ms`, up to rounding in the log.
The `game` phase includes host and script execution and cannot identify individual gameplay systems.
In `details_ms`, `advance` measures the whole game loop. The `game_loop` field includes its own exclusive time plus `host_advance`.
For example, a 12 ms advance can report 9 ms of `game_loop`, including 3 ms of `host_advance`.
`sync_drain` is inclusive. Its `sync_drain_exclusive` time already counts toward `render`.
Read `drains` for the call count. A drain can report zero `sync_render_drain` time when no render thread is attached.
These CPU wall times can include waits. Adding them to phase totals double counts work.
The `gap` is already part of `total`.
`host_ms.total_inclusive` includes the five `[advance-phase]` stages plus `host_ms.remainder`, the time outside those stages.
The host timings overlap the submission phases; do not add them to those phases or add the inclusive host total to its parts.
If any host record is present for a frame but a stage or the footer is missing, `host_incomplete_frames` lists the frame and its host timings are excluded.
Repeated build counters are summed within each update.
`builds` splits the offscreen builds of the interval into `ordinary` and `synchronous` by each build's `replay_sync` flag, and sums `lists_replayed`, `lists_built` and the `replay_*` counts for each kind.
Builds without a flag are `unclassified`, `total` covers all three, and `total.lists_built` equals `counters.lists_built`.
`replay_repacked` is a subset of `lists_replayed`. An older build that omits the count contributes to `without_replay_detail`; an explicit zero counts as reported.
Each build is read once from its group in the `[upd]` row; the `[drain-phase]` and `[list-runs]` rows repeat the same builds and are ignored.
A field is `null` when no build of that kind reports it, and `without_replay_detail` counts builds that lack at least one `replay_*` field, so missing detail does not look like zero misses.
Missing or duplicate updates invalidate the range.

For draw-list costs, read `details_ms.renderer_list` and `details_ms.mesh_list` alongside `details_ms.adapt`.
The report sums each list timer across mappings within an update before converting nanoseconds to milliseconds.
Each timer contributes a sample only when present. An explicit zero counts as a sample.
Both list times are already included in `adapt`. Do not add them to `adapt`, `scene` or the update total.
`adapter_mapping` reports only the outer span's remaining time after excluding `adapt`.
Use `counters.renderer_list_calls` and `counters.mesh_list_calls` for the number of calls across the interval.
The renderer cache counters appear in `counters` as sums over the included updates and in `counters_per_update` with the samples, sum, median and p90 of the per-update values.
A median `renderers_remapped` near zero with `renderer_cache_dropped` at zero shows that the cache hits.

`viewer_submit` measures the CPU handoff to the submission lane. `gpu_submit` covers ordered graphics submission.
`surface_acquire` includes time waiting for a drawable. `present` times the window's pre-present notification.
These CPU timings describe submitted updates. They cannot establish GPU completion or displayed frame rate.
Use a separate run with phase timers off to measure displayed frames or the time from input to returned control.
