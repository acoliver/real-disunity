# Native world hierarchy and lifetime

`World` owns object identity, typed components, hierarchy, script reference fields and lifetime state. It has no dependency on serialization or a managed host. Detached snapshots permit callers to iterate while mutating the live world.

Local transforms contain translation, a unit quaternion and scale. World matrices multiply the complete ancestor matrices. This preserves affine composition under rotated nonuniform scale. `ParentSpace::KeepLocal` changes only the parent relation. `KeepWorld` computes a local matrix through the new parent's inverse and accepts it only when a TRS reconstruction matches. Singular parents and local shear return distinct typed errors before mutation. Zero local scale remains valid, including representable keep-world changes. Quaternion world orientation resolves unobservable rotation axes when converting a collapsed transform; the resulting TRS must still reconstruct the requested matrix.

`instantiate` preflights capacity, allocates the entire subtree and its components, then remaps typed fields and establishes parents. Object and component remaps are separate. References outside the cloned subtree retain their identity within the same world. Field writes reject foreign-world object and component references recursively before replacing any fields. Components already queued for removal are excluded. No clone lifecycle readiness is published before reference binding finishes.

Instantiation, reparenting and activation changes return world-local mutation IDs. Lifecycle work lists eligible Awake messages in hierarchy preorder, followed by eligible enable/disable transitions. `lifecycle_work` borrows a pending batch; `take_lifecycle_work` transfers it to the caller and releases its native storage, including empty batches. Consumed IDs remain invalid and are never reused. The caller must consume every returned batch, even when discarding its work. Phase retirement does not discard outstanding batches. Inactive objects wait for activation. Disabled scripts on active objects can awaken without becoming enabled. Native readiness describes eligibility and ordered work, not evidence that managed code has executed. Managed callback invocation, nested dispatch, callback outcomes and Start scheduling belong to the later scheduler integration.

`destroy(object, DestroyWhen::EndOfFrame)` marks the subtree and its components pending, matching Unity's `Destroy` timing. Their scripts stop receiving ordinary callbacks at once, but the handles stay readable, writable and visible in snapshots and searches until the frame's cleanup runs OnDisable and OnDestroy and retires the storage. After that every handle is stale. `DestroyWhen::AfterScaled(delay)` schedules the same end-of-frame retirement once scaled time passes the delay; repeated requests keep the earliest deadline. `tests/pending_destroy.rs` pins this behavior. Native disable/destroy cleanup data is queued once per eligible script. `destroy_component` applies the same policy to a removable component. A required Transform cannot be removed.

`take_cleanup` transfers cleanup work to the caller. `finish_phase` retires queued storage. Script cleanup records retain their identities independently of retired storage. The existing `destroy_object` and `remove_component` convenience operations retire only their requested subtree or component; unrelated deferred entries remain occupied until the phase owner calls `finish_phase`. Exact queued object and component identities coalesce duplicate destruction requests until retirement, then become stale. The C ABI's object destruction uses deferred invalidation, and a successful world step completes storage retirement.

A host can observe object storage retirement through `ObjectRetirements`.
The world increments the stripe for the retired object's slot after removing it.
Component-only retirement leaves object stripes unchanged.
A host that destroys the whole world invalidates all stripes.

`World::presentation_revisions` reports five world-local revision counters in Hierarchy, Activity, Enabled, `RectTransform`, and Transform order.
Object creation, reparenting, layer changes and retirement advance Hierarchy.
Active flag and hierarchy visibility changes advance Activity.
Enabled flag changes and addition or retirement of enableable components advance Enabled.
Rectangle inputs and camera and canvas changes that affect layout advance `RectTransform`.
Local transform changes advance Transform.
An edit transaction publishes its affected categories on commit; rollback leaves every counter unchanged.
A host can attach a process-lifetime `PresentationRevisions` observer, which mirrors changes with atomic release stores and invalidates all categories on attachment.
These counters support invalidation; they do not enumerate changed handles.
Pending removal invalidates managed camera and canvas reads and publishes a Render change for sprite, canvas renderer and canvas group presence before storage retirement.

`track_changes` turns on an opt-in change journal; it is off by default and costs one flag test per mutation while off. `drain_changes` returns the coalesced `WorldChanges` since the previous drain, in object handle order, and starts a new interval. It reports created objects, destroyed objects (when storage retires, which matches when a handle becomes stale), local transform changes, parent changes, name, tag, layer and active changes, and component additions, removals and changes by `ComponentKind`. An object created and destroyed within one interval reports nothing, repeated changes report once, and a destroyed object reports only its destruction. Changes made before `track_changes` are never reported.

`apply_edits` and `step_with_edits` validate a batch, apply it in place and keep an undo log of the components it touched and a copy of the physics state. A failure restores component contents, arena slot identities, physics state and the journal, so no whole-world clone is needed.

## Animation playback

`animation::AnimationClip` stores a duration, frame rate, wrap mode and transform curves. A curve names an object by its slash-separated path below its animator and animates local translation, rotation or scale. Scalar keys use cubic Hermite interpolation, optional weighted Bezier tangents and infinite-tangent steps; sampled rotations normalize their four components. Frame rate is clip metadata and does not quantize playback time.

`World::add_animation_clip` and `World::add_animator_controller` store shared assets. Each `ComponentDesc::Animator` gets independent playback when `set_animator_controller` attaches a controller. Its default state is sampled at time zero on the next frame. `play_animator_state` chooses a state by its short-name or full-path hash and samples the requested normalized time on the next frame. `set_animator_speed` changes the per-instance multiplier; `pause_animator` and `resume_animator` suspend and continue state time without changing that multiplier.

The animation phase runs after `Update` and before `LateUpdate`, using the frame's scaled delta. `Loop` wraps sampled clip time, `PingPong` reverses the sampled time each duration, and `Clamp` holds the first or last pose while state time continues. Transform channels the clip does not author retain their current values. Disabled or inactive animators do not advance or write. `animator_state` reports state time, normalized time, clip duration and loop status. `animator_diagnostics` reports unsupported curves, missing object paths, degenerate rotations and states without clips.

## Spatial queries

`enable_spatial_index(cell_size)` indexes the world positions of live, active, published objects in a uniform grid.
Choose a cell size near the typical query radius, in world units.
Small box and radius queries visit only intersecting grid cells and collect matching handles directly into the returned vector, sorted by ascending handle.
A query also checks objects waiting for placement, so moves and removals are reflected before `refresh_spatial_index`.
When the query bounds span more cells than the grid contains, it scans the occupied cells instead.

## 3D segment queries (`physics3d` feature)

`physics3d` is an opt-in module of segment queries against axis-aligned boxes
for 3D games. It works in metres and has no up axis, gravity or normals, so
callers may use any Cartesian frame consistently for boxes and segments; the
module introduces no frame conversion. `Box3::try_from_min_max(min, max)` takes
f64 corners, refuses non-finite corners (`NonFiniteBox`), `min > max` on any
axis (`InvertedBox`) and corners beyond `±COORDINATE_LIMIT` (2^40 m,
`OutOfRange`), and stores the centre and half extents. A zero-size box is
valid. Callers with f32 data widen it with `as_dvec3`, which is exact. The box
queried is `[c - h, c + h]` from the stored centre and half extents. Where
`min + max` or `max - min` rounds in f64, each end can move by about one ulp of
the larger corner magnitude on that axis, past its corner or short of it. It
equals `[min, max]` when the sums are exact, as for widened ship-scale f32
corners.

`Segment::try_new(start, end)` checks for non-finite endpoints
(`NonFiniteSegment`), endpoints beyond `±COORDINATE_LIMIT` (`OutOfRange`) and a
segment shorter than `MIN_SEGMENT_AXIS` (2^-30 m) on every axis
(`DegenerateSegment`), in that order. It then stores every smaller component of
`end - start`, including subnormals and `-0.0`, as `+0.0`. The end moves by less
than 2^-30 m on that axis, and every value the box test computes stays finite.

`RapierQueries` implements the `QueryService` trait on Rapier (`rapier3d-f64`,
built with only `dim3` and `f64`). `replace_group(group, colliders)` replaces a
`ColliderGroup`'s boxes in the given order and refuses a batch with two equal
ids (`DuplicateId`) without changing any group. `cast_segment(group, segment)`
returns the nearest `SegmentHit { id, fraction }` in that group, refusing a
group never set (`UnknownGroup`); on equal fractions the collider given earlier
wins. Fractions lie in `[0, 1)` and are never `-0.0`: a start inside or on a
box hits at `+0.0`, and a box touched only at the segment's end is not hit. The
search reaches every box whose own ray test reports a hit, at any coordinate
within the limit: each box enters the BVH widened by a fixed 2^-10 m margin,
which covers every rounding difference between the BVH's test and the box's.
The feature's dependency licences are listed in `THIRD-PARTY-LICENSES.md`.

## Short-clip audio

The caller-owned `audio::AudioMixer` holds typed clip and voice identities,
commands, gains, mute and natural-ending notifications. It has no device,
filesystem or clock dependency. The retained host supplies its device or session
clock; this service does not create a second world.

`load_wav` accepts at most 8 MiB of little-endian RIFF/WAVE bytes. Supported
encodings are unsigned PCM8, signed PCM16/24 and IEEE float32, mono or stereo,
at integer rates from 1 through 384000 Hz. RIFF size, chunk bounds and padding,
a unique format and data chunk, format extension length, block alignment, byte
rate and complete nonempty frames are validated before decoding. Unknown chunks
are skipped. Extensible WAV, compression and big-endian RIFX return typed errors.
Nonfinite float samples fail; finite floats outside [-1, 1] are clamped. Mono is
duplicated to stereo. Clip storage is bounded to 64 clips and 64 MiB decoded;
clips remain resident until unloaded or the mixer is dropped. Host file readers should use
`save::ByteFile` with `MAX_WAV_BYTES`, rather than an unbounded read.

`load_pcm(rate, samples)` loads interleaved stereo i16 samples at a rate from
1 through 384000 Hz with no WAV wrapper. PCM clips keep their 16-bit samples
and convert while mixing, so a track of 5,128,708 frames at 22050 Hz is
admitted and counts as 20,514,832 bytes towards the 64 MiB decoded total. The
8 MiB limit applies only to WAV input. Pitch, start frame, voice frame counts,
buses and positional playback behave the same for PCM clips as for WAV clips.
`load_shared_pcm` takes an `Arc` and keeps it, where `load_pcm` copies the samples.

`unload(handle)` returns the clip's decoded byte count and frees its slot for
reuse. A handle to an unloaded clip is refused, including after its slot is
reused. Unloading a clip that still has active voices, suspended or not,
returns `AudioError::ClipInUse` and changes nothing. Loading and unloading a
long track repeatedly is not refused for memory.

`play_together(entries)` starts a list of clips with their options on the same
output frame and returns the voice handles in list order. If any entry is
refused, none of them starts and no voice slot is used.

`render(&mut [[f32; 2]])` performs linear sample-rate conversion with an integer
rational phase accumulator. It interpolates adjacent source frames and holds the
last source sample until the clip duration expires. This is a short-sound
approximation without an anti-alias filter; downsampling can alias frequencies
above the destination Nyquist frequency. The known-tone regression pins exact
upsampled values. Clip duration is rounded up to a whole output frame.
`tests/audio_golden.rs` pins the output bits of ordinary playback, overlap,
clipping, suspension and ducking; any change to the mixer must keep them.

### Pitch and start frame

`PlaybackOptions::pitch` is a `Pitch`: a playback rate multiplier held as a
whole number of 1/65536 steps in 1/16..=16, which `Pitch::from_ratio` rounds to
the nearest step. A voice advances its phase by `clip_rate * steps >> 16` per
output frame, so pitched playback keeps the integer phase and renders the same
bits on every platform. `start_frame` starts playback at that source frame and
must lie before the clip's end. `Pitch::ONE` at frame 0 is ordinary playback.
`Clip::duration(pitch, start_frame)` is the exact playing time of such a voice
as a `TimeSpan`: a voice consumes `step` source frames per second, so it lasts
`(len - start_frame) / step` seconds whatever the output rate. A game can
schedule against its own fixed tick with it and needs no mixer or device:
`TimeSpan::ceil_steps(tick)` gives the whole ticks the sound occupies.
`voice_frames(clip, pitch, start_frame)` is that time at the mixer's current
output rate, rounded up to whole output frames.

`PlaybackOptions::looping` repeats the whole clip until the voice is stopped.
The last sample blends into the first, and the phase carries over, so there is
no gap at the join. `start_frame` applies to the first pass only. A looping
voice never produces an ending, and its clip cannot be unloaded until it stops.

Per-voice and master gains are finite in 0..=16. Voices sum in creation order;
master gain follows the sum, then output hard-clips to [-1, 1]. Mute outputs zero
while advancing voices. There are 32 shared voice/completion slots. Undrained
endings still occupy slots, and excess admission returns `VoiceLimit`. Rendering
uses caller storage and preallocated voice/completion queues. `take_finished`
releases a slot. `stop` removes an active voice without producing an ending.
Handles from another mixer cannot control this one. Output rate can only change
when all voice/completion slots are empty.

### Listener and positional gains

`Listener::new(position, forward, up)` takes a pose in the engine scene frame
(right-handed, Z-up, metres) and keeps the position and the unit right vector
`forward x up`. It refuses (`InvalidListener`) non-finite components, a position
component beyond `MAX_POSITION` (2^24 m), and forward and up that are zero or
within about 0.06 degrees of parallel, so a pitched camera with a fixed world up
is accepted. `Listener::distance` refuses a non-finite or out-of-bound source
position (`InvalidPosition`). `Attenuation::inverse_distance(unit_gain,
unit_size, max_distance, max_gain)` validates its parameters
(`InvalidAttenuation`), and `Attenuation::FLAT` has no distance attenuation.
`Attenuation::gain(distance)` takes a finite nonnegative distance and evaluates
`min(unit_gain / (d / unit_size + 1e-5), max_gain) * max(1 - d / max_distance, 0)`
in that order. `Listener::gains` returns the per-channel gains for a
`Positional` source: the same gain on both channels for `Panning::Centre`, or
constant-power panning by the cosine to the listener's right for
`Panning::ConstantPower`, centred within 1 cm. A positional voice folds stereo to
mono for constant-power panning; `Panning::Centre` preserves the stereo image.
Listener and source changes ramp over `RAMP_FRAMES` (256) rendered, unsuspended
frames. At 48 kHz that is about 5.3 ms; at 384 kHz it is about 0.67 ms. Listener
and position changes take effect on the next frame rendered by the mixer. Through
a device, the frame reaches the speaker after the ring backlog of up to 2,048
frames, about 43 ms at 48 kHz. All of it is explicit `f32` arithmetic in a fixed
order, so the bits are the same on every platform. For a
given distance the gain matches a game's evaluation of the same expression bit
for bit; a game that computes distance in another frame or summation order can
differ in the last bit, and should log these functions instead.

### Fixed-step and headless audio

`audio::headless::TickRenderer` carries the fractional output frame between exact
`TimeSpan` steps. It accepts steps from above zero through one second and renders
in 128-frame blocks. The mixer's output rate must match the renderer. A mismatch
returns `AudioError::RateMismatch` before the mixer, sink, or step remainder changes.
`frames_for_next_step` reports the next block's whole-frame count.

Implement `audio::headless::AudioSink` to receive each rendered block.
`BufferSink::new(rate)` captures stereo frames and `to_wav` writes float32 stereo
RIFF/WAVE, or returns `AudioError::CaptureTooLarge` past the 32-bit RIFF size.
`HashSink` counts frames and hashes the exact little-endian `f32` bits of each
frame, left channel first. Its digest matches BLAKE3 over the WAV data payload
regardless of how callers split frames across `accept` calls. Empty blocks add
no bytes, and the final block has no padding.
These sinks provide deterministic headless output for the mixer inputs covered by
`audio_golden.rs`; `LinearDb` routing remains outside the sample-exact promise.

### Pause reasons and voice eligibility

`pause_mask()` reads this mixer's independent `u32` reason set. New mixers start
at zero. `pause(bits, ExistingVoices::Continue)` ORs bits into it and blocks new
pause-eligible playback without changing existing voices. `ExistingVoices::Suspend`
also suspends every existing eligible voice whenever the resulting mask is
nonzero. Repeated reasons have no nesting count. A zero-bit Suspend call sweeps
when another reason is held; it does nothing with an empty mask. All 32 bits are
available to callers; the engine assigns no reason meanings.

`resume(bits)` clears those bits. Only a nonzero-to-zero transition releases
suspension. Clearing absent or zero bits does not resume voices. Suspension
retains each voice's exact rational source cursor and occupied capacity, emits
silence and cannot cause a natural ending. Final clearance continues that same
cursor without restarting. Gain, bus and mute changes never release suspension.
An unsuspended voice still advances under master or bus mute. Stop remains
destructive and emits no ending.

`PlaybackOptions::new(gain)` is unrouted, pause-eligible, unpitched, starts at
frame 0 and plays once. Use `play_with_options` with `PlaybackOptions { pause_eligible, ..PlaybackOptions::new(gain) }`
to choose eligibility independently of any named bus. `bus` is `Option<String>` and must
name an existing bus when present. Ordinary `play` and `play_on_bus` use this
same admission path with eligibility true. Admission resolves the bus, validates
gain and owner, refuses a pitch whose step would be zero (`InvalidPitch`) and a
start at or past the clip's end (`StartBeyondEnd`), then validates listener and source
position for positional playback, checks capacity, and returns `AudioError::Paused`
for an eligible start under a nonzero mask. Through `AudioService`, capacity, counting
completions the host has not yet delivered, is checked before the mixer validates
anything, so there `VoiceLimit` precedes every other refusal. Refusal allocates no
identity or slot and queues nothing for later playback. Ineligible voices admit and advance normally,
subject to the same validation and capacity limits.

Typed commands expose `PlayWithOptions`, `Pause`, `Resume` and `PauseMask`;
the query returns `AudioReply::PauseMask(u32)`. Clearing voices and accepted
output-rate changes preserve the reason mask, including across retained service
device cleanup. This lifetime policy lets reasons outlive individual voices;
callers must explicitly clear their reasons.

Suspended voices contribute neither Activity nor Peak detector input. Ducking
envelopes still advance on every output frame, including silent frames, so hold
and release continue during suspension. Unsuspended and ineligible voices retain
the ordinary detector behavior. This detector policy and mask lifetime are
generic engine choices; they do not establish another engine's ducking or device
behavior. `tests/audio_pause.rs` uses synthetic PCM to check cursor retention,
admission, mask transitions, capacity, detectors and render-block independence.

### Per-voice pause

`pause_voice(handle)` and `resume_voice(handle)` pause and resume one voice on
its own flag, separate from global suspension. Both return `false` when the
handle is no longer playing, as `stop` and `set_voice_position` do. A paused
voice keeps its cursor, stays in its slot, emits silence, cannot finish, and
still blocks unloading its clip. `set_voices_paused(handles, paused)` applies
the same change to several voices under one call and returns how many handles
were playing and changed state. Global pause and resume never touch the
per-voice flag, and resuming a voice does not start it while a global pause
suspends it. `voice_phases()` lists the live voices with their position, step per
output frame and clip end, in source frames times the output rate. The step is
zero while a voice is paused or suspended.

### Option buses and ducking

`configure_bus(name, BusConfig { gain, muted, tier })` creates or updates a named
bus. Gain is finite in 0..=16; mute advances voices normally. Names contain
1..=128 UTF-8 bytes, are case-sensitive, and remain resident for the mixer lifetime.
There are at most `MAX_AUDIO_BUSES` (64) buses. `play_on_bus(clip, gain, name)`
routes a voice to exactly one existing bus; an unknown name returns
`AudioError::UnknownBus` carrying that name. Updates affect existing voices.
`play(clip, gain)` remains unrouted and bypasses bus gain and ducking. Its sample
arithmetic and voice order are unchanged, even when buses and rules exist.
Routed voices multiply their interpolated, voice-scaled samples by bus gain and
ducking gain before the creation-order sum. Master gain/mute and clipping follow.

Without ducking rules the mixer sums each voice as it samples it. Bus gain and
mute still apply. With rules, the mixer stages one frame of voice samples so a
source can duck a target created earlier in the same mix. Removing the last rule
restores the configured bus gain on the next frame.

`replace_ducking_rules(Vec<DuckingRule>)` validates and replaces the entire set
atomically. Failed validation leaves the running set and envelopes unchanged.
A successful replacement resets envelopes; an empty set disables ducking. There
are at most `MAX_DUCKING_RULES` (64) rules. Each has nonempty named source and
target sets, each bounded to 64 entries. Repeated names are deduplicated.
Unknown names are errors. No bus is implicitly created by a play or rule.

A rule affects each target using only its sources with a strictly higher numeric
`BusConfig::tier`. Equal or lower tiers cannot duck it. Larger numbers have higher
priority; the engine assigns no special meaning to negative tiers. Exclude a bus
from ducking by leaving it out of source and target sets. Multiple applicable
rules choose the smallest current gain, without multiplying reductions.
Each target has its own envelope so different target tiers work in one rule.

`DuckingRule::gain` is the fully ducked linear gain factor in 0..=1, where 0.25
means one quarter of the amplitude. Convert a positive reduction of `d` decibels
with `10^(-d / 20)`. `attack`, `hold` and `release` are `Duration`s, each at most
`MAX_DUCKING_TIME` (3600 seconds). Each converts to `ceil(seconds * output_rate)`
frames using integer nanosecond arithmetic. Zero attack or release is immediate.

The detector and interpolation controls are independent:

- `DuckingDetector::Activity` demands full ducking while any eligible source
  voice exists, including a silent, zero-gain or muted voice.
- `DuckingDetector::Peak` demands the maximum absolute channel sample among
  eligible source voices, after voice gain, bus gain and bus mute, clamped to
  0..=1. It reads before ducking, master gain and clipping, so rules cannot feed
  back into their own detector. This is per-sample peak detection, not RMS or a
  summed-bus loudness measurement.
- `EnvelopeMode::LinearGain` interpolates reduction linearly in amplitude:
  `gain(depth) = 1 + (rule_gain - 1) * depth`.
- `EnvelopeMode::LinearDb` interpolates in decibels:
  `gain(depth) = rule_gain^depth`. This mode requires `rule_gain > 0`.
  The supported string names are `linear-gain` and `linear-db`; parsing any other
  name returns `UnsupportedEnvelope` carrying the rejected name.

Envelope depth starts at zero. Demand above the current depth ramps up over the
attack duration. A decrease in demand below the current depth freezes that depth
for exactly the hold duration, then ramps down to the demand over release.
A further demand decrease restarts hold; an increase cancels hold. Changed ramp
goals start from the current depth and use attack when moving up, release when
moving down. Each ramp's first mixed frame advances
one step and its Nth frame reaches the exact endpoint. A natural ending ceases
to trigger on the frame after the source's final sample; explicit stop ceases
on the next mixed frame. Rule replacement, `clear_voices` and an accepted output
rate change reset envelopes.

Rendering evaluates detectors and envelopes on every output frame, including
silence. Rule configuration caches descending source-tier order and each target's
eligible prefix; bus tier changes refresh those lookups without resetting envelopes.
Each frame computes source maxima once per rule, then looks up demand for each
target, with work linear in the source and target counts rather than their product.
Dividing the same ordered frames into different caller blocks does not change
results. Rendering allocates no memory, resolves no names, reads no wall clock
and uses no device. Floating-point math is deterministic for the same inputs on
the same target; cross-platform bit identity of `powf` is not promised.

`cargo bench --locked -j 2 -p worldrunner-world-simulation --bench audio_ducking`
runs a CPU-only optimized workload with 64 rules, 64 sources and 64 targets per
rule, and 32 active voices at 48 kHz. It asserts bit-exact output and that rendering
4,800 stereo frames finishes within their 100 ms playback duration. Unoptimized
`cargo test --all-targets` runs check the output without asserting playback speed.
Run the benchmark on an otherwise idle machine to measure playback throughput
without scheduling contention.

For option groups that also have distinct priority presets, create one bus per
(group, preset) pair and apply a group's option gain/mute to each of its buses.
Put all buses using a preset in that preset rule's source set, and enumerate the
intended target buses. Convert the game's priority ordering explicitly to higher
numeric engine tiers. The caller owns authored strength-unit conversion and the
choice of activity or peak detection; interpolation mode is a separate choice.

## Graphics: a draw's material

A script sets values on a material, draws with it, sets others and draws again, but the world holds one state per material and a host replays the frame from a snapshot taken at the flush. A blit, a mesh draw or a procedural draw (`Blit` with a material, `DrawMesh`, `DrawProcedural`) therefore reads the material as it stood when the script recorded it. The record names the material by its own id while the material still holds that state. The first `edit_material` (or `set_material_buffer`) after such draws copies the state they saw and renames them to the copy, under a `MaterialId` of generation 0, which no slot of the world has and which is never reused in the world's life. Several edits between two draws make one copy, and a frame whose draws saw one state of each material makes none and names its materials as before. Every change a material takes is covered: values of every kind, textures, keywords, passes, the render queue, the shader and bound buffers.

Mesh draws use the same per-record rule. The first fixed-mesh or channel store after a draw redirects that draw to a reserved mesh identity. Multiple stores before another draw make one version. A frame that does not edit a drawn mesh makes no copy. Renderer snapshots continue to use the live mesh identity and its latest contents.

`GraphicsSnapshot::take` puts each material copy in `materials` under its own id, with its shader and buffers, next to the live materials. A host maps a copy like any other material. `World::take_offscreen` returns the copies with the work, each under the id the records name. Camera renders and renderer lists read the renderers' materials at the time of the take. A material destroyed after a draw leaves the draw naming the destroyed id, which a host skips as stale, whether or not the script edited the material first.

A draw freezes the buffer **binding** when recorded. The take captures the buffer **contents**. Materials, UI draws, batches and dispatches that name the same live buffer share its bytes. A later write to a buffer still held by the retained table or a snapshot gives the world its own writable copy. Older snapshots keep their bytes and generation, even if the world destroys the buffer.

With `ui` enabled, material changes invalidate only the owners of stored `CanvasRenderer` components bound to that material, in component slot order.
Shader changes visit the shader's materials in material slot order and apply the same rule to each material.
Material destruction emits those events before removing the subscriptions.
An unchanged material write keeps its usual generation increment and does not emit a UI render event.

## Camera renders and the renderers they draw

`Camera.Render` into a render texture draws at once, so a script may switch an object on for the call and off after it, as a bake of tile data into a render texture does.
The world therefore fixes the renderers of a camera render when it records the render.
A render pipeline renders a camera by culling inside `Camera.Render`, so a `Cull` record is fixed the same way, with its own culling mask.
`World::record_offscreen` of a `CameraRender` or a `Cull` captures the mesh renderers that are enabled, not forced off, have a drawn mesh and sit on an object active in the hierarchy, on a layer the camera's culling mask admits.
Records of one mask share a set while nothing that decides drawing changes.
The world carries a layer index of renderer candidates across frames and refreshes affected owners from the presentation change log.
Each capture checks activity and Canvas ancestry in the current world and preserves component slot order before appending Canvas leaves in hierarchy order.
The world retains the managed shadow roster in order. Committed hierarchy, activity, renderer and mesh changes dirty only dependent entries, independently of the bounded presentation ledger. A gather without changed caster records reuses the previous output, including across frame advances. Bounds are reused while the owner's pose and effective local geometry stay the same.
Parent changes invalidate descendant poses, and mesh bounds written outside the presentation log are read when resolving local geometry.
A counter gives each set its validity. `set_active`, a parent or layer change and a published construction advance it, and so does a mesh renderer or mesh filter that is added or removed while it decides drawing.
Editing a component advances it only when what the component contributes to drawing changes: a renderer's enabled, forced-off or kind setting, or a filter gaining or losing its drawn mesh. A new material, property block or mesh id keeps the set.

`GraphicsSnapshot::take` lists the renderers the sets name, each once, and gives each camera render and each cull its set as indices into `renderers` (`renderer_sets`, `record_sets`, `record_renderers`).
The world retains derived snapshot sections between takes and invalidates them from presentation changes, captured handles and graphics resource generations.
The camera section tracks the named cameras' settings and target buffers directly, along with pose changes on their objects and ancestors.
Render-only camera settings refresh the snapshot without invalidating rectangle layout.
When the captured lists stay the same, a placement change refreshes the views that depend on the changed object. For mesh and sprite lists, changes to renderer descriptions also refresh the affected entries. A material slot edit updates the set of materials the views reach.
A changed list, missing change history, affected hierarchy change or unattributed layout change forces a rebuild. A canvas leaf's view reads its whole canvas, so a refresh after any change re-reads every captured canvas leaf; a leaf that gains or loses its view forces a rebuild.
Material versions created for individual draws are copied into that take without invalidating the live material cache.
A take still drains work, record indices and retired textures; the returned snapshot owns shared, copy-on-write sections.
`GraphicsSnapshot::take_with_materials` also includes the materials, shaders and buffers bound by UI draws.
For a take with work, the snapshot owns the saved global replay start when there is one.
Clearing global properties can leave that start with the same generation as an earlier live state, so replay starts stay separate from the live cache.
Takes that need live globals, including idle takes with UI materials, share the retained section until the live generation changes. Staged takes bypass the retained cache.
Play and synchronous GPU flushes read this typed value directly.
Frames and synchronous flushes with offscreen work share the retained environment section.
An environment write or destruction of a render texture named by the reflection replaces that section for subsequent takes.
Earlier snapshots keep their environment, and subsequent snapshots mark a destroyed reflection texture as unsent.
`graphics::check_renderer_sets` validates renderer indices and record mappings in a typed snapshot.
In debug tests, enable `verify-graphics-snapshot` to compare each take against a fresh reconstruction of the same drained frame.
A renderer in a set whose object or components are gone by then is left out.
A renderer that is drawable when the snapshot is taken but was not when a record was made is in no set, so no record draws it.
The world makes a set for every cull and for every camera render whose camera it can read; a record with none draws nothing.
Validation rejects references to unlisted renderers or sets, and mappings whose record is not a camera render or cull.

The limits: a renderer's pose, materials and property block are read when the snapshot is taken, not when the record is made, and the camera's mask and settings are read then too, except that the mask at the call decides the set's layers.
A script that edits a renderer's material between two camera renders of one frame sees the later value in both.

## Graphics: the global shader state and the offscreen work list

A camera cull or target-texture render captures world-space canvas leaves alongside mesh renderers. The leaf's layer, activity, enabled canvas chain, renderer cull state, inherited alpha, and nonempty triangle indices determine membership. The outermost canvas supplies the effective mode. At snapshot time the world reads the surviving geometry and anchor-resolved transform, along with tint, material, sorting and the leaf-local clip when supported. The same renderer view is shared across its captured sets. Graphics snapshots carry asset mesh IDs or indexed canvas geometry inline, including vertex normals and the sorting canvas’s world origin for each leaf.

Non-skinned mesh renderers and sprites under a world-space canvas also use its anchor-resolved hierarchy for placement. They keep their own eligibility, material, and sorting settings.

For UI hit testing, a `CanvasRenderer` on an active rectangle under enabled canvases has a depth in the same hierarchy order used to draw UI. Absolute depth starts at the root canvas, and relative depth starts at the nearest canvas. The depth does not depend on the mesh, alpha or culling. Before UI render callbacks, the managed host synchronizes root camera-canvas transforms to the native layout plane. Nested managed canvases report the root render mode and camera.

A `CanvasRenderer` stores its colour and alpha as authored (only a NaN alpha is rejected). Drawing converts them: the extracted tint of screen and world canvas quads, including unpaired triangles, composes the renderer colour, the renderer alpha, the inherited group alpha and each vertex colour into finite non-negative RGB (above 1 stays a brightening) with alpha clamped to 0 through 1. NaN and negative RGB become 0, RGB above 65504 (the largest half-float, `ui::tint::MAX_RGB`) becomes 65504 so the sRGB decode stays finite, the player applies the same rules to world-canvas vertex colours, and a renderer whose drawn alpha is not above 0 draws nothing.

`CanvasRenderer.graphic_texture` serves stock presentation; `authored_texture` holds only the explicit image or render texture for the authored route. The ABI validates and writes the two refs together. The snapshot adds an explicit authored texture to the renderer property block under `_MainTex`, sharing the existing block with `_ClipRect` when both are set. Without an explicit texture, the block has no `_MainTex` entry and the live material is unchanged.

The world keeps one global shader state (`global_shader_state`) and one list of offscreen work for each frame. A direct write (`set_global_property`, `set_global_keyword`) changes the state at once, so reads see it. A host replays the frame's work in order, so a draw would see only the last value of a global that a script changed between two records. The world therefore keeps the names written directly since the previous record. When any record is appended (`record_offscreen`, a readback or renderer list request, or a command), the world first appends an `OffscreenWork::SetGlobal` for each noted value and an `OffscreenWork::SetGlobalKeyword` for each noted keyword, holding the state's value at that point; several writes to one name between two records give one record with the last value. A name set as two kinds, such as a float and a vector, is two values. A record refused for any reason leaves the noted names for the next one. `take_offscreen` appends the names written after the last record in the same way, so every write of a take is a record, and it returns, with the work and the material copies, the global state the records replay from: the state as it was before the take's first write, which the world copies when that write happens (`None` when the take wrote nothing and the state itself is the start; `GraphicsSnapshot::global` holds whichever applies). A draw before the first write of a name in the take therefore reads what the previous take left, and a draw before a trailing write reads the value it was recorded with. A take with no record has nothing to order its writes with: it drops them and the next take starts from the state that holds them, and a new frame (`begin_frame`) drops the work nobody took and the copy with it. The managed engine sets the globals of an executed command buffer with these direct writes, so they outlive the buffer and the take that ran it. The one global the ABI records instead of writing is a texture set to a temporary render texture, which has no identity beyond its take (`disunity_offscreen_set_global_texture`); that `OffscreenWork::SetGlobal` is not folded into the state and is gone when the work is taken.

Takes that replay from the same live global generation share one immutable global section.
A take with a recorded starting state uses that state separately; refreshing the live section after an edit leaves earlier snapshots unchanged.

One limit remains. A `clear_global_properties` removes values from the state, and the work list has no record that removes one, so a cleared name is not ordered: the world removes it from the take's starting copy as well, and a host reads its absence from the first record of the take on.

### Native UI frame extraction

`presentation::frame::extract_frame` reuses the world's canvas order cache for
its default layout. It consumes `World::changes_since` for hierarchy, activity,
enabled, rectangle, transform and render changes, mapping changed objects to the
affected canvas partitions. Text, canvas renderer/group, and referenced material or
shader edits publish render changes. A history gap triggers a full rebuild.
In a warm partition, in-place text and canvas renderer edits and referenced material or shader edits can refresh just the owner's rows and local clip, including on canvas and canvas group hosts.
Canvas and group input changes still invalidate shared inputs for affected descendants; unclassified render edits on these hosts still refresh the partition.
Unchanged warm frames reuse the snapshot. Detached UI and legacy graphics share extracted rows;
legacy projection and glyph texture numbering still belong to each frame. Callers
supplying `UiLayoutRules`, and graphics drawn through an authored camera, keep
their own layout paths.

## Mesh presentation extraction

`presentation::mesh_objects::extract_mesh_objects` and `presentation::frame::extract_frame` share a mesh cache owned by the world.
The returned meshes are in renderer component slot order, including when a renderer reuses a retired slot.
`PresentationFrame::mesh_objects` holds an `Arc<MeshObject>` for each visible renderer.
Frames share unchanged entries, including material slots and property blocks. Refreshing a renderer replaces its entry without changing any frame a caller still holds.
`extract_mesh_objects` returns owned `MeshObject` values.
The cache refreshes only affected owners for committed presentation changes. Transform, hierarchy, activity and rectangle changes include descendants; moving or retiring a skin root refreshes its users. Each owner is indexed by the raw material IDs in its active slots, including unresolved IDs. A material change refreshes only owners that name it, together with owners already dirtied by presentation changes.

The cache rebuilds the full mesh list when the screen camera mask changes, change history is unavailable, or a refresh cannot complete. Staging and physics-interpolated extraction read fresh entries without advancing the committed cache.
The `verify-mesh-extraction` feature compares the cached entries with a fresh traversal in debug test builds.

## Light presentation extraction

`presentation::light_views::extract_lights` visits the component store's 3D light index in slot order.
It skips unpublished owners, disabled lights and inactive hierarchies. It reads current light settings and presented transforms on each extraction, including interpolated poses.
The 2D global light index is separate.
