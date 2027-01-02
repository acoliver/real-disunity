# Desktop and windowless scene host

Call `RetainedHost::request_shadow_caster_report` or the event-host equivalent to attach one
object caster report to the next submitted frame's `RetainedFrameStatistics`. Read the report and
its frame number from that statistics snapshot. No report is computed without a request; plain
scenes return an empty report.

`ViewerOptions` configures the scene host, including `RetainedHost`. A frame is
requested whenever the renderer admits it; pacing is the surface present mode's:
a vsync mode paces frames at the display, and an uncapped mode leaves them
uncapped.

For measurement runs, call `host.with_window_on_top(true)` after either
`RetainedHost` constructor to keep the desktop window above ordinary windows
with `winit::window::WindowLevel::AlwaysOnTop`. This option is off by default.

## Short sounds

`RetainedHost::audio()` and `RetainedEventHost::audio()` expose the same
`AudioService`. Call `start_device()` explicitly before playback; construction
never opens a device. Load a bounded PCM WAV with `load_wav` or interleaved stereo i16 samples with `load_pcm`, then use `play`
with a clip handle and gain, `play_together` to start several clips on the same
output frame or none of them, `unload` to release a clip, `stop`, `set_master_gain` and `set_mute`, or typed
`AudioCommand` controls. Natural endings deliver `RetainedEvent::AudioFinished`
through the driver event hook, including while presentation is paused. Stop and
shutdown cancel voices without a natural-ending notification.

`configure_bus`, `play_on_bus` and `replace_ducking_rules` expose the same mixer
bus/ducking controls through both retained host interfaces. Typed commands use
`ConfigureBus`, `PlayOnBus` and `DuckingRules`; existing `Play` and `Stop` commands
remain valid and unrouted playback bypasses buses. Bus and rule changes can be
configured before device startup, but fail after shutdown. Routed admission uses
the same device-status and pending-completion limits as ordinary playback.
Configuration errors, including unknown bus names and unsupported envelope names,
come from the shared CPU mixer. Audio playback commands do not cross the C ABI;
there is no ABI record or revision change. See the
[bus and envelope contract](../world-simulation/README.md#option-buses-and-ducking).

`pause_mask`, `pause(bits, ExistingVoices::{Continue, Suspend})` and `resume(bits)`
forward to the same mixer under its existing lock. These controls and their
`AudioCommand::{PauseMask, Pause, Resume}` forms work before startup and reject
`Closed`; no second reason mask lives in the service. Device cleanup and null-device
setup cancel voices while preserving held reasons. Accepted output-rate changes
also preserve reasons but require empty voice and completion slots.
The read-only query returns `Result<u32, AudioServiceError>`; its typed command
returns `AudioReply::PauseMask`.

`play_with_options` and `AudioCommand::PlayWithOptions` use the same status and
pending-completion capacity checks as ordinary playback. `PlaybackOptions::new(gain)`
is pause-eligible; setting `pause_eligible: false` admits independent UI, music or
other caller-selected sounds on any existing bus. Eligibility is never inferred
from a bus name or the host clock. Suspended voices retain capacity and cursor
and cannot finish until resumed; ineligible voices continue under explicit null
host-time advancement. The mixer defines the [reason and detector semantics](../world-simulation/README.md#pause-reasons-and-voice-eligibility).
Pause and resume affect subsequent mixing only. They cannot withdraw samples
already queued in the physical output ring; no instantaneous speaker silence is
promised.

`pause_voice` and `resume_voice` pause and resume one voice on its own flag,
returning `false` when the handle is no longer playing. `set_voices_paused`
applies the change to several voices under one lock and returns how many
handles were playing and changed state. Global pause and resume do not touch
the per-voice flag, and a resumed voice stays silent while a global pause
suspends it. `played_position(voice)` returns whole source frames at the clip
rate that the device has played, not what has been mixed, and it never goes
backwards, except that a looping voice returns to zero each time its clip starts
again. The worker records where each voice stood at the start of every
128-frame block and keeps the 16 blocks the ring can hold, so the callback stays
free of locks and allocation. After a natural end the position stays at the clip
end; after device loss it stays at the last played frame. The 32 most recent of
these are kept. With the null device, rendered frames count as played.

`status()` distinguishes `Ready`, `Closed` and `Unavailable` reasons: not started,
null device, no device, open failure, unsupported configuration and device loss.
Transitions deliver `AudioStatusChanged`; startup failures also provide
`device_error()`. Physical playback is rejected unless the device is ready.
The default mono/stereo device must provide f32, i16 or u16 output. Device errors
stop the mixer and cancel pending voices. Drivers choose what to do next.

Windowless initialization always selects the null device and refuses physical
device startup. Its status remains `Unavailable(NullDevice)` even while simulated
voices run. `advance_time` renders at 48 kHz, carrying fractional frames between
calls. `frame` or `poll` delivers the resulting endings; wall time alone cannot
complete a simulated voice. To retain the rendered samples, install
`AudioCapture::Hash(Box::default())` or
`AudioCapture::Buffer(BufferSink::new(48_000)?)` through
`host_mut().audio().set_capture(...)`; `HashSink` and `BufferSink` are in
`worldrunner_world_simulation::audio::headless`. Each advance appends the same
128-frame blocks the null device renders. `take_capture()` returns the installed
sink, also after shutdown; replacing a capture returns the previous one. Capture
is available only while the service has `Unavailable(NullDevice)` status and does
not enable physical output. A 16,666,667 ns step renders 800 frames, with one
additional frame every 62,500 steps. For exact 1/60 s fixed-step timing, use
`TickRenderer` with `TimeSpan::new(1, 60)`; null-device timing follows the
`Duration` supplied to `advance_time`.

A mixer worker fills a preallocated 2048-frame atomic stereo ring in 128-frame
blocks. The cpal data callback only reads samples, converts to the output type
and advances atomic cursors. It allocates nothing, takes no lock and calls no
user hook. Underruns output silence without completing unconsumed audio. Endings
are delivered only after the callback consumes their final block, which indicates
handoff to the OS rather than audible speaker completion. Stop, gain and mute
changes affect subsequent mixing; already queued samples can remain for up to
2048 frames, in addition to device latency. The host polls device events at a
5 ms wakeup interval independently of frame cadence. Shutdown stops the stream,
joins the worker and closes admission before notifying the driver.

The only direct audio dependency is `cpal` 0.15.3, licensed Apache-2.0,
with default features disabled. Linux requires ALSA development libraries
(`libasound2-dev` and `pkg-config` on Debian/Ubuntu). The repository's lavapipe
package list does not install ALSA, and the hub's `rd-gate` image provisioning
is outside this repository. Verify that image's packages before requesting its
gate; changing protected CI configuration requires Andrew.

For an explicit audible check later, run
`cargo run --locked -p worldrunner-scene-viewer --example tone`. It plays one
second of 440 Hz at gain 0.15. Tests never run this example or open a device.
See [the mixer contract](../world-simulation/README.md#short-clip-audio).

## Video with sound

`VideoPlayback` plays any `worldrunner_texture::video::VideoDecoder` with its
tracks. Call `update(now, audio)` each tick and draw `current_frame()`. While the
clip track plays, the picture follows the frames the device has played. Without a
clip track, or after it ends or loses its device, the picture follows `now`. A
video also plays, silently, when the service has no device.

`TrackLoop` says what a track does when a looping picture starts again: `Once`
plays through once, `Own` repeats on its own length and `WithPicture` starts again
with the picture. The clip track cannot use `Own`. Each loop decodes the first
picture again, and `WithPicture` tracks are silent until it is ready.

`play` loads the tracks; `stop`, a failure and dropping the player stop and unload
them. The mixer shares each `PcmTrack`'s samples, so a loaded track is in memory
once. `pause` holds only this video, and does nothing once the picture has finished:
tracks that outlast it play on until they end or `stop` is called. During a global
pause a clip track stops, and the picture with it; a video without one runs on
`now`, so hold that clock too. Tracks that end by themselves deliver
`RetainedEvent::AudioFinished` like any other voice.

## Native window focus

Both `RetainedHost::focus_window()` and `RetainedEventHost::focus_window()`
forward one immediate request to the session's native window, including during
presentation pauses. They return `WindowControlError::NoWindow` before native
window creation and `WindowControlError::Unsupported` in windowless sessions.
Cursor controls retain `CursorError::Unavailable` when there is no native window.
A successful request does not guarantee that the window system grants focus.
Focus changes arrive only as ordinary `RetainedInput::Focused(bool)` events;
the request generates no input. The hosts and error type are also exported by
`worldrunner::scene::viewer`. See the
[window control contract](../../dev-docs/rendering/frame-executor.md#retained-native-window-controls).

## Host timers

Both retained host interfaces provide `timer_at`, `timer_every`, `timer_now` and
`cancel_timer`. Drivers receive `RetainedEvent::Timer { handle }` even during
presentation pauses. The service bounds live timers at `MAX_HOST_TIMERS` (256)
and returns typed `TimerError` admission errors. Repeating timers skip missed
intervals. Windowless sessions freeze the host clock at initialization; use
`WindowlessRetained::advance_time` before `frame` or `poll` to advance timers
and update ticks. Shader time remains independent. See the
[delivery and clock contract](../../dev-docs/rendering/frame-executor.md#retained-host-timers).

## Retained resource replacement

`RetainedUpdate::Resources` validates the proposed resources and meshes against the
live object table before publishing a new scene snapshot. A rejected replacement
leaves the cached snapshot, pending object edits, and readiness generations unchanged.

## Picking the presented scene

`RetainedHost::pick([x, y], include)` and `RetainedEventHost::pick` query the
last presented frame on the event thread. Coordinates are continuous physical
pixels from the top-left window corner, matching `RetainedInput::PointerMoved`.
Do not multiply them by the display scale. `include: FnMut(ObjectId) -> bool`
can consult the game's selectable-ID set. A hit returns `RetainedPickHit` with
`generation` and a render-plan `PickHit` containing the object ID, distance from
the near-plane ray origin in metres, scene-space point, triangle and barycentrics.
These types are re-exported through `worldrunner::scene::viewer`.

The host freezes the resolved camera, physical viewport, resident resources and
object placements only after a successful presentation submission, before the
`Presented` callback. Accepted edits and renderer readiness cannot change that
snapshot. A move, removal, resource replacement, camera edit or physical resize
becomes pickable only with its presented frame. Misses, excluded objects,
nonfinite/out-of-viewport pixels and queries before the first frame return `None`.
The snapshot remains available during presentation pauses. Submission follows the
host's existing presentation contract and does not assert GPU completion or OS
scanout. Windowless ordinary submissions publish the same snapshot; an accumulated
capture publishes its frozen unjittered view when the capture completes, without
emitting `Presented`. Desktop capture-only work leaves the displayed snapshot alone.

Snapshots share meshes, textures, materials and unchanged object tables through
`Arc`. A published object edit copies the previous table only if a displayed
snapshot still references it. Accepting an edit keeps the existing batch-sized
cost. There is no GPU readback or physics world. Each presented snapshot owns a
render-plan `PickIndex` (a bounding-volume hierarchy over the placements' world
bounds), built by the first pick against that presentation and shared with later
presentations that change neither the scene nor any object. Repeated picks of an
unchanged presentation reuse it, a ray that misses every placement does no
per-placement work and never consults `include`, and a presentation nobody picks
against builds nothing. A presentation that carries object edits discards the index
and the next pick rebuilds it in O(objects log objects); until then the previous
presentation keeps its own index, so the displayed frame stays pickable while a
replacement is pending. Picking uses undeformed resident LOD-zero triangles and material/LOD-slot sidedness.
Texture alpha, shader wind, distance-fade dithering, billboard replacement, terrain,
water and UI are outside this geometric query. This is suitable for object selection,
but does not reproduce every shaded pixel. The retained object API has no separate
visibility flag: removing an object removes its pickable geometry at presentation.
See the [CPU query contract](../render-plan/README.md#cpu-object-picking).


## Retained run activity

On macOS, retained desktop and windowless runs hold an `NSProcessInfo` activity
with exactly `UserInitiated | LatencyCritical` to prevent App Nap while backgrounded
or occluded. Desktop activity starts before event-loop creation and lasts through
shutdown and renderer cleanup. Windowless activity starts before renderer startup
and stays active between `frame` and `poll` calls until shutdown or drop. Startup
failures, runtime failures and cancellation release the token after cleanup.
Other platforms hold no platform activity. `UserInitiated` disables idle system
sleep. No separate power-assertion API is called; display sleep and occluded-window
presentation policy are unchanged.

Set `ViewerOptions::activity_reason` to a nonempty string using `.into()`, for example
`"Capturing a scene".into()`. `ActivityReason::default()` supplies
`"Retained scene execution"`. Empty reasons return `ViewerError::InvalidOptions`
before activity or renderer startup. The reason is used only by retained runs.

## Opaque capture attribution

Retained recipes accept `CaptureOutput::Albedo`, `SunVisibility`, `DirectDiffuse`,
`AmbientDiffuse`, `EnvironmentSpecular` and `SunSpecular`. Read them through the
matching `RetainedCaptureProducts` accessors (`direct_diffuse()`, for example).
All return linear `RGBA16Float` decoded images, top-left first, at native raster
extent. RGB albedo is unitless reflectance after textures, terrain-layer blending,
contact surfaces and projected decals. Sun visibility is strength-adjusted
unitless directional visibility in [0, 1], replicated in RGB. Alpha is opaque
coverage; uncovered pixels are zero. These products precede exposure, fog and
post-processing and exclude water, transparency, sky and dynamic sprite/UI draws.
They use a single pixel-centre sample even when forward colour uses MSAA.
Recipes must have one unjittered sample, no supersampling or advancing clock, and
no native RCAS accumulation.

Capture-only opaque pipeline permutations replay the existing material shaders
and directional map without advancing frame state. Depth-fitted captures encode
these replays in the fitted drawing transaction, preserving its selected terrain
pages and bindings. This avoids adding targets to ordinary draws and keeps
material and shadow calculations shared with lit colour.
Each requested product charges its RGBA16Float colour and Depth32Float replay
targets (12 bytes per raster pixel), readbacks and decoded storage against the
shared capture-recipe reservation (256 MiB by default). Descriptor planning and live admission
reject requests exceeding that pool with `CaptureRequestError::RecipeBudget`;
planning wraps it in `ViewerError::Capture`. Live admission also accounts for
outstanding reservations. With no attribution request, no replay targets or pipelines are
created and existing presentation allocation totals remain unchanged.
`DirectDiffuse` is the sun diffuse lobe after directional shadow visibility and
any diffuse AO selected by the specular convention. `LambertianPrepared` uses
albedo times (1 - metalness), N dot L, and sun irradiance; the default convention
also applies Fresnel energy conservation and division by pi. `AmbientDiffuse`
contains hemisphere or SH diffuse after material and screen AO. `EnvironmentSpecular`
is the forward environment reflection radiance, including its split-sum factor and
specular AO, before SSR replacement. `SunSpecular` contains the directional specular
lobe, or the clipped disk when configured. Radiance uses the same linear scene units
as `LinearHdr`, without camera exposure.

The four radiance products reconstruct opaque surface lighting within RGBA16Float
rounding. Mesh emission (including packed-atlas emission), masked backlighting and
translucency are excluded. Terrain has none of those terms. Neither mesh nor terrain
surface lighting currently adds local lights. Fog, exposure, SSR replacement,
water, transparency, sky and post-processing are outside this sum. Compare against
`LinearHdr` only where those operations are absent, with unit exposure and one
forward sample. Unlit surfaces publish albedo as ambient and zero other radiance.

## Retained screen-space UI

Convert an existing `worldrunner_world_simulation::ui::contribution::UiRenderPlan` with
`render_scene::simulation::UiOverlay::new`, then submit
`RetainedUpdate::Ui(Arc::new(overlay))`. For textured graphics, use
`UiOverlay::with_textures(plan, &textures)` with a map from the graphic's texture
identity to the existing `SceneTexture` resource. Missing image identities are
errors. Text supplies its own linear glyph coverage.

This replaces text and graphics together in one ordered generation, without
preparing or uploading unrelated scene resources. Empty text and graphic lists
clear it. Resource, terrain and settings replacements preserve the accepted UI.
Capture observations include submitted draw counts in `scene.passes.ui`;
fully clipped draws are excluded.

Positions and clip bounds are physical pixels from the lower-left corner. The
shared compositor draws solid, translucent and textured quads after tone mapping
and post filters, using straight-alpha blending without scene depth or lighting.
Text and graphics sort together by `RectLayout::draw_order()`: Canvas layer,
Canvas order, then hierarchy preorder. Later surfaces cover earlier ones, as in
`UiRouter` hit testing. Graphics precede text on the same object.

Every contribution clips to the extraction viewport and its object's explicit
`CanvasRenderer::clip_rect`, measured in root-canvas coordinates. Bounds round
inward to whole-pixel scissors, including for rotated element geometry. Scissors
also intersect the current output extent. Re-extract when the viewport changes;
existing contributions keep their pixel coordinates on resize. Soft clipping and
stencil/pop-material masks are not implemented.

Only overlay text is accepted; camera/world text canvases remain on the scene
path. Graphics already projected to screen pixels are accepted; world graphics
are rejected. Linear HDR and opaque-term capture products exclude this
display-space UI. Built-player retained-driver UI export is not connected yet.

## Retained camera updates

`RetainedUpdate::Camera { pose, lens, convention }` preserves temporal history.
For a teleport, view reset or scene switch, submit
`RetainedUpdate::camera_with_continuity(pose, lens, convention, CameraContinuity::Cut)`.
`CameraContinuity::Continuous` has the same behavior as the ordinary `Camera`
variant and is the continuity default. Both forms validate and publish the camera
in the ordered retained-update queue.

`RetainedUpdate::camera_with_shadow_policy(pose, lens, convention, continuity,
Some(policy))` adds directional-shadow reception to that same transaction.
`policy` is `CameraShadowPolicy::Enabled` or `CameraShadowPolicy::Disabled`.
Disabling suppresses cascade caster passes and receiver sampling of cached shadow
maps. The maps stay cached, and caster changes made while disabled remain pending
for refresh when shadows resume.
`None`, `Camera`, `CameraWithContinuity` and frames without a camera update preserve
the currently published policy. The policy takes effect only after its generation is
published on an admitted retained frame or accumulated-recipe sample, and remains
effective across resident rebuilds. Enabling requires a startup-selected
shadowed resident. Enabling on a Plain scene returns `UnsupportedScene` and
rejects the entire camera transaction.
Disabling on Plain is accepted as a no-resource request and publishes with the
camera generation without installing shadow resources. The viewer reads no world
camera itself: `play` publishes the presented camera's `renderShadows` through this
policy (see `crates/play/README.md`).

A cut discards TAA and temporal-upscaler history, restarts projection jitter at
index zero, and replaces previous camera, jitter and animation time with the new
frame's values for velocity producers. It also resets shadow depth-fitting
evidence, contraction filters and retained cascade maps. Exposure adaptation is
preserved across cuts; the separate `reset_exposure()` API requests an explicit
restart. SSAO and SSR use current-frame products and have no separate temporal history.
The reset happens before encoding the first submitted frame with the cut view.
Multiple published cuts before that submission collapse into one reset. An
abandoned or cancelled frame does not consume the cut; a later continuous
update does not erase it.

`RetainedFrameStatistics::temporal_history_reset` and
`RetainedCaptureObservation::temporal_history_reset` report
`TemporalHistoryReset::CameraCut` for the affected submission, otherwise `None`.
Capture observations freeze this field with the source frame's scene statistics;
accumulated recipes report their first sample after warmup.

## Object contours

A scene whose `SceneEffects::contours()` defines at least one outline style reserves the
contour ID targets (`RendererConfiguration::contour_ids`) and their allocation inventory. The
viewer derives this from the effects it presents, so the host does not declare it: initial
content, `RetainedUpdate::ReplaceScene` and `RetainedUpdate::Settings` all follow the table, and
a table without styles releases the reservation. Objects marked with `with_contour_id` are drawn
outlined. A scene without styles cannot carry contour members.

## Retained shadow light

Submit `RetainedUpdate::Settings` with effects updated through
`SceneEffects::with_shadow_direction` to move the shadow light without replacing
resident geometry. `None` follows the direct sun. Direct lighting, sky and the
celestial sun are unchanged. Interactive frames and same-frame captures use the
same shadow direction, including when depth fitting is enabled.

## Retained reflection settings

A `RetainedUpdate::Settings` that changes only screen-space reflection parameters,
such as distance, steps or thickness after a resize, reconfigures the frame renderer
and keeps the resident scene. Turning reflections on or off changes the receiver
pipelines, so that update prepares a new resident scene in the background. Changes to
SSAO, water, atmosphere or sky also prepare a new resident scene.

## Batch object updates

`RetainedUpdate::Objects(Vec<SceneObjectEdit>)` applies many `Add { id, object }`,
`Replace { id, object }` and `Remove(id)` edits as one atomic update that takes one
preparation slot. The host validates every edit first, then applies them to its object
table in place, so the cost grows with the size of the batch, not of the scene. The
scene's object list is rebuilt from the table only when the whole scene is needed: before a
settings, resources or terrain update. Edits apply in order:
the last edit to an ID wins, and an `Add` after a `Remove` of the same ID is
accepted. Adding an ID that is present, or replacing or removing an unknown ID,
fails the whole batch. A failing batch leaves the host unchanged and the error
names the edit (`object edit 3: unknown object ID`). An empty batch is accepted
and takes no slot. The single-object variants keep their behavior.

## Retained scenes from a world

`edits_from_world_changes` turns one drain of `World` changes into a `Vec<SceneObjectEdit>`,
using a `MeshResolver` from `worldrunner_render_plan::simulation::mesh_instances` and an
`ObjectIdMap`. A resolver that only maps handles builds default scene objects with the
instance's tint. A resolver that overrides `resolve_template` returns
`MeshTemplate::Objects`, the scene objects the host draws for the instance with every field it
sets (LOD distance scale, fade, tint, shadow flag). Extraction replaces only each object's
transform with the instance's world transform.

A host whose own placement policy computes the scene transform (quantized saved orientation,
axis conventions, per-entity scale) returns `MeshTemplate::Placed` instead. Extraction returns
those objects unchanged, transform included, and does not read the world transform. The journal
still decides which objects are extracted again, so the host writes every input of its
placement to the `World`.

One world object may resolve to several scene objects, such as LOD levels or impostor cards.
`ObjectIdMap::from_initial` takes one world handle per retained scene object in the initial
scene's order and gives a handle that appears several times its ids in that order; `get_all`
returns them. Edits add, replace and remove all of an object's ids together. When the resolver
returns more objects than the object has ids, the extra ones are added under fresh ids; when it
returns fewer, the surplus ids are removed. Ids are never reused.

`MeshExtractOptions::with_millimeters_per_unit` sets the world unit (default 1000.0, meters) for
`edits_from_world_changes_with` and `extract_mesh_instances`. It applies to translation
only; scale stays a ratio. Whole world units are exact up to 2^24 because positions are `f32`.

## Presentation settings

Set `present_mode` to `PresentMode::Fifo`, `FifoRelaxed`, `Mailbox`, `Immediate`,
`AutoVsync` or `AutoNoVsync`. The examples use FIFO and
`desired_maximum_frame_latency: 2`, the host's default presentation behavior.
Automatic modes delegate concrete mode selection to wgpu and do not need to
appear in the surface's advertised modes. For an explicitly selected concrete
mode, startup returns `ViewerError::UnsupportedPresentMode` before configuring
the surface if it does not advertise that mode. Concrete modes have no fallback.

`desired_maximum_frame_latency` must be positive. It is a wgpu hint, which the
backend can clamp to its supported range. It is independent of
`frames_in_flight`, which bounds admitted engine submissions in `1..=3`.
Windowless hosts validate both presentation fields but ignore them because they
have no surface.

## Game rendering

`ViewerOptions::game` carries a `GameRendering` into every renderer the viewer builds: the `GamePasses` inventory from `worldrunner-render-scene`. The viewer registers the inventoried factories when it allocates the renderer and again after every reconfiguration, so a game's persistent targets survive replacement while their declarations are unchanged. The targets belong to the viewer's renderer: a replacement the factory refuses leaves them as they were. The default adds nothing and frames are the stock frames. `GamePasses::stock_replacement` combines all `GameFeatureFactory::replaces_stock` declarations. Replacing terrain skips its stock surface. Replacing water removes its stock draw and water confidence bank. Replacing reflections removes stock SSR, both confidence banks and the specular capture plane.

```rust,ignore
let mut options = ViewerOptions::default();
options.game = GameRendering {
    passes: GamePasses::new().with(Arc::new(MyGame::new())),
    declared: None,
};
```

`GameRendering::declared` registers the game's own material programs and, if it has one, its deferred route. `DeclaredRegistration::new` wraps a callback, which the viewer runs for each resident scene it prepares. The callback receives a `DeclaredRegistrationContext`: `gpu` is the renderer's device, `resources` holds what the callback declares for that scene, and `scene::<S>()` returns the receiver registered with `GamePasses::with_scene`. It returns a `DeclaredGameRegistration`. An error from the callback is reported as `ViewerError::DeclaredRegistration`. The `render-scene` README describes the programs and instance groups.

Tests: `presentation::game_tests` in this crate and `tests/game_passes.rs` in `render-scene`.

## Window dimensions

`size` requests dimensions in `1..=4096`. `WindowSizeUnit::Logical` uses logical pixels.
Set `window_size_unit` to `WindowSizeUnit::Physical` to request physical pixels regardless
of display scale. The window system may constrain either request. Windowless hosts use
physical pixels for both units. Resize events and retained host sizes use physical pixels.
After a display change, returning to the previous size updates capture admission and delivers
`DisplayChanged` with the current scale followed by `Resized`. Duplicate resizes are ignored.

`window_mode` selects the desktop placement. `WindowMode::Windowed` (the default)
opens a decorated window at `size`. `WindowMode::Maximized` maximizes it, and
`WindowMode::BorderlessFullscreen` covers the monitor the window opens on at
desktop resolution. `size` remains the restore size in every mode. The platform
reports the resulting surface through ordinary resize events, so reconfiguration
and the presentation follows the actual physical size. Retained drivers
change the mode at run time with `set_window_mode` on `RetainedHost` or
`RetainedEventHost`, for example from an Alt+Enter binding, and read the current
monitor's physical size and scale with `display`. The same `DisplayInfo` reaches
the initial content supplier as `InitialContext::display`, before the first frame,
so an application can choose its render scale from output pixels. Both return
`WindowControlError::NoWindow` before native startup. Windowless hosts reject any
mode other than `Windowed` at startup and return `WindowControlError::Unsupported`
from both calls.

## Memory admission

The device memory census counts live and reserved resources by class and owner. Presentation configuration can return `ViewerError::Configuration(ConfigurationError::Memory(refusal))` and scene upload can return `ViewerError::Draw(DrawError::Memory(refusal))`. `ViewerError::capacity_refusal()` returns the required and available bytes for either capacity refusal. It returns `None` for a device allocation failure with an underlying cause.
The viewer preserves authored mip levels unless you enable [texture residency tiers](#texture-residency-tiers). The tier policy selects how many top mip levels to drop before upload. A capacity refusal does not trigger a lower-quality retry.

Device creation prints the census capacity and source to stderr, for example `GPU memory census: capacity 7516192768 bytes (macOS)`. Sources are `sysfs`, `nvidia-smi`, `macOS`, `declared` and `assumed because unknown`. The census assumes 8 GiB of device-local memory when `gpu_usable_memory()` is absent or zero, including software, virtual and unclassified adapters. A positive `MemoryCensus::set_capacity` overrides the derived capacity. `set_capacity(0)` clears the override.

The census is the only limit on the viewer's device memory. It counts frame targets, GPU
readback buffers, shadow maps, the scene's resources, older generations until they retire, and
storage held by other users of the device. CPU copies of capture images, the padded CPU
readback and the capture-recipe pool are host memory and take no device capacity.

Desktop and windowless retained hosts reserve the configured capture-recipe pool
even when no capture is requested. Renderer generations share this one host-wide pool.
Admitting a recipe reserves storage without replacing targets.
Executing accumulated recipes can replace targets for their raster footprint or
RCAS selection; restoring ordinary presentation uses the same admission policy.
Ordinary desktop presentation does not reserve that pool. Attachment
replacement creates targets while previous generations remain alive, so the full
replacement peak must fit.

### Capture pool policy

`ViewerOptions::capture_pool` defaults to `CapturePoolPolicy::Fixed(256 * 1024 * 1024)`.
Choose a positive fixed capacity or `CapturePoolPolicy::Derived { recipes,
max_extent, headroom_bytes, granularity_bytes, cap_bytes }`. Supply a nonempty
recipe set and a nonzero maximum physical surface extent. At startup the viewer
sizes each declaration at `max_extent` using the initial frame samples and AO format.
It counts staging, decoded products and accumulation storage even if the recipe's
`max_bytes` would prevent a capture at that extent. It applies checked headroom,
rounding and the optional cap to the largest storage requirement.

Ordinary captures charge `Srgb8` at display size. `LinearHdr` uses the scene raster, bounded to
4096 pixels on its longest side before render scaling. Accumulation uses the full recipe raster
for both. Resize, effect changes and supersampling preserve capacity. A replacement scene installs
its derived capacity at publication. Inventories count shared CPU storage once and include targets
from every unretired generation. The pool reserves descriptor bytes without allocating them up front.
`RetainedFrameStatistics::capture_pool_bytes` reports the current capacity.

Declarations size the pool. Any recipe can run if concurrent requests fit. The derived policy reserves
whichever needs more storage: the current extent or `max_extent`. Admission checks `max_bytes` at the
current extent. Execution resizes the reservation to the frozen extent and checks `max_bytes` again.
Growth beyond the pool or the recipe limit can fail execution with `ViewerError::Driver`.
Each completed image keeps its frozen reservation in transit and in the host queue until delivery
or drop. Cancellation frees its bytes at handoff to the host. Both notifications count against
`with_capture_limit` until the driver callback returns, including when it returns an error.

Requests exceeding the pool or their own `max_bytes` fail synchronously with
`CaptureRequestError::RecipeBudget { required, limit }`; planning returns the same
error wrapped in `ViewerError::Capture`. Runtime reservation failures remain
`ViewerError::Driver`. A low cap allows host startup but rejects recipes that
exceed it. Zero capacities, maximum-extent dimensions, granularity or caps, and
empty recipe declarations fail option validation. Storage arithmetic overflow
fails with `CaptureRequestError::InvalidRecipe`.

`plan_presentation` returns an `AllocationSet` without allocating or reducing quality. Pass the
physical extent, viewer settings, effective scene effects, device limits and features, and
`PresentationPlanning`. Choose `PresentationCapture::Ordinary`, `Retained`, or `Recipe(&recipe)`.
Set `retained_effect_history` to false at startup and `ConfiguredFrameRenderer::has_effect_history()`
for replacements. History persists after disabling post-processing or restoring ordinary presentation
after a native-RCAS recipe. Planning and admission check auxiliary outputs before storage.
Depth fitting alone provides depth and normals. Ambient occlusion requires SSAO or active stock SSR.
Missing effects give `FeatureUnavailable`; unsupported accumulation gives `UnsupportedRecipe`.
Each padded, sample-packed readback must fit both the device buffer limit and 256 MiB.
For peak bytes, combine live inventories before `validate(limits)` so shared entries count once.
A derived plan describes startup sizing with the supplied effects. When planning
replacement effects for an existing host, pass `CapturePoolPolicy::Fixed` with
that host's `capture_pool_bytes` statistic to preserve its lifetime capacity.

## Texture residency tiers

Set `ViewerOptions::texture_tiers` to `Some(TextureTierPolicy { budget_fraction_micro,
max_dropped_levels })` to reduce declared scene textures at upload. `None` preserves
the authored chains. The fraction is in millionths of the device census
capacity: the adapter's usable memory less 512 MiB, or the capacity set with
`MemoryCensus::set_capacity`. When the usable memory is unknown, the census assumes
8 GiB before driver headroom. The tiers then use a capacity of 7.5 GiB.

Only handles in `SceneResources::reducible_textures()` participate. The scene
validates that these handles have no fixed-level or authored-size consumers.
The uploader chooses one global count of top mip levels to drop, using the
smallest count that fits the budget. Each texture retains a base of at least
4x4; cubes retain their authored chains. The remaining authored mip data uploads
directly, without resampling. If the maximum reduction still exceeds the budget,
the maximum is used and the reported choice has `fits: false`.

The chooser counts all live and reserved bytes, including retiring textures and game pass storage,
even above capacity. With unknown capacity it reports those bytes and keeps the authored chains.
It counts fixed textures, meshes, material uniforms, terrain sources and pages, shadow depth and
each specular cube once.
Runtime filtering also needs the source cube, GPU staging buffer and filtering workspace.
Replacement adds the new renderer's GPU allocations, including readback buffers. Host staging,
capture images, padded CPU reads and the recipe pool consume no device capacity.
The estimate excludes future game pass allocations and driver overhead. It sums in `u128`;
a total above `u64::MAX` cannot fit a known budget.

With a policy enabled, retained texture replacements and appends containing
textures prepare a complete replacement scene, so the global tier and its byte
totals are recalculated together. Other resource edits keep their in-place
upload path.

`RetainedFrameStatistics::texture_tier` reports the resident scene's choice:
`dropped_levels`, `authored_bytes`, `kept_bytes`, and `saved_bytes()`. Byte counts
cover the declared reducible textures. The field is `None` without a policy.
Queued scene preparation does not replace the current resident's choice.

## Selected adapter

Set `adapter_callback: Some(AdapterCallback::new(...))` to observe an
`AdapterIdentity` containing the selected adapter's name, `AdapterClass` and
`backend: wgpu::Backend` (for example `Metal`, `Vulkan`, `Dx12` or `Gl`).
Classes map directly from wgpu's device type: `Integrated`, `Discrete`, `Virtual`,
`Software` (CPU adapters), or `Other`. No classification is inferred from a name.
The backend reports the selected graphics API independently of hardware class.
`memory` is the adapter's `AdapterMemory` where the platform publishes it: Linux
DRM drivers with `mem_info_*` files in sysfs (amdgpu) give device-local, host-visible
and GTT totals; macOS reports two thirds of `hw.memsize` for integrated Apple GPUs.
It is `None` on platforms without a reader. Software adapters can have a reported
`memory`, but `gpu_usable_memory()` returns `None` for them. The device
census then assumes 8 GiB, and texture tiers use the census capacity.
`GpuContext::adapter_identity()` exposes the same identity in the scene renderer.

The configured callback or initial content supplier runs once if startup reaches
resolution, after desktop surface compatibility and backend census checks. The
callback runs on the calling thread. Resolution precedes GPU scene preparation.
The viewer creates a device afterward on owned paths and uses an existing device
on shared paths. It does not select a second adapter.
Return `Ok(Some(FrameSettings { frame_profile, shadows }))`
to choose the initial frame profile (including samples and render scale)
and directional shadow settings. These fields have
the same types as in `ViewerOptions`. `Ok(None)` or no callback preserves the
supplied options. A callback error aborts startup as `ViewerError::Driver`.

Use `RetainedHost::with_initial_content(options, supplier)` when content depends on
that adapter or the physical surface size. The one-shot supplier receives
`InitialContext { adapter: &AdapterIdentity, surface_extent: [u32; 2], display:
Option<DisplayInfo>, presentable_backends: Option<&[wgpu::Backend]> }` and returns
`SceneContent { scene, game, camera, settings }`. `display` is `None` for
windowless startup and when the platform cannot identify the monitor.

`game` supplies the complete `GameRendering` pass inventory, which can be empty.
`camera` supplies the pose, lens and view convention as a `SceneStartCamera`.
`settings: None` keeps the frame profile and shadows in `ViewerOptions`. The scene's camera and pass inventory come from the supplier.
`RetainedHost::new` derives them from `ViewerOptions` and uses the same CPU validation.

Desktop startup supplies `Some` for `presentable_backends` even without monitor
information. The list contains distinct backends under the effective instance
backend mask, ordered by the first enumerated adapter observed to support the
same surface for each backend. `None` means unknown, including windowless startup.
The census guarantees neither device creation nor support for scene features.
Before calling the supplier, the desktop census returns
`ViewerError::SelectedBackendDisallowed { backend, enabled }` if the mask excludes
the selected backend, or `ViewerError::SelectedBackendMissing { backend }` if the
backend is allowed but the census observed no adapter on it supporting the surface.

Desktop startup uses the window's physical inner size at surface creation,
regardless of the logical window size or render scale. Windowless startup uses
the configured `options.size`.
A zero dimension is preserved for a minimized desktop surface; rendering stays
suspended until a nonzero resize. Windowless sizes still require nonzero dimensions.
The supplied extent initializes `RetainedHost::size()` without a separate resize
event for that same size. Later different physical sizes still deliver
`RetainedInput::Resized`, including suspension and restoration.
The supplier replaces `adapter_callback`; specifying both fails with
`ViewerError::InvalidOptions`.
The selected scene is validated and its object/decal IDs, readiness, capture
features and capture pool are derived before allocating presentation and resident
resources. Owned paths then negotiate device features; shared paths check the
existing device's features. No temporary scene is uploaded.
Supplier errors are `ViewerError::InitialContent`; validation uses the existing
typed scene and option errors. The supplier is consumed when invoked and is never
retried, even if it or a later startup step fails.

Before startup, a supplier host has no scene: object queries are empty, `view()`
returns `Ok(None)`, and all scene edits return `InitialSceneUnavailable`.
Generation-zero captures queue within the request limit. Startup checks recipe features and page
requirements against the selected content. Both host types check recipe limits and reserve pool bytes
at the physical size before presentation allocation and owned device creation. While minimized, startup
and new requests budget at the configured size. Drawing stays suspended until resize, then execution
rechecks the physical size. Input, exit and concrete scene validation and pre-start edits remain available.

Desktop and windowless retained startup apply the decision before presentation
target allocation, scene preparation or residency. They use the existing option,
selected-adapter capability and census admission, with the same
`ViewerError::InvalidOptions` and `ViewerError::Configuration` errors. Startup checks
every queued settings generation against the resolved profile before presentation
allocation and, on owned paths, before device creation. Incompatible effects fail
as `ViewerError::UnsupportedScene`, even if a later generation removes them.
Derived capture-pool capacity uses the resolved sample count and ambient occlusion format. `RetainedHost::options()`
exposes the effective settings from the first driver update.

## Retained scene replacement

`RetainedHost::apply(RetainedUpdate::ReplaceScene(Box<SceneContent>))` validates the
bundle and queues it in one preparation slot. Read `accepted_generation()` after
success to identify the request. The scene, camera and pass inventory do not change at
admission. Earlier edits run first. Only UI edits without scene dependencies can queue
behind a pending replacement. Other edits and ordinary captures of the unresolved replacement
or UI behind it return `PendingScene`. A rejected generation never becomes capturable.

`RetainedEvent::SceneReplacement` reports the outcome before the next driver update. `Published`
means the renderer and host exchanged the scene together, before any guarantee of GPU completion.
`Rejected { reason }` keeps the old scene. Shutdown reports `Cancelled` for a pending replacement.
Once the host is exiting it refuses further edits without queuing work or advancing the generation.

The renderer validates the candidate on the running device and plans it for the latest
admitted physical extent. It waits while the surface is suspended or the old generation
has unfinished capture samples. Readbacks already submitted can complete after publication.
The census covers the overlapping live, staged and retiring allocations.
A replacement starts with fresh game targets and render history, preserves the published
UI overlay, and withdraws the offered `GameScreen`. The replacement camera starts with a cut.

### First native drawable readback

After queuing a replacement in `RetainedDriver::update`, pass `host.accepted_generation()` to
`host.request_first_presented_drawable` while that generation is queued. Only one request may be
outstanding through submission and mapping. If rejection reaches the renderer before the request,
the host reports `Failed(Superseded)` once. The next replacement can then request its own drawable.

`RetainedEvent::FirstPresentedDrawable` returns the requested generation and an
outcome. On success, `frame` uses the ordinary frame statistics sequence and `image`
contains tightly packed, top-row-first RGBA bytes from the native drawable. The copy
comes from the final output in the same submission that presents it. The result waits
for the submission lane to hand off the drawable and for the buffer map to complete.
This establishes the window system handoff. It does not establish physical scanout.

A refused generation, an attempt that draws offscreen, an unsupported surface
texture, a submission or map error, and shutdown end the request. The host never
substitutes an offscreen image or retries on a different frame. If the device is
lost after the presenting submission hands off the drawable, the pending readback
reports `Failed(Mapping)` before `RetainedEvent::Shutdown`. The desktop run still
returns the GPU error. Ordinary captures remain available through
`RetainedHost::request_capture`.

## Drawing while the window is occluded

A retained desktop host stops drawing while occluded by default.
Call `RetainedHost::set_keep_drawing_while_occluded(true)` before running an unattended session to keep driver updates and drawing on the usual cadence.
A zero-sized or suspended surface still pauses drawing.
An occluded window draws the same frame into a copyable offscreen color target, skipping native presentation.
The driver receives `RenderedOffscreen` with ordinary frame statistics in place of `Presented`; the displayed picking snapshot stays unchanged.
The capture receipt and its readback still follow the regular capture path.

## Retained frame statistics

`RetainedHost::statistics()` and `RetainedEventHost::statistics()` return the
latest `RetainedFrameStatistics`. It is absent before the first ordinary
submission and replaced before each `Presented` or `RenderedOffscreen` callback. A snapshot identifies
its renderer submission frame and published accepted scene generation. Frame IDs
share the capture/timing sequence; capture-only subframes can leave gaps between
ordinary snapshots. `resident_bytes` reports live GPU bytes at submission. Untracked classes read
zero. Individual class and owner reports saturate at `u64::MAX`. `total()` sums the full `u128`
class counts before that limit applies. The snapshot excludes outstanding reservations.
`upload_staging` counts the device's reusable upload staging since startup:
chunks created and held, uploads and uploaded bytes. Steady frames reuse chunks, so
`chunks_created` stops growing once the frames in flight have settled. Polling, capture-only work and queued
CPU edits do not replace it. Storage is one snapshot, with no event backlog or
GPU readback. Submission does not imply GPU completion.

`scene.passes.opaque_objects` and `scene.passes.prepass_objects` count the
indexed object draws the main camera's colour pass and depth/normal prepass
recorded, split into `meshes` and `impostors`, with their instance counts and
whether the pass drew gathered (`Compacted`) or per-range (`Ranged`) instances.
Material slots and transition complements each count as a draw; hidden and
culled placements do not. Decals shade receivers inline,
without separate draw calls. `decals_visible` is the selected volume count after
frustum culling, priority selection and the 32-volume shader limit;
`decals_total` includes all authored volumes in that submitted frame.

`textures` covers the authored texture table and `mesh_buffers` covers vertex,
index and transition payloads. Data that declared meshes of one upload share counts once,
until the last mesh that reads it is replaced. Resident bytes exclude driver overhead, staging
padding, instance buffers, internal textures and terrain resources. Uploaded
bytes are reported once per resident scene generation, including initial
residency; an unchanged subsequent frame reports zero uploaded bytes.

`scene.passes` reports CPU-encoded calls and instances for main terrain,
transparent water, background sky including discs, and four shadow cascades.
Skipped cascades report zero for that frame. Metadata, water masks, dynamic
quads and separate celestial mesh passes are excluded.

Captures request a [forced cascade refresh](src/renderer.rs) when directional
shadows are enabled, including [every rendered recipe sample](src/renderer/capture/advanced.rs).
Their frozen `observation.scene.passes.shadow_cascades` counters describe that
capture submission. Measure map reuse with `statistics()` from successive ordinary
submissions under the configured [refresh policy](../render-shadow/src/refresh.rs);
its default intervals request a refresh every frame. Zero caster draws alone do
not establish that receiver sampling is disabled.

`scene.effects.shadows` reports installation of the directional shadow feature
and its mesh and terrain receiver bindings. Cached cascades remain installed
and bound even when `scene.passes.shadow_cascades` reports no redraws.
`scene.effects.ssao` reports installation of screen-space AO resources, whether
AO has nonzero intensity, whether its depth/normal prepass ran, and which
receiver pipelines sample it. Reflection-only neutral AO resources are installed
but disabled. Receiver bindings come from the encoded receiver paths, independent
of visibility or pixel coverage; absent terrain is unbound. The resident
composition adapter reports its own unshadowed bindings. Raw `SceneGpu` draws
publish none of these observations, preserving the previous submitted snapshot.

`scene.terrain_pages` reports requested selected leaves, exact residents used by
the draw table, and pending leaves. Ancestor fallback pages do not count as exact
residency. Unpaged terrain reports zero page counts. The counts remain tied to
the submitted frame even while subsequent page uploads settle.

`scene.terrain_geometry` is absent before the first owning submission and when
there is neither streaming terrain nor a nonstreaming terrain draw. `Static`
identifies one nonstreaming resident mesh. `Streaming` reports desired leaves,
resident coverage at that detail or finer (`drawn_at_detail`), coarser resident
ancestors (`drawn_coarse`), total residents and unresolved desired leaves.
Those coverage counters precede view culling; `drawn.count` counts submissions
and can be zero while selected and resident leaves remain nonzero. The selector
owns both split-error and hysteretic merge decisions, independently of replacement
admission budgets. All leaves cover
the grid, including offscreen coarse coverage. Finest-stride leaves satisfy the
policy even if their projected error exceeds the threshold.

Replacement builds and uploads synchronously within each frame's budgets. There
is no worker queue. `unresolved_leaves` counts selected leaves not yet built and
uploaded at their selected detail, including splits and merges blocked by resident,
retired-allocation or upload limits. Fine leaves retained inside the hysteresis
band are selected and complete; fine coverage awaiting a selected merge is
incomplete. Submitted uploads ordered before draws are resident for that frame;
this does not assert GPU completion. Retired allocations are excluded.
`drawn_coarse` counts resident ancestors before culling, not covered descendants.
`complete` requires every selected leaf at its selected detail and no unresolved
work. Budget-limited coverage remains incomplete even when it stops changing.

`drawn` contains the count and a stable FNV-1a-128 fingerprint of sorted submitted
sample windows after view-frustum culling, encoded as little-endian u32 minimum
x/y, maximum x/y and stride. These are the engine's rectangular quadtree
identities. The fixed-size fingerprint
avoids truncating large selections and keeps snapshots bounded. Equal fingerprints
and counts support frame-selection comparison, with the usual noncryptographic
hash collision limitation; they do not identify terrain content or a camera.

Both completed capture outcomes retain their source `frame` and an `observation`
with its accepted `generation` and full `scene: SceneStatistics`, including pass
draws (including camera object draws), decals, resource bytes, terrain pages and installed
effects and terrain geometry. Page and geometry readiness remain distinct fields
in `observation.scene`.
The snapshot is frozen at source submission, before resource-upload statistics
are consumed by ordinary presentation, and never reconstructed from the latest
presentation when GPU readback completes. For an accumulated recipe, the outcome's
`frame`, scene statistics, readiness and history reset describe the first sample
after warmup. Recipe products use owned boxed storage. Cancellation carries no
frame observation. Timing retains its typed disabled, pending, unavailable or
complete status; unavailable durations are never represented as zero.

Use `observation.final_sample` (`RetainedCaptureSample`) to find the last sample
that contributed to the image. Its `frame` can differ from the outcome's `frame`.
Its `ordinal` starts at zero and excludes warmup frames. For example, a two-sample
recipe reports ordinal 1 even if the renderer submitted other work between samples.
An ordinary capture reports ordinal 0.

To match the image to a depth-prefix draw, compare `final_sample.scene_submission`
with the draw's submission serial and `final_sample.renderer_generation` with the
renderer configuration that recorded it. The observation's `generation` identifies
the accepted scene update. In a split depth-fitted capture, `scene_submission`
identifies the depth prefix and `submission` identifies the image readback.
Neither identifies draws recorded only in the intervening lighting pass.
The two serials match when one transaction draws the scene and reads the image.
Compare serials only within one submission authority, even on a shared GPU queue.

## Moving-frame CPU measurement

The `moving_frame_cpu` example renders a synthetic outdoor scene (terrain, 3000 props over
41 materials, a shadowed sun with three camera-split cascades and the HDR bloom and FXAA
chain) through a windowless retained host while the camera walks a circle and moves every
frame. It reports the median, 90th percentile, minimum and maximum of the time inside host
calls for each frame, from the driver's camera update to submit, and of the timed thread's
on-CPU time. The wait for the GPU happens between frames, outside both figures. Shadow view
selection runs on short-lived worker threads, whose CPU time is in neither figure. Build it in
release mode, because debug assertions add work that a release build does not do. On Linux
without a GPU, select lavapipe; its GPU time means nothing, and the CPU figures stay valid:

```text
VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json WGPU_BACKEND=vulkan \
  cargo run --locked --release -p worldrunner-scene-viewer --example moving_frame_cpu -- \
  --frames 300 --warmup 60 --objects 3000 --in-flight 1 --size 1280x720
```

`--in-flight 1`, the default, admits a frame only
after the previous one has finished, so the software rasterizer does not compete with the timed
thread. The example uses no game assets.

`--clutter N` adds N pieces of clutter to the scene, spread over eight large instance batches.
With `--edits E` the driver also edits E of them every frame, rounded up to a multiple of three,
as a game that streams clutter around the camera does: a third are removed, a third are added
near the camera and a third are recycled to a new spot near it. The edits go through one
`RetainedUpdate::Objects` in the driver's update, so the timed span includes publishing them to
the host's tables, the pick snapshot and the renderer's instance batches:

```text
cargo run --locked --release -p worldrunner-scene-viewer --example moving_frame_cpu -- \
  --frames 300 --warmup 100 --clutter 20000 --edits 300
```

## GPU pass timing

Set `gpu_timing: true` to request GPU timestamps. The default is `false`, which
requests no timestamp features, allocates no query sets or readback buffers, and
leaves rendering commands and pixels unchanged. The host uses the existing
`PassTimer` and the stock compositor's pass-level timestamp writes. Only
`TIMESTAMP_QUERY` is required; inside-encoder and inside-pass writes are not used.

`RetainedHost::gpu_timing()` and `RetainedEventHost::gpu_timing()` report the
status: `Disabled`, `Enabled`, or `MissingFeatures(features)`. Startup continues when
timing is unavailable so an optional observation cannot prevent a game from rendering;
missing features deliver no frames, with no zero-valued measurements substituted.

`RetainedHost::take_gpu_timings()` and `RetainedEventHost::take_gpu_timings()` return
every frame whose timestamps completed since the previous call, oldest first, as
`FrameGpuTiming::Complete(FrameTiming)` or, when a backend that advertises timestamps
returns all-zero or reversed counters, `FrameGpuTiming::InvalidTimestampPair { frame_id, pass_id }`.
The viewer collects completed frames while polling the event loop and before each frame,
and several can complete between two presented frames on a GPU-bound host; the host keeps
all of them until the driver takes them, so a driver that takes once per presented frame
receives every timed frame. Untaken frames are bounded by `MAX_UNTAKEN_GPU_TIMINGS`
(oldest discarded first). A map or callback failure returns `ViewerError::Timing`
instead of hiding the error.

Each delivered frame identifies its source `frame_id`, the `frame` of that frame's
statistics and `Presented` event, independent of the latest submission statistics. Capture recipe timings identify each rendered subframe; later
subframes have distinct IDs, while the capture result retains its initial source ID.
Each pass retains its existing `PassId`: geometry uses `PassSlot` (shadows,
metadata/prepass, AO, opaque, SSR and water), output stages use `StageId`, and
multisample resolve uses `Resolve`. Only executed passes appear. Output retains its
authored post stage names.
Depth fitting adds `sdsm receiver initialize` and `sdsm receiver reduce` stages at
level zero to the same geometry/output sample, including same-frame captures.
Durations are nanoseconds using the queue timestamp period. All-zero or reversed
pairs yield `None`; wgpu does not expose the counter modulus. Equal nonzero counters
yield zero nanoseconds because a pass can be shorter than timer resolution. The host delivers a frame
with an invalid pair as `InvalidTimestampPair` instead of presenting it as a completed measurement.

The ring holds seven unread frames (twice the most frames in flight, plus one), so a
GPU-bound host with three frames in flight times every frame; at most 1024 pass pairs
per frame. When full,
a new measurement is dropped while rendering continues. Mapping is asynchronous;
normal nonblocking device polls deliver completions. Reading retains only the
newest completed sample and never waits or consumes it. Resize and settings
changes preserve the timing ring and its unread samples. The device
census already counts the ring, so replacement checks need no extra space for it. Both old and
new render targets count until the old generation retires.

## Scene antialiasing

Retained HDR hosts take their post resolve from `SceneEffects::anti_alias()`.
Set `SceneEffectsParts::anti_alias` to
`SceneAntiAlias::smaa(SceneSmaaPreset::Ultra)` for SMAA 1x with luma edges;
`SceneAntiAlias::Smaa(SceneSmaaSettings { .. })` also supports color edges and
custom quantities. No `FrameProfile` override is needed. Scene construction
validates the integer controls before GPU preparation, and SMAA selects no
projection jitter. The timing sample includes `smaa_edges`, `smaa_weights` and
`smaa_blend` as separate stage identities. See the
[scene resolve contract](../render-scene/README.md#scene-authored-smaa).

## Native-resolution sharpening

Use `FrameProfile::HdrNativeRcas { samples, tone_map, rcas }` for interactive
HDR frames. A retained HDR capture can override it with
`RetainedCaptureRecipe::with_native_rcas(NativeRcasSettings { stops, domain })`;
stops must be finite in `0..=2`. The override applies only to that recipe,
and ordinary frames restore the profile setting. The default is off.
See [the post contract](../render-post/README.md#native-resolution-rcas) for
domain transfer, reciprocal and quantization behavior.

## A device another user shares

`ViewerStart::new` makes the event loop before the window. `ViewerStart::gpu` gives its `SharedGpu`. `SharedGpu::adapter` chooses the adapter once, without a surface and without a device, so a caller can size its requirements to what the adapter offers. `SharedGpu::device(options, requirements)` then makes the one device, for the viewer's needs combined with the caller's, and returns it with its `SubmissionAuthority`; a later call returns the same device. `RetainedHost::run(start, driver)` runs the window on that device and checks that the adapter can present to the window. A start that made no device leaves the viewer to make its own.

`RetainedHost::offer_program_entries(operations)` offers a format-neutral
`render_program::offscreen::PendingOffscreen` built on the shared device. The
viewer admits it once and encodes the admitted packet on the frame recording
before the scene passes. An ordinary frame, accumulated capture sample, or
capture warmup can take the packet. A frame refused for memory leaves it for the next frame.

Call `OffscreenReceipt::outcome()` to check the offer without waiting. It stays
`Pending` across preflight deferrals and refusals, becomes `Replaced` if a newer
offer supersedes untaken work, or becomes `Cancelled` if the work is abandoned.
A settings budget refusal abandons the pending packet and leaves the slot open for another offer.
A capacity refusal after the viewer takes the packet puts it back in the slot,
leaves the receipt pending, and clears any scene-side copy. A non-capacity failure
settles it as `Refused(reason)` and returns the original viewer error. A successful
submit settles the receipt as `Enqueued(ticket)` with the exact
`CompletionTicket` for the submission containing that packet. A later capture
or presentation error cannot revoke it. Keep the receipt paired with the same
offer's staging image. Enqueue confirms submission; wait for or check that
ticket's completion before mapping the paired image.

`RetainedHost::show_game_screen` offers a single-sample `Rgba8UnormSrgb` texture
on the shared device. Export that same texture as `GAME_SCREEN` from the operations
that write it. An export of another texture under that name does not write the
offered screen: the frame drops the export, runs the operations and leaves the
offered screen as it was; the same holds while no screen is offered. The
viewer samples it in the same frame and draws the UI over it. With no current
writer, the viewer uses the last submitted contents of that allocation. A host
that filled the texture in an earlier submission can declare that when it calls
`GameScreen::new`. An unwritten or withdrawn screen selects the stock scene.

The host-written flag declares contents. A Play flush also supplies the checked
writer of those contents. For a viewer frame, the viewer checks the admitted
`GAME_SCREEN` export against the offered texture and records its writer only
when the frame is submitted. Replacing or refusing pending work leaves the
previously submitted writer intact.

The writer records the allocation, subresource version, operation and its index
in the admitted packet. Those values can repeat. The viewer distinguishes host
and viewer writes and orders them by submission serial on their shared
authority, independently of managed update numbers. Reoffering an older flush
cannot displace a newer viewer write. A frame that only samples the screen
keeps the last writer. Changing or withdrawing the allocation discards its
pending and submitted writers. A serial establishes submission order only;
GPU completion and display require separate evidence.

Accumulated capture samples (supersampling, temporal samples, jitter or native
RCAS) offer the screen and carry the queued operations like an ordinary frame.
The first admitted warm-up or sample runs the operations once. Later samples
show the submitted screen contents. When the requested view needs a terrain page
or geometry upload, the screen frame records it in the same submission. A warm-up
records no capture sample. A frame that shows the screen can supply its display
colour and, when configured, linear HDR. Depth, normals, ambient occlusion, SSR
confidence and the specular plane require the stock scene. Albedo, sun visibility,
and diffuse and specular lighting terms also require the stock scene, even when
requested on their own. A capture request containing any of these outputs returns
`ViewerError::UnsupportedScene("capture of frame attachments while the game screen replaces the stock scene")`
before the frame submits or takes the queued operations, while a screen with
contents is offered or the queued operations export the offered screen. The
submission serial, the request and the queued operations stay as they were.

Offscreen work cannot accompany shadow depth fitting. The viewer rejects it
whenever shadow depth fitting is configured, including interactive
`QuantizedPerBound` fitting, and returns
`ViewerError::UnsupportedScene("player offscreen work with same-frame depth fitting")`
before the fitted path renders or submits work. This refusal leaves the submission
serial unchanged. Plain frames and shadowed frames without depth fitting accept
offscreen work through the frame's recording.

The check uses the published generation after ready retained updates have been
applied, respecting capture holds and readiness dependencies. A refusal preserves
the pending offscreen operations. A later ready settings update that disables
fitting lets a compatible frame consume those operations without readmission.
If preparing an update submits GPU work, the call returns pending without taking
the operations; a later call checks compatibility before rendering.

`SharedGpu` is the same instance, adapter and device without a window: `SharedGpu::headless` makes one, and `RetainedHost::windowless(driver, Some(gpu))` runs a windowless session on its device, refusing a scene feature the device lacks as a window does. `WindowlessRetained::is_closed` says when the session has ended, because the driver asked to exit or `shutdown` ran, so a loop that calls `frame` and `poll` knows when to stop.

A windowless `frame()` returns `Ok(true)` once for each ordinary frame that has
finished drawing, including frames completed by `poll()` since the previous call.
It returns `Ok(false)` when admission has no room, when the frame it sent is still
being drawn and no earlier draw is left to report, or when the submitted work is a
capture-only subframe. With no capture outstanding, a call does not wait for the
render thread. While any capture is outstanding, `frame()` waits for its submitted
frame so that the draw event is delivered before the next update. While a capture
still waits for the frame that takes it, `frame()` returns `Ok(false)` and later
calls report the draws finished before it. A caller with a stall timeout should
count `Presented` and `RenderedOffscreen` events as progress, because they arrive
for every drawn frame during that wait. For an accumulated recipe sample, read
`submitted_recipe_sample()` immediately after
`frame()`; that call returns false and the accessor gives the sample's logical
frame number. Ordinary frames, blocked requests and page warmup return `None`.
Polling for readback does not clear the accessor; the next `frame()` replaces it.

## World-space procedural triangles

- A retained driver calls `RetainedHost::set_world_procedural_frame` with the complete list from its current simulation state. The next admitted scene frame uses this list. Publish an empty list when there are no live meshes.
  The latest list survives skipped presentations and is cleared by scene replacement. Draws go through the scene compositor and appear in scene captures. A replacement game screen does not draw stock world geometry.
