# Architecture

Real Disunity has one native world, one C ABI over it, one .NET host, one `UnityEngine` implementation and one renderer. Rust games and C# games use the same implementation of each. This page says which crate owns which responsibility, how a frame flows through them, and which rules keep it that way. The original design and its reasoning are in [#38](https://github.com/acoliver/real-disunity/issues/38).

## Ownership

Every behavior has exactly one owner. When something is missing, extend its owner. Do not add a second world, host, Unity API, renderer, or a selectable mode or profile for the same behavior.

| Responsibility | Owner |
| --- | --- |
| Running object state: identity, typed components, hierarchy, clone, lifetime, lifecycle scheduling, clock, input, coroutines, 2D physics, UI layout and text | `crates/world-simulation`. Typed Rust with no JSON, CLR, wgpu or filesystem dependency. |
| The C ABI: foreign-buffer validation, handles, result and buffer ownership, calls into the world | `crates/disunity-ffi`. No domain rules. |
| Managed execution: booting .NET, loading assemblies, dispatching callbacks | `DisunityHost` in `crates/disunity-runtime`. One host per process. |
| `UnityEngine` names for C# code | `csharp/Disunity` (`Disunity.Engine`), one assembly. `Disunity.Hosting` holds host helpers and `Disunity.Native` holds generated imports. |
| Turning world state and scene descriptions into render input | `crates/render-plan` (CPU only). |
| Drawing | `crates/render-scene` on the `render-gpu`, `render-lighting`, `render-shadow` and `render-post` services. |
| Window, input events and presentation | `crates/scene-viewer`. |
| Reading Unity projects | `crates/unity-import`, an offline content tool with no runtime, simulation or renderer dependency. |
| The single dependency a game takes | `crates/worldrunner`, a facade that only re-exports. |

## Crates

`.hn/quality-rules.toml` assigns each engine crate to a layer. `cargo xtask policy` enforces the [allowed dependency directions](quality-gates.md#dependency-and-layer-policy).

Among engine workspace members under `crates/`, only Graphics crates, `scene-viewer` and `play` may depend directly on `wgpu`. The check uses Cargo’s package name, so it also covers renamed and inherited dependencies. It checks optional, target-specific, build and development dependencies even when the current build does not use them. Games and external shells run their own dependency checks.

| Layer | Crates |
| --- | --- |
| Foundation | `core-types` (identifiers, units, hashes), `jobs` (shared CPU job lanes), `asset-id`, `catalog`, `package` (content-addressed packages), `texture`, `mesh`, `material`, `import-schema`, `camera` (CPU camera math), `script` (sandboxed Lua 5.4), `unity-serialized` (Unity's binary serialized file format), `world-simulation`, `disunity-ffi` |
| World | `world-schema` (world documents), `world-model` (semantic world documents), `world-generation` (deterministic seed-based generation), `save` |
| Bridge | `render-plan` |
| Graphics | `render-gpu`, `render-lighting`, `render-shadow`, `render-post`, `render-program` (Unity player shader programs; `render-scene` draws them), `render-scene` |
| Host | `scene-viewer` |
| Managed | `disunity-runtime` |
| Tool | `unity-import`, `content-tool`, `original-games` (public game sources fetched read-only at pinned revisions), `play` (runs a game's scene or built player in a window), `xtask` |
| Facade | `worldrunner` |

Running object state belongs to `world-simulation`.

`world-simulation::navigation` owns caller-populated tile-cost grids, directed links, deterministic synchronous path searches and cost-bounded floods. Grid clones share immutable copy-on-write cost blocks and link indexes; tile and link changes advance a revision that paths report and can validate against newer grids. Profiles control area multipliers, link-kind masks and expanded-node budgets. Queries can select several goals, constrain movement to a circle measured from the grid's first outer corner in tile-size units, or request a potentially expensive partial route to the reachable tile nearest a goal. Region labels are lazily cached per 64-by-64 sector, and blocked/open tile updates relabel only affected sectors before rebuilding the joined map; an early unreachable refusal ignores the circle. Searches use an admissible octile estimate scaled by the exact lowest cost-to-distance ratio across ground movement and usable links. A cheaper link lowers the scale by its ratio instead of switching the estimate off. Eight-way movement prevents blocked-corner cuts. Partial paths end at expanded tiles and break equal nearness by cost, then tile index.

## A frame

For a Rust game:

1. The game pushes timestamped input into the `World` and calls `World::advance(elapsed)`.
2. The world admits whole fixed steps, then runs lifecycle work, fixed updates, physics, contacts, the dynamic update, coroutines, the host's delayed tasks, late update and end-of-frame cleanup in a fixed order ([frame advancement](simulation/advancement.md#dispatch-contract)). The delayed-tasks callback runs only when the host registered one with `set_delayed_tasks`; managed hosts use it for main-thread work such as completing `ResourceRequest`s. With no scripts attached, `advance` returns `Advance::Complete` directly.
3. `world_simulation::presentation::extraction::extract_world` reads sprites, tiles and the camera into a `WorldRenderPlan`, and `extract_ui` adds UI glyphs. Native XY geometry becomes scene XZ coordinates here, once.
4. `render-scene` prepares the plan as a dynamic contribution, and `scene-viewer` presents it, or `render-scene` captures it offscreen.

For C# scripts, step 2 is driven through the ABI. `DisunityHost::advance` calls `disunity_world_advance`. Each time a script must run, the world returns one callback work item. The host releases the ABI call, invokes the managed method, then calls `disunity_world_resume` with the outcome. Managed code never scans for ready scripts itself. Step 3 runs inside the native library through `export_presentation`, and the result is passed to `WorldSceneContribution::new` with the application's sprite textures.

The engine is one image per process. `disunity-runtime` links `disunity-ffi` as an rlib and calls its functions directly, and the executable that boots a host (`play`, `worldrunner` tests, the runtime's own tests) links with dynamic export (`-rdynamic` on Linux, `-Wl,-export_dynamic` on macOS; on Windows MSVC the linked `disunity-ffi` object carries the exports) so the `disunity_*` functions are visible to the managed side. `NativeLibrary.Configure` receives the executable's path, and the C# resolver binds its imports to the main program (`NativeLibrary.GetMainProgramHandle`) when that path is the process image. Both sides see one object table in one `STORE`, and Play holds one copy of the engine. `disunity-ffi` keeps its `cdylib` for the second host shape, where dotnet is the main process (the C# test projects, PortableFixture and SceneTests): there the resolver loads the library by path. The ffi build generates a table that pins every export (`export_pins.g.rs`), so an executable keeps the functions no Rust code calls, and the `records` module that `disunity-runtime` re-exports as `native`. The same generated file holds the Windows MSVC `/EXPORT:name` directives, one per function, as a `.drectve` section in the object that holds the pin table; an executable that links the rlib exports the ABI, and a target that does not link it receives no directive. The pin and surface tests check the directive text on every host, and the exports test in `play` asks the managed side to look each name up in the main program (`NativeLibrary.TryGetExport`), which covers the ELF, Mach-O and PE export tables. No Windows host has linked with the directives yet.

3D content bypasses the world: a game builds a `RenderScene` directly and gives it to the renderer.

## Native short-clip audio

`world-simulation::audio` owns bounded WAV decoding, typed commands and handles,
voice state, voice/master gain, master mute, named option buses, tiered ducking,
linear resampling and hard-clipped f32 stereo mixing. Bus controls and ducking
rules travel through the same typed native commands as play and stop. Playback
does not cross the C ABI. Like the UI router, the mixer is a caller-owned session
service in the existing simulation owner. No device or wall clock enters that crate.

`scene-viewer` owns cpal device startup and shutdown, the mixer worker and a
preallocated atomic sample ring. Retained host and event-host interfaces share
one audio service. Device failures are readable statuses and driver events;
natural voice endings use the same session event hook as work and timers.
Physical device startup is explicit. Windowless execution selects a null sink
and advances the mixer only with `advance_time`. See the
[mixer contract](../crates/world-simulation/README.md#short-clip-audio) and
[device/callback contract](../crates/scene-viewer/README.md#short-sounds).

## Invariants

- **Memory safety.** The workspace lint table sets `unsafe_code = "forbid"`. Only `disunity-ffi` (the C ABI) and `disunity-runtime` (loading .NET, resolving its entry points and reading explicit platform inputs) contain unsafe code, and they do not inherit the workspace lints. `script` also does not inherit them; it has no unsafe code of its own but links the vendored Lua C library through `mlua`. Keep new unsafe code inside those two crates.
- **Explicit inputs.** Library code takes devices, settings, paths and budgets as arguments. There is no global state. CPU crates do not read environment variables, and `cargo xtask policy` scans them for lookups. `render-gpu` honors wgpu's diagnostic variables such as `WGPU_BACKEND` when it creates an instance.
- **Fail explicitly.** Unsupported Unity API, unsupported content and out-of-range settings return typed errors or throw named exceptions. There are no no-op stand-ins and no silent fallbacks.
- **No per-game code.** The engine and importer contain no per-game overlays, field aliases, substituted assets or ignored-script lists. A game that needs something gets the general behavior, tested with synthetic fixtures.
- **Unchanged games.** Original game scripts, assets and behavior stay unchanged apart from API binding and harness configuration, as specified in [CONTRIBUTING.md](../CONTRIBUTING.md). The pinned public games are fetched by `original-games` for the repository's tests and [play command](../crates/play/README.md). External contributors may use a separate private harness.
- **Generated ABI bindings.** The C# bindings and layout checks are generated from the Rust ABI and checked in. A build fails if they drift; regenerating them is a deliberate copy. The procedure is in [`csharp/README.md`](../csharp/README.md).
- **Determinism where it is promised.** World generation is bit-identical across platforms ([portable generation contract](../crates/world-generation/DETERMINISM.md)). The simulation clock is exact rational time.

## Coordinates and units

The scene renderer is right-handed and Z-up. Scene documents use integer millimetres, micro-units for fractions and millidegrees for angles, and convert to metres at the GPU boundary. `world-schema` documents are Y-up metres, converted to the scene by `(x, -z, y)` in `render-plan`. `world-simulation` uses metres and radians; 2D physics runs in the XY plane by default and can select XZ. Any new boundary between these frames must make its conversion explicit at that boundary.
