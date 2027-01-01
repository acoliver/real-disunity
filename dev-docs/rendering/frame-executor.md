# Retained frame executor

Every frame the stock renderer draws goes through one executor and one submission. This page describes how a host encodes frames, overlaps them, registers its own features and reads GPU pass timings.

## Local-light measurements

`worldrunner_render_scene::draw::LocalLightFrameStatistics::from_lights` reports submitted, active and dropped records, packed bytes, caller-supplied uploaded bytes and remaining capacity relative to active records. Drop reasons can overlap. `packed_bytes` is the size of the representation, even if the frame did not upload it. A composed frame reports the bytes uploaded to its slot. A raw draw reports the drawn slot’s committed light metadata and zero uploaded bytes.

Call `SceneGpu::begin_local_light_diagnostics` before preparing the frame, passing the device, its adapter and a recording encoder from the submission authority. Keep the returned token and pass it to `finish_local_light_diagnostics` on the same encoder after geometry, before submission. For a `ShadowedScene`, use `scene_mut()` at either end. To abandon an open capture, drop its token or call `cancel_local_light_diagnostics` with the token and encoder. Dropping the recording also disarms the capture for subsequent frames. If a finished recording is discarded, `try_read` returns `LocalLightDiagnosticsError::Discarded` once, then `Ok(None)`. Each capture has its own histogram and readback buffer, so the next frame can be encoded before the earlier report is read.

To include opaque and alpha durations, request `TimingMode::Optional` when creating the device, call `FrameRenderer::configure_timing` with the same mode, and begin timing with the capture's frame ID. Full output composition finishes timing; a geometry-only host calls `finish_timing` itself. After submission, drive the device as usual and pass the matching `FrameTiming` from `take_timings` to the capture's `try_read`. Pass `None` when timings are unavailable or unwanted. The report includes CPU statistics, candidate and survivor histograms, and the optional `Geometry(Opaque)` and `Geometry(TransparentAlpha)` durations. These are durations of whole passes, including the counters' overhead, and can overlap on tile GPUs.

The histograms count fragment shading invocations that reach the local-light function in forward opaque mesh, cards (including relief and cutout), terrain and blended mesh passes. Ordinary unlit frames count in bin 0 for that geometry. Helper lanes do not count. Under forward MSAA the unit is a shading invocation, not a sample. The storage writes can change early-depth rejection, so overdraw and work before a later discard can contribute. The Celestial pass, opaque term replays, prepasses, shadow casters, sky and dedicated unlit draws are excluded. Each histogram has bins 0 through 256. If a bin overflows, the report clamps it to `u32::MAX` and marks the histogram as saturated instead of reporting percentiles. Nonempty unsaturated histograms report exact nearest-rank median, p95 and max. Without an active capture the renderer uses the stock shaders and bindings and allocates no diagnostic buffers or bind groups.

A game that draws through the scene viewer cannot reach `SceneGpu` or the encoder. It calls `RetainedHost::request_local_light_diagnostics(n)` instead, and `pending_local_light_diagnostics()` reports how many requested frames remain. Each of the next `n` admitted frames, presented or drawn offscreen, spends one request and yields exactly one outcome from `take_local_light_diagnostics()` under the frame id that `take_gpu_timings()` uses. `Complete` holds the report; its `opaque_ns` and `alpha_ns` are `None`, so pair it with `take_gpu_timings()` by frame id for durations. `Unavailable` carries the capture error: a device without writable fragment storage, a discarded submission or a failed readback. `Unmeasured` names a frame with no stock scene passes: `DepthFitted` when the scene uses depth fitting, whose stock scene the fitted shadow path draws, and `GameScreen` when a game screen replaced the stock scene. Capture recipe samples are not measured and spend nothing. Outcomes that need no readback can arrive before earlier frames' reports, so order by frame id when it matters. A request of zero cancels frames not yet drawn. Without a request the viewer arms nothing.

## Layouts

Use `geometry::VERTEX_STRIDE` and the engine packing helpers rather than hand-written layouts.
`geometry::INSTANCE_STRIDE` describes the 80-byte standalone transform and tint record returned by `geometry::pack_instance`.
Stock scene draws use a [96-byte instance record](scene-materials.md#rendering-support).
Scene coordinates are Z-up metres on the GPU, converted from integer millimetres at the CPU boundary.

Shadow `extent_millimeters` values are light-space coverage-box extents. Camera far-split cascades are a separate policy, constructed with `SceneShadowCascades::camera_splits(distances_millimeters, blend_band_micro)`. Distances must increase, exceed the camera near plane and not exceed its far plane.

## One executor and one submission

`render-post::PostChain` owns geometry pass opening and post-stage execution. `render-scene::compositor::FrameRenderer` installs the stock scene, shadow, snapshot and effect features on that executor. The convenience APIs `OffscreenTarget::render`, `capture_scene` and `capture_scene_shadowed` use the same executor; there is no separate offscreen drawing loop. They draw the scene in `OffscreenTarget::SCENE_FORMAT` (`Rgba16Float`) into an HDR `FrameRenderer`'s own scene targets, and its tone stage (`ToneMap::Clamp`, with the frame's exposure as the only grading setting and no post effect) encodes the image into the `OffscreenTarget::COLOR_FORMAT` colour target that is read back. `OffscreenTarget::render` requires pipelines built for `SCENE_FORMAT` and fails with `OffscreenError::SceneFormat` otherwise. `CopyOutput` is the stage factory for the no-look output profile.

For a custom host, `FrameEncoding::encode_scene` appends a resident scene's stock frame without submitting, staging the frame upload and camera-aware effects; `ShadowedScene::encode_with` does the same with shadow composition. Finish with `FrameRenderer::encode_output` and append capture copies to that same encoder. Submit once, then present an acquired surface image immediately. Explicit capture reads wait only for the supplied submission.

For overlapping frames reserve a `FrameAdmission` slot, select it on the scene and renderer, encode, and submit in preparation order through the same admission authority. Reuse a slot only after completion. Successful feature uploads are committed, so successful encoders must be submitted rather than abandoned. Resize builds replacement resources before publishing them; zero-size surfaces suspend acquisition instead of allocating empty targets.

For drawable readback, record the copy from the acquired surface texture after
final output in the same submission that will present it. Frame admission and
`RetainedEvent::Presented` can precede the queue handoff. The submission lane
reports a successful outcome after it submits the commands and calls present
with that texture. Deliver drawable pixels only after that outcome and a
successful buffer map. For RGBA8 output, require a copyable RGBA8 or BGRA8
surface texture. Remove row padding and reorder BGRA channels without changing
the surface transfer function. Offscreen frames have no native drawable
handoff, and a successful handoff does not establish scanout.

For example, this host fragment encodes two admitted frames without waiting for either submission. `context`, `scene`, `pipelines`, `renderer`, `target` and the two `FrameUniform` values are initialized through their public constructors before this fragment. It draws directly into the supplied target attachments, so no separate post-output pass is needed. The target uses independent per-slot readbacks. All queue work for this host must use the same authority; standalone capture conveniences must not submit concurrently outside it.

```rust
use worldrunner::scene::gpu::{compositor, wgpu};
use worldrunner_render_gpu::flight::FrameAdmission;

let flight = FrameAdmission::new(2)?;
let mut tickets = Vec::new();
for frame in frames {
    let admission = flight.try_acquire()?;
    let slot = admission.slot();
    scene.select_frame_slot(slot);
    renderer.select_frame_slot(slot);
    let mut encoder = context.device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    renderer.encoding().encode_scene(
        context.device(), &mut encoder,
        worldrunner_render_scene::compositor::PrefixScene { gpu: &mut scene, pipelines: &pipelines },
        worldrunner_render_scene::compositor::ColorDepth {
            color: &target.color_attachment(),
            depth: &target.depth_attachment(),
        },
        frame,
    )?;
    target.encode_readback_slot(slot, &mut encoder)?;
    tickets.push((slot, flight.submit(
        admission, context.submission(), [encoder.finish()], || {},
    )));
    context.device().poll(wgpu::PollType::Poll)?;
}
for (slot, ticket) in tickets {
    let image = target.read_encoded_slot(&context, slot, ticket.submission()?)?;
    consume(image);
}
flight.retire();
```

`FrameAdmission` is exported by `worldrunner-render-gpu::flight` (add that direct public dependency for this host API). In an interactive loop, handle `AdmissionError::WouldBlock` by returning to event handling/polling, rather than waiting for the whole queue. The capture reads above are explicit submission-scoped waits for a capture host. For HDR/effect capture, use `FrameRenderer::hdr` with camera-aware `FrameEncoding::encode_scene` or `ShadowedScene::encode_with`, and keep exposure at the HDR profile's required value. The convenience captures composite into an `Rgba16Float` intermediate and apply fixed exposure and `ToneMap::Clamp` before writing sRGB output. They do not enable the optional HDR effects.

A configured renderer writes unexposed `Rgba16Float` radiance and applies exposure and tone mapping once in post before the final output transfer. It supports 1x or 4x forward samples; the optional screen-space metadata prepass is single-sample. Ordinary cross-feature transparent sorting and temporal AA remain unsupported and return typed errors.

## External features
## Retained frame-coherent picking

`RetainedHost::pick` and `RetainedEventHost::pick` query the last presented
camera, viewport and object/resource generation. Publication to renderer residency
can happen before a frame is submitted, so it must not advance the displayed
`Arc` snapshot. Successful ordinary presentation submissions freeze it before
`Presented`; accepted edits and asynchronous preparation cannot mutate it.
Windowless accumulated captures freeze their unjittered source view at completion.
Desktop capture-only work does not replace the displayed snapshot. Results carry
the displayed generation and use top-left physical pixels through
`ResolvedView::screen_ray`. This CPU geometry query does not imply GPU completion
or pixel-exact shader coverage. The [host contract](../../crates/scene-viewer/README.md#picking-the-presented-scene)
documents coverage, filtering, lifetimes and resource sharing.

## Retained host CPU work

`RetainedHost::work_queue::<R>(workers, capacity)` creates a caller-sized worker
pool for application CPU work. Both bounds must be positive. Host and queue
handles stay on the event thread; only job inputs and results cross threads.
The queue accepts `FnOnce(&CancelToken) -> R + Send + 'static` jobs and returns a typed
`WorkTicket<R>` or `WorkSubmitError::{Full, Closed}`. Submission never waits for
space or job execution. At most `capacity` jobs wait for the fixed workers, and
at most `workers + capacity` uncancelled tickets exist, including completed
results. Drain results to release that admission budget. These workers use only
standard-library synchronization and are separate from renderer preparation.

Workers wake the desktop event loop through its proxy. The driver receives
`RetainedEvent::WorkReady` on the event thread, including while occluded,
suspended or zero-sized, and drains its queues with `try_recv`. Windowless
retained sessions use the same dispatch on the calling thread at the next
`frame` or `poll`, before updates, presentation or capture notifications.
`poll` delivers completed CPU work without requesting a frame, including at
zero size. No notification is delivered between windowless calls. A notification
can cover several completions; cancelled or replaced results are discarded,
and no event is sent if no queue has a ready result. Exit requests and shutdown
suppress further work notifications. Store application changes in the driver
and apply scene edits in the next `update`.
The public types are also available through `worldrunner::scene::viewer` with
the facade's `scene-viewer` feature. CPU queues can also be polled directly
without starting a window or GPU.

Cancellation is cooperative: jobs must poll `CancelToken::is_cancelled` and
finish promptly, including during their own waits. `cancel` invalidates a
queue-scoped generation and removes completed work; running results for that
generation are discarded. Cancelled queued jobs occupy their bounded channel
slots until a worker dequeues and skips them. `replace` cancels first and then
submits; if submission fails, the old generation stays cancelled. Old or foreign tickets
cannot cancel a newer job. Panics unwind at the job boundary and produce
`WorkFailure::Panicked` for that ticket; the worker continues serving jobs.
Aborting panics cannot be caught.

Queue drop, host drop and session shutdown cancel outstanding jobs, discard
queued jobs and results, and join workers. Session shutdown finishes this before
notifying the driver of `RetainedEvent::Shutdown`. A queue retained by the driver
then returns `Closed` from submission and no further results. A job that ignores
cancellation delays shutdown; the host does not forcibly terminate threads.


Consumers needing texture generations, subresource access declarations, MRT or a different authored pass order can use the [shared resource and raster contracts](resource-contracts.md). Stock geometry uses the same raster executor and retains its existing outputs and timing identities.

Run the headless public example:

```sh
cargo run -p worldrunner --features scene --example frame-feature
```

`crates/worldrunner/examples/frame-feature.rs` depends only on public facade APIs. It registers a custom `FrameFeature`, draws into `opaque`, declares immutable opaque colour/depth snapshot reads, and samples the colour snapshot in a later pass. Its integration test runs the same example headlessly and checks output and snapshot bytes. The facade exposes the feature contracts through `worldrunner::scene::post`.

Player shader programs join the frame without registering a feature. `SceneGpu::admit_programs` carries draws that `worldrunner-render-program` admitted for the frame, and the scene's own feature records them in the stock opaque pass after its geometry, so they share the pass's attachments and the frame's one submission. The slice covers one single-sample color attachment with `Depth32Float`; scenes with temporal reconstruction, screen-space passes or multisampling refuse them by name. See the [scene README](../../crates/render-scene/README.md#player-program-draws).

The geometry passes of a frame run in the order the host lists them. `PostChain::encode_geometry` validates and encodes `FramePlan::entries` front to back and never sorts it, so a pass may sample only what an earlier entry in the list stored, whatever its `PassSlot`. A pass is identified by its entry, a `PassSlot` role plus an occurrence number (`PassEntry::new(slot)` is occurrence 0, `PassEntry::nth(slot, n)` the later appearances), so one role may appear more than once. A game pass is `PassSlot::Game(GamePassId)`: its feature name, pass name and index identify it, and its occurrence is always 0. `PassDeclaration::game` declares how it is ordered (see "Game passes in the pass list" in `crates/render-post/README.md`). `PassDeclaration::occurrence` and `FeaturePass::occurrence` default to 0; a feature draws in the entry its `FeaturePass` names and in no other entry of the same role. Timing, encoder labels and captures name the entry, `PassId::Geometry(entry)`: the role's own name for occurrence 0 (`Geometry(Opaque)`) and `Geometry(Opaque#1)` for the next appearance. `DrawContext` carries the role (`slot`) and the `entry`, so one feature declared in two entries of a role can tell them apart. `FrameError::AttachmentContract` names the entry. A repeated entry is `FrameError::DuplicatePass`, and a feature naming an entry the list does not contain is `FrameError::MissingPass`. The stock forward frame states its order in one place, `compositor::forward_order`, applied to the passes its features contribute.

`compositor::stock_plan` builds the stock frame's whole list in one place: the scene or shadowed scene authors the base passes (Opaque, the shadow casters of the cascades being refreshed, velocity, celestial), then the screen-space passes, reflections, retained features and snapshots add theirs, and the builder applies the forward order once. The depth prefix of a depth-fitted frame is planned there too. The result is split. The logical schedule (entries, occurrences, the attachment resources they name, and the declared effects) is a function of the renderer's settings, the extents and formats it allocated and what the caller authored, so `FrameRenderer` caches it under those and rebuilds it only when one changes; `StockPlanStatistics::rebuilds` counts the rebuilds. The binding table is the checked views those attachments select. Within one renderer generation, each schedule keeps a bounded set of tables keyed by the textures the frame binds. Another frame slot or a replaced allocation selects a different table (`StockPlanStatistics::binding`). Reconfiguration carries forward the logical schedules and counters, so matching schedules do not rebuild. The old tables and their texture references stay with the generation charged for those allocations; the replacement resolves new tables for its own textures. A frame whose renderer has features the host registered is planned every time, because a registered feature's plan is host code that may depend on anything.

`FrameRenderer::encode_frozen` encodes a complete `FramePlan` exactly as given: the entries in the order listed, the views and the requested effects. Nothing adds, removes or sorts an entry, and the stock helpers (screen-space effects, reflections, snapshots, retained-feature planning, the forward order) do not run; they belong to the stock builder. `encode_frame` is that builder, `stock_plan::plan_frame`, followed by the same encoding step, so a stock frame is a frozen plan the builder authored. The caller of the frozen entry authors every entry, view and declaration, including the snapshot and temporal state the stock frame stages around the plan.

`PostChain::encode_frozen` admits a frozen plan before any feature prepares, with the same resource and attachment checks as `encode_geometry`.
A read without an earlier producer or retained contents is `MissingProducer`, an entry that differs from its feature declaration is `AttachmentContract`, and writing the same target twice in one pass is `AttachmentHazard`.
The usual stock ordering checks still apply: `ContourIds`, `ReflectionTrace` and `ScreenSpaceAfterTransparent` follow every Opaque entry, and the depth-prefix roles and the game's prefix passes follow their required order. After a game pass declared at `FrameState::Final`, no pass outside that state may write the scene colour.
A `ReflectionResolve` writing the stock mesh alpha color target, or an Opaque color target when there is no stock alpha target, also follows every Opaque entry.
A resolve writing a separate diagnostic target follows its resource dependencies.

`PostChain` admits a plan of feature declarations once and keeps it (`chain/admitted.rs`). A later frame whose passes, feature declarations, requested effects and views equal an admitted plan's encodes with that admission's compiled plan instead of checking and compiling it again. Views are equal when they bind the same texture under the same resource and format with the same retained, initialized and prepared declarations; a wgpu texture's shape and usage are fixed when it is made. Anything else, including a different texture, a changed clear value or a dropped retained declaration, is checked in full. A plan with native program work, or one compiled into a capture's registry, is checked every frame. Feature preparation, the geometry prefix a frame completes and each pass's lease and capture-write admission run every frame. The chain keeps 24 plans, drops one that 64 admissions did not repeat, and drops all of them when it replaces its targets.
Violations return `FrameError::StockOrder` naming the two entries.
A pass that samples Opaque's depth or tests it through a read-only attachment must follow the completed depth prefix for that resource or the last Opaque entry that writes it.
In a mixed plan the same rule applies to native reads. Loading a writable depth attachment continues the depth pass and still requires a valid earlier version. The executor checks the allocation and the depth subresource at the operation's position in the authored list.
For example, without a depth prefix, copying the depth between two Opaque writers fails with `FrameError::IncompleteDepth` even if the first writer stored a readable version. The error identifies the `GameProgram` occurrence and the depth resource. A copy from a separate texture, mip or layer can still run there.

The stock builder places offscreen program operations before the feature passes. A caller supplying `FrameEntries::Mixed` to `FrameRenderer::encode_frozen` can place an operation after a `FrameState::Final` pass. It can read back the scene colour that pass wrote. Overwriting that colour returns `FrameError::StockOrder` naming both entries.

Stock mesh alpha identifies the scene colour. Without it, `Opaque#0` identifies the scene colour even when an auxiliary Opaque entry appears first. If a `FrameState::Final` pass writes both colours, a native copy may still write the separate auxiliary texture. A second name for the same allocation, mip and layer still refers to the protected colour.

With the stock mesh alpha pass present, a later stock pass, caller raster or compute pass, or native program operation that both reads reflection radiance and writes the colour target stock alpha drew into returns `FrameError::UnsupportedEffect("late reflection resolve with stock mesh alpha")`.
The caller owns the remaining order, including the placement of depth snapshots and later passes that only read the radiance or only write the alpha target.
The stock builder satisfies these checks by construction.

`FrameEntries::Mixed` orders `AuthoredEntry::Feature` declarations and `AuthoredEntry::Program` operations in one list. Retained player camera and UI atlas work contributes checked draws, clears, uploads, blits and copies as individual `GameProgram` entries. Each entry has a `PassEntry` occurrence for execution and timing; the operation's original `RasterId` identifies its producer for diagnostics. The executor checks program accesses and feature attachments against one resource-version timeline. When the player supplies a screen writer, the game-screen composite reads the texture written by earlier entries in the same frame. A frame with no screen to show can still record authored offscreen work before the stock scene.

During each `Mixed` encode, validation, stock raster compilation and feature preparation share one projection of the feature declarations in their authored order.
A `ProgramThenFeatures` plan borrows a compiled packet's original operations and walks them before the feature declarations, which it borrows as a slice just as `Declared` does.
The stock and game-screen compositors use this borrowed order when supplied with an admitted packet.
Identity validation checks that the final generated `GameProgram` ordinal fits `u32`, then checks the feature suffix in order with a set sized to that suffix.
`Mixed` checks every explicit entry identity in authored order.
`ProgramThenFeatures` indexes upload staging and the texture and buffer accesses derived from each transfer by original packet position.
Only packets with uploads need a staging table. Every operation keeps its original index in the native trace, including those without staging buffers.
Stock compilation checks those accesses again in frame order. For example, a prepared write before the first program entry can make an admitted version stale.
In a `Mixed` schedule an upload may move past another operation or a feature, so the executor finds its staging buffer by the identity of the borrowed operation.
Validated `ProgramEntry` values are kept contiguously in authored program order; each schedule pass stores a compact index for its program entry, preserving interleaving without one allocation per program.
The executor uses the packet's registry, trailing reads and shared upload staging, and the full schedule governs resource versioning, timing slot assignment and recording.

Public scene composition starts with `prepare_stock_scene`. Its `StockSceneFeature` owns the selected pipelines and holds the admitted packet without recording it. The caller takes that packet once with `take_offscreen_operations` and passes it by reference to `FrameRenderer::encode_frame`, which places its program entries before the stock passes on the same encoder. If the caller omits the packet, only the declared stock and caller features run. `encode_scene` performs the handoff itself.

Synchronous flush and standalone delivery use `render-post::encode_program_segment` on the
player's submission authority. Each segment uses the same contract compiler and typed recording
as a mixed frame. `play` partitions the flush at placed dispatches, `ReadPixels` requests and
upload/draw budget boundaries. It builds and submits each part before planning the next, carrying
forward globals. A placed dispatch or pixel copy follows the preceding draws in its part; the
checked compute bindings and copies use the same resource versions as those draws. Pixel mapping
waits on that part's submission. The final buffer copies get a separate submission, and only changed
buffers return to the host. A failed segment gives no CPU results from the flush; earlier successful
submissions remain effective. Headless delivery submits one packet with its in-order taps and waits
on that submission. Idle delivery has no packet to submit.

Only the synchronous flush runs compute dispatches. A window's frame whose pending work holds one
starts that flush before it takes its snapshot, so such a frame waits for the render thread and the
GPU, as a script flush does. A headless frame counts a pending dispatch and does not run it. A
terminal capture with a pending dispatch is refused, since its packet cannot run one.

Screen readiness is published after enqueue for the submitted screen backing.
The retained composite can sample that backing in later frames, including idle frames, without replaying the flush writer.
Resizing requires a write to the replacement backing before the composite can sample it.

`StockDepthPrefix` uses the shared stock prefix author and snapshots its checked attachment views. Its contribution can add feature declarations. Both `Mixed` and `ProgramThenFeatures` entries are refused with `FrameError::UnsupportedEffect("native work in a geometry prefix")`. A suffix can omit completed entries; any completed entry it repeats must preserve its color, additional-color and depth declarations and their backing views. A changed declaration is `AttachmentContract(entry)` and a changed backing is `AttachmentView(resource)`, before caller preparation. Completion from another frame is ignored.

Declare every pass and sampled resource before preparation. Build pipelines through `BuildContext`; use `PrepareContext::resource` for checked snapshot views. Stage uploads during `prepare` and publish resident state only in `commit`. `PrepareContext::completed_in_prefix` takes a `PassEntry` and identifies entries already encoded by a validated geometry prefix belonging to this same frame, including a capture continuation. Features can preserve execution observations for those entries without inheriting a previous submitted frame. The executor opens passes and owns attachments. Features receive no queue and cannot submit or change attachments. Snapshot consumers require the HDR profile. External features must provide matching metadata passes to participate as SSR receivers.

## Retained native window controls

`RetainedHost::focus_window()` and `RetainedEventHost::focus_window()` request
focus immediately through the same session-owned native window as cursor controls.
They work from update and event callbacks, including during presentation pauses.
Each call forwards one request to `winit::window::Window::focus_window`; requests
are neither queued for startup nor coalesced. Before the native window is created,
they return `WindowControlError::NoWindow`. Windowless startup selects
`WindowControlError::Unsupported` before renderer initialization. Cursor controls
continue to return `CursorError::Unavailable` whenever there is no native window,
including windowless sessions. None of these controls silently succeeds without
a native window.

A successful focus request means it was forwarded, not that focus was granted.
The window system can decline it. Actual changes still arrive through ordinary
`RetainedEvent::Input(RetainedInput::Focused(bool))` notifications; the request
never synthesizes focus input or changes held-key/button state. The two host
interfaces and `WindowControlError` are available through
`worldrunner::scene::viewer` with the `scene-viewer` feature.

## Retained host timers

`RetainedHost` and `RetainedEventHost` expose `timer_now`, `timer_at(deadline)`,
`timer_every(interval)` and `cancel_timer(&handle)`. Deadlines use the host's
monotonic `Instant` clock. Scheduling returns a host-scoped `TimerHandle` or
`TimerError`. Each host accepts at most `MAX_HOST_TIMERS` (256) live timers;
excess admission returns `Full { limit }`. Zero repeating intervals and clock
overflow return `ZeroInterval` and `DeadlineOverflow`. Shutdown closes admission
with `Closed`. Foreign and obsolete handles cannot cancel a live timer.

The shared session host-service dispatch snapshots due timers, delivers any
`WorkReady` first, then delivers `RetainedEvent::Timer { handle }` in deadline
order, breaking ties by creation order. It rechecks cancellation before each
delivery. Timers scheduled by a callback wait until the next dispatch, even if
already due. One-shots release capacity before their callback. Repeating timers
deliver at most once per dispatch and rearm from the dispatch's clock sample,
discarding missed intervals after a stall. Cancellation inside a repeating
callback removes its next expiry. Exit and shutdown suppress all timer delivery.

Desktop scheduling combines the earliest timer deadline with the existing
presentation and completion-poll deadlines through `ControlFlow::WaitUntil`.
Timers require no worker threads and still wake during occlusion, suspension
and zero-size presentation pauses. Driver callbacks run on the event thread.

Windowless initialization freezes the session clock before GPU initialization.
`WindowlessRetained::advance_time(elapsed)` advances it explicitly without
callbacks or rendering; the next `frame` or `poll` runs the same host-service
dispatch before updates and capture notifications. Repeated polling does not
advance time. Update ticks use this clock too; shader/capture time remains
independently selected by `RenderClock`. Timers created before initialization
retain their deadlines, and time before the freeze counts toward expiry. The
public timer types also pass through `worldrunner::scene::viewer`.

## Temporal state

`FrameRenderer` owns the previous-frame camera used for temporal antialiasing, beside the
exposure history. `prepare_uniform` reads it; the write is staged on the frame's encoder
by `encode_frame` and applies when the transaction is submitted, so a cancelled or failed
preparation leaves the previous camera and the jitter sequence position unchanged. A reset
(first frame, `reset_temporal_history`, resize, reconfigure, a changed jitter setting) bumps
an epoch, and a publication staged before the reset is ignored. With jitter off the frame
carries no temporal data, nothing is staged and every byte is as before.

## Asynchronous pass timings

Geometry encoder labels use their typed timing identities, such as
`Geometry(DepthNormalPrepass)` and `Geometry(ShadowCasters(2))`; a role's later
appearances append `#occurrence`, as in `Geometry(Opaque#1)`. Resolve uses
`Resolve`. Authored post stages use their declared name and append ` level N`
when the logical level is nonzero, for example `gaussian_downsample level 2`.
The fixed-tone stage uses `tone`. Typed operations use their full debug identity,
including the stage level and occurrence. `PassId` display and
`PassId::encoder_label` select the same spelling for timing reports and encoders.

Variable-length authored stage labels are retained when the post schedule is
built. Stage render and compute descriptors borrow those labels. Direct typed
operation encoding initializes its full operation labels once, on first encode;
compiled stock program entries use their geometry identity instead. Geometry
indices use a bounded stack buffer. This describes the engine's label construction,
not wgpu's backend string ownership and platform conversion. Labels are present
even when timing is disabled. Terrain, decals and impostors share the label of
the geometry pass in which they draw. The command encoder is shared by the frame
rather than created separately for each pass.

Desktop and windowless retained hosts accept `ViewerOptions::gpu_timing`. They
request the adapter's timestamp capability before device creation and hand the
driver every completed frame, oldest first, through `RetainedHost::take_gpu_timings()`,
separately from submission statistics. Unsupported capability is reported by
`RetainedHost::gpu_timing()` as `MissingFeatures` while rendering continues. The [scene host contract](../../crates/scene-viewer/README.md#gpu-pass-timing)
describes the observation states and pass identities. Depth-fitted geometry
begins timing in its owned metadata submission; output composition resolves the
same sample after the remaining passes.

Timing defaults to disabled. Before device creation, call `GpuContext::from_adapter` with a `DeviceRequest` whose `timing` is `TimingMode::Optional` or `Required`. Generic device hosts can instead put `TIMESTAMP_QUERY` in `DeviceRequirements::optional_features` or `required_features`. Required unsupported capability fails device validation. Optional unavailable capability remains usable but `configure_timing` reports `TimingSupport::Unsupported`; it never fabricates zero durations.

For explicit negotiation, request timing as optional when rendering must work without it, or required when the application cannot proceed without measurements:

```rust
use worldrunner_render_gpu::device::{DeviceRequirements, request_device};
use worldrunner::scene::gpu::wgpu;

let optional = DeviceRequirements {
    optional_features: wgpu::Features::TIMESTAMP_QUERY,
    ..Default::default()
};
let (device, queue, negotiated) = request_device(&adapter, &optional).await?;
println!("missing optional features: {:?}", negotiated.unavailable_optional);
// Alternatively, for a separate device request with a hard requirement:
let required = DeviceRequirements {
    required_features: wgpu::Features::TIMESTAMP_QUERY,
    ..Default::default()
};
// request_device(&adapter, &required).await? fails before device creation
// when the adapter lacks the required capability.
```

Configure the retained renderer with the device, queue and timing mode. Call `begin_timing(frame_id)` before geometry. `encode_output` automatically resolves timing after its final output stage; geometry-only hosts call `finish_timing` explicitly. Direct `PostChain` users bracket geometry, `encode_resolve` and post encoding with `begin_timing`/`finish_timing`. If encoding returns an error after beginning timing, call `finish_timing` on that attempted encoder before another begin, then discard the failed encoder and reconfigure timing to replace its unread ring before another begin. Otherwise its unsubmitted readback callback can disconnect. Never submit a failed encoding attempt. Successfully encoded frames must still be submitted in preparation order. The host submits the encoder and drives normal nonblocking device polling. `take_timings` never polls or waits and returns only completed frames in encoding order.

Every executor render and compute pass has a pair of pass-boundary timestamp writes, including each shadow cascade, snapshot, screen effect, MSAA resolve and post stage. These need `TIMESTAMP_QUERY`, not `TIMESTAMP_QUERY_INSIDE_PASSES`; no inside-pass writes are used. Each result carries a frame ID, a typed geometry slot or provider-declared post-stage ID, and `duration_ns` as an `Option<f64>`. An all-zero or reversed query pair has `None`, retains its pass identity, and increments `unavailable_timing_passes`. Equal nonzero counters yield zero nanoseconds because the pass can be shorter than timer resolution. Durations are timestamp differences multiplied by the queue timestamp period. Stage IDs contain a semantic name and logical level, independent of execution position. Providers must declare distinct IDs for timed stages and retain them across resize or reconfiguration. Bloom downsample levels start at 1; upsample levels identify their destination, starting at 0. Copies and buffer clears are not render or compute passes and do not produce pass timings.

An active sample reserves geometry stamps in authored order before recording the schedule, skipping completed prefix entries.
Reservation stays eager through overflow so an early recording refusal leaves the same timing accounting.
An inactive sample or standalone program segment needs no stamp storage or reservation walk.

The ring retains at most seven unread frames (`TIMING_RING_SIZE`, twice `MAX_FRAMES_IN_FLIGHT` plus one: a sampled frame keeps its slot while the frames admitted after it complete and then while its resolve waits behind as many frames on the queue), each with at most 1024 pass pairs. Each slot allocates two 16,384-byte buffers and one 2048-entry query set. When unread or pending slots fill the ring, new timing admissions are declined and `dropped_timing_frames` increases; rendering still encodes and submits. A frame exceeding the pass bound is dropped whole with the same counter. All-zero and reversed query pairs are counted separately as unavailable passes and never produce a numeric duration. The portable API does not expose the hardware counter width, so reversed pairs cannot be unwrapped reliably. Valid pairs require end >= begin, at least one nonzero counter and a duration shorter than one counter cycle; the latter is a host/device operating constraint, not something inferred from the two values. Readbacks use encoder-associated map-on-submit callbacks, so callers need no separate submission hook or wait. Drain results regularly. Reconfiguring timing replaces its ring and discards any old unread results; do so only between frames.

Native recovery tests exercise resize, lost/outdated transitions and zero-size resume. Linux/X11 execution belongs to the lavapipe jobs described in [quality gates](../quality-gates.md#continuous-integration). Timestamp-query tests support both available and unavailable adapters, since software drivers and some Windows devices lack the capability.

With a TAA resolve, `encode_frame` also keeps the 96-byte `TaaUniform` built from the frame's
`TemporalView`, and `encode_output` uploads it for the frame slot before the post stages run, through the
frame's upload staging like the exposure step, the temporal block and the camera term. The
order of the post stages is then: `taa resolve`, `taa history`, `taa depth history`, exposure metering, bloom, tone
mapping, then any other resolve (none, since TAA excludes FXAA, SMAA and CMAA2), CAS and upscale.
The scene must be drawn into `FrameTargets::depth()`; `encode_scene` refuses another depth.
