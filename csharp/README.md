# Managed ABI and portable fixture

Contributors must follow [CONTRIBUTING.md](../CONTRIBUTING.md) and agents must
follow [AGENTS.md](../AGENTS.md). Player assembly loading can execute listed Unity
packages, and tools read assembly metadata. These capabilities do not authorize
inspection of Unity implementation. Inspect only permitted game-specific material;
stop uncertain manual inspection for Andrew's guidance.

The generated imports `Disunity/NativeBindings.g.cs`, `Disunity/NativeBindings.2.g.cs`
and so on, and the records in `Disunity/NativeRecords.g.cs`, are checked in.
The native FFI build generates them in Cargo's `OUT_DIR`, splitting csbindgen's
partial import class from its namespace-level records. It removes blank import
lines and packs the import declarations, in generated order, into as many parts
of the partial class as keep each file under 750 lines. It compares **all bytes**
in every file, including complete signatures, calling conventions, and struct
fields. A mismatch fails the build;
normal builds never update the checked file. All ABI source files and the
checked bindings are Cargo rerun inputs. Keep LF line endings as required by the
repository attributes.

## Owned asynchronous file reads

The native `DisunityHost` installs one bounded file reader before managed execution
and removes it on host disposal. `Unity.IO.LowLevel.Unsafe.AsyncReadManager.Read(path,
offset, size)` submits a regular-file region without borrowing a target pointer.
The worker owns its buffer through completion; `ReadHandle.GetData()` copies the
terminal bytes into a new managed array. No world, device or frame pump is required.
Submission outside an installed native runtime host throws.

The reader admits at most 64 retained requests and 64 MiB of reserved native result
storage, with at most 16 MiB per read and 4096 UTF-8 bytes per path. Completed results
keep their reservation until disposed. Disposing an in-progress read invalidates
all copies of its handle and requests cancellation; its reservation remains held
until the worker returns. Admission failures throw without creating a handle.
Offsets and sizes are bytes. Negative arguments and overflowing ranges fail.

`Identity` names a request within its host session. `Status` reports `InProgress`,
`Complete`, `Failed` or `Canceled`; `Complete()` waits for a terminal state.
`GetBytesRead()` is zero while pending and the actual transfer count afterward.
A short region is `Failed` with its transferred prefix and `Error` diagnostic;
a missing file fails with zero bytes. A zero-byte read still checks that the file
can be opened. `GetData()` rejects pending reads. Invalid or disposed handles have
failed status, zero readable bytes and an explanatory error.

Cancellation is best effort at worker checkpoints between reads of at most 64 KiB.
It does not interrupt a blocking OS open/read. Status remains pending until the
worker acknowledges cancellation. A fully transferred range or an I/O error wins
over late cancellation. Native host disposal detaches callbacks, drains borrowed
calls, cancels remaining work and joins the worker. Old session handles cannot
access a later host's requests. Serialize disposal against other operations on the
same handle; `Cancel` can run while another thread waits in `Complete`.

Raw `ReadCommand` submission throws `NotSupportedException`: those descriptors
specify neither capacity nor asynchronous buffer ownership. `ReadHandle.JobHandle`
also throws, because the current synchronous job scheduler cannot represent pending
native I/O. Use `ReadHandle.Complete()` and owned results. Persistent `FileHandle`
opening is unsupported; a default file remains absent.

The focused `file_reads` tests in `worldrunner-disunity-runtime` exercise a real
fixture region, channel-controlled pending and cancellation states, bounded
admission, partial EOF results and native-to-managed Release execution. They do
not use sleeps or timing thresholds.

## Explicit binding maintenance

After an intentional ABI change:

1. From the repository root, run
   `cargo build --locked --jobs 2 --package worldrunner-disunity-ffi`.
2. If bindings drift, the failure prints the exact generated file path. Review
   its diff against `csharp/Disunity/NativeBindings.g.cs`, including signatures
   and layouts. Copy that generated file to the checked file **explicitly**:
   `cp <printed-OUT_DIR>/NativeBindings.g.cs csharp/Disunity/NativeBindings.g.cs`
   (PowerShell: `Copy-Item <printed-OUT_DIR>/NativeBindings.g.cs csharp/Disunity/NativeBindings.g.cs`).
   Review and copy every other drifted file the build names from that same output
   directory, including `NativeBindings.2.g.cs` when imports move between parts and
   `NativeRecords.g.cs`. Every generated file has a byte-for-byte drift check.
   Do not guess an old build directory: use the path from this invocation.
3. For a new export, add its entry (`name`, `since`, `rets`) to
   `crates/disunity-ffi/disunity_interface.json`. Describe the change in a new file
   under `crates/disunity-ffi/abi/`, named for its topic and not for a number (see
   `abi/README.md`); never edit the file of another change. Nobody writes the ABI
   revision. The build generates `abi/surface.g.txt`: the signature of every export,
   the size and field offsets of every `#[repr(C)]` record and the error reason tags,
   one sorted line each. The revision is the 32-bit FNV-1a hash of that text. Prose,
   formatting and the source file an export lives in never move it, and any change to
   a signature, a record layout or a reason does. The library (`DISUNITY_ABI_VERSION`),
   the runtime (through the `disunity-ffi` crate it links) and the managed assembly (`NativeAbi.Version`, which embeds
   `surface.g.txt`) each hash that checked-in file, so no file stores the number. If
   `surface.g.txt` or `NativeLayouts.g.cs` drift,
   copy them the same way as the bindings. Native and managed hosts reject
   mismatched revisions before creating a world or accessing versioned records.
   Managed startup reads `disunity_abi_version` and uses the generated
   `NativeAbi.VerifyRevision` check. It throws `DisunityAbiRevisionException`,
   whose message and `Expected`/`Actual` properties identify both revisions;
   no world-associated diagnostic is needed. Rebuild all peers.

4. Rerun the native build and
   `cargo test --locked --jobs 2 --package worldrunner-disunity-ffi`.

No environment switch bypasses the comparison or regenerates tracked files.
All blittable C# ABI structs are generated from Rust, not hand-maintained copies.

## Portable managed verification

With Rust and the .NET 8 SDK available, run `cargo xtask ci-managed`.
That profile builds the native ABI and the portable C# fixture before running the managed packages' test targets.
To run the full managed console catalog and the native PortableFixture lifecycle tests directly:

```sh
cargo test --locked -p worldrunner-disunity-runtime --test managed -- --nocapture
```

The `managed` target builds the shared libraries and the console with warnings as errors.
It starts `dotnet Disunity.Tests.dll <library>` with the built native library's absolute path.
That process checks all managed import signatures, ABI layouts and the native ABI revision, and executes `LifecycleTests.Run` against the shared library.
It then launches the isolated Rust test host, which runs the full console catalog once in its registered order.
Live graphics tests record work through managed APIs.
Snapshot checkpoints load and unload their worlds through `DisunityHost` and assert the typed work, global state and resource contents returned by `DisunityHost::graphics_snapshot`.
The full catalog does not consult `DISUNITY_MANAGED_TEST`.

From the workspace root, the standalone commands are:

```sh
cargo build --locked -p worldrunner-disunity-ffi -p worldrunner-silent-wwise
# Linux example. Use the native library for your platform and Cargo target directory.
library="$PWD/target/debug/libworldrunner_disunity_ffi.so"
dotnet run --project csharp/Disunity.Tests -- "$library"
dotnet run --project csharp/Disunity.Tests -- "$library" brg-split-visibility
dotnet run --project csharp/Disunity.Tests -- "$library" texture-bulk-parity
```

Pass a name explicitly to run one case. Typed selectors keep the library argument in the CLI form and run in the Rust test executable linked to the workspace's native code.
The console uses `cargo test --locked -p worldrunner-disunity-runtime --test managed_console managed_console_entry -- --exact --nocapture` for that child and passes the case only in the child's environment.
The console requires a completion line from that test; Cargo exiting successfully after matching zero tests is a failure.

Other single-test invocations keep their existing argument positions and run directly under `dotnet`.
`object-liveness`, `shadow-casters`, `camera-registry`, and `render-object-roster` take the library first; `player-scene-sprites` takes it second.
`compression-reads` and `screen-identity` need no library.
`object-liveness` and `shadow-casters` return before ABI preflight.
Without the child's explicit selector invocation, the `managed_console` Cargo target checks readback error handling; it does not rerun the full catalog.

The managed console discovers `[ManagedTest]` methods in its own assembly.
Add `[ManagedTest("unique-name", Library = LibraryUse.Before, InFullRun = true, Order = n)]` to a static test method and assign its full-run order.
Use `TypedGraphics = true` for a named entry that needs the Rust test host, including group aliases that invoke such tests.
Use `LibraryUse.None` for a library-free test and `LibraryUse.After` for an established form with the library path second.
Duplicate names fail at discovery. The checked-in `managed-test-order.json` guards the full order and argument forms.

The managed test suite builds `Disunity.IdentifierTests` with warnings as errors
and runs its CPU-only subprocess checks in a separate integration target, without
booting a native host. The fixture covers persistence across fresh processes, scope
switching, deletion reset, barrier-synchronized concurrent creation, invalid stored
GUIDs and storage errors.

The managed console tests also derive a behaviour from the separate PortableFixture
assembly and export native state after each step. Commands from Start, Update,
and LateUpdate must be visible immediately; Start must run only once.

The triangle fixture and two failure fixtures verify 100
load/step/export/unload cycles with deterministic native object state, reused
world slots, and zero native worlds and managed GCHandle tokens after each
unload. It also tests missing fixtures, duplicate hosts/worlds, and active-host
cleanup. The host receives native library, managed assembly, runtimeconfig, and
bridge type paths explicitly through `ManagedHostConfig`; the managed resolver
uses the native image selected by that host. SDK discovery settings belong to the
invoking build/test environment, not engine policy.

`crates/disunity-runtime/tests/original_scenes.rs` plays the original games from
their scenes. It fetches the three games with `original-games`, writes their
plans with `unity-import plan`, compiles each game's scripts unchanged with the
`csharp/OriginalGames` projects, then runs `Disunity.SceneTests` against the
native library. Those tests check Unity's field binding rules on synthetic
plans, then load each game and play it: Pong's launch, paddle axes and scoring
through its scene-wired event, Breakout's prefab instantiation and tile walls,
and Snake's configured grid and tick rate, steering and growth.

`Disunity.Play` is the bridge the `play` command (`crates/play`) boots. Its `Run`
reads a request naming a scene plan, the compiled game scripts and font files,
loads the game assembly into the bridge's own load context so it binds the same
`Disunity.Engine`, and calls `DisunityHost.LoadScene`. The Rust host then
delivers keys with `DisunityHost::push_key`, advances the world and renders each
frame; `Unload` disposes the scene's templates and unloads the world. A request
with a `player` data directory starts a built Unity player instead: the player's
assemblies resolve in the same context through `PlayerAssemblies`, its startup
hooks run in Unity's phase order around the scene, and scripts in the plan are
found by assembly and full class name (`SceneLoadOptions.Assemblies`). When the
request names a `callback_cache` directory, `PlayerAssemblies` loads each listed
game assembly that passes `[MonoPInvokeCallback]` static methods to delegates from a
copy rewritten with Mono.Cecil (`PlayerCallbackRewriter`), so those delegates are made
once and kept (`NativeCallbacks.Keep`) and native code can call them after the game
has dropped them.
`Disunity.Layouts` writes a player's script layouts for `unity-import`.

CI defines Linux, Windows, and macOS managed jobs. A local Linux result does not
establish Windows or macOS compatibility.

## Native advancement and managed execution

`UnityEngine` names are implemented directly in `Disunity.Engine`. Hosting helpers
are in `Disunity.Hosting`; generated imports are in `Disunity.Native`. There is no
second managed object API. Object and script wrappers identify native storage.
Transform reads and Time properties query that storage rather than a managed cache.
A GameObject reuses its last live answer while the native destruction epoch stays
unchanged. Component liveness also checks its managed removal state and its owner.
`Destroy` keeps scene objects and components live through end-of-frame cleanup;
`DestroyImmediate` marks the affected wrappers dead before returning. Wrappers from
another world never use a cached live answer.

Native advancement uses `advance` and `resume`. Native state selects Awake, enable/disable, Start, fixed updates and physics,
dynamic updates, LateUpdate and destruction. The host receives one owned work
record, returns from the ABI call, invokes managed code, then resumes the checked
ticket. Nested activation uses the same native dispatch stack. Invalid tickets,
invalid UTF-8, unsupported outcomes and revision mismatches are rejected explicitly.
A managed exception is returned as a failed callback and faults the native advance
after its teardown callbacks. There is no alternate execution policy.

The Rust host calls the `disunity-ffi` functions directly and names the C records through
its `records` module, which the FFI build generates from the same ABI sources, so no second
copy of the records exists to drift. Owned diagnostic buffer handles survive world
unload until freed; bounded copy-out reports the required UTF-8 byte count without
partial writes. Managed error translation frees its diagnostic buffer in finally.

`Object.Instantiate` allocates the native subtree first. Bounded clone rows identify
object and script mappings; managed wrappers and serialized fields bind before
native activation starts. Internal GameObject, Transform and script references,
arrays and lists remap to their cloned identities. External references retain
their identity. Nested Instantiate drains Awake and OnEnable before returning.
Constructor or field-binding failure discards the unpublished native subtree.

`DisunityHost.BeginConstruction` builds many objects whose scripts wake together, as
a Unity scene load does. Objects created in a construction take components and
scripts through the ordinary `AddComponent` calls, and fields bind freely: no
`Awake` or `OnEnable` runs and searches do not see the objects until `Activate`.
Activation runs every eligible `Awake`, then every `OnEnable`; `Start` follows before
the next update. Disposing an unactivated construction removes its objects, scripts
and native components. Clones and constructions share one unpublished mechanism in
the native world. Discarding a construction does not retire unrelated objects
already pending `Destroy`; they remain visible until frame cleanup. Native
`create_object_in` takes a `Construction`, never an object handle. The ABI rejects
an object handle passed as a construction, including a pending-destroyed object.
A pending object remains a valid hierarchy parent until cleanup. Parenting a
constructed child under it makes the child inherit retirement, suppresses its
lifecycle, and retires both at frame cleanup, matching the pending-parent clone
contract.

A construction that is never activated holds prefab templates, as a scene load does
for the prefabs its scripts reference. Its objects and scripts take part in nothing:
no messages, searches, rendering or physics. `Instantiate` of a template object or
component clones it into a new published object that wakes like any clone, with
references inside the prefab remapped. The clone's root is named after the original
with a `(Clone)` suffix, as in Unity. Disposing the construction destroys the
templates and keeps their clones.

`AddComponent` wakes a new script only when its object is active in the hierarchy.
It never changes whether the object is active; an inactive object's scripts wake
when it is activated.

`Object.Instantiate` copies children and components. Under the pending-visible destruction contract,
cloning copies every still-existing component, including pending components, and
remaps references before activation. An independent clone does not inherit the
source's pending destruction. A clone attached to a pending parent does inherit
that parent's retirement and cannot activate or tick. Capacity preflight counts
all copied components, including each required Transform.
`Transform.SetParent` and `GameObject.SetActive` also drain native lifecycle work.
Script messages are resolved by name, including private methods, without requiring
virtual overrides. Start may also return an IEnumerator, which begins synchronously on native Start delivery.

The build derives `NativeLayouts.g.cs` and native layout assertions from the C ABI
records. Its generated expectations check every record's size and field offsets;
Rust additionally checks alignment. Maintain the checked managed expectations
with the same explicit-copy procedure as the bindings. `UnityConsumer` references
only `Disunity.Engine` and compiles UnityEngine names with warnings as errors.
The managed console-test build includes that consumer, while architecture tests
check its dependency edges and reject duplicate APIs and JSON request transport.

## Contacts, coroutines, input and UI

Generated callback records carry native coroutine identity and contact data. Native
physics selects contact recipients and Enter/Stay/Exit order before dynamic Update.
Managed dispatch resolves one collider wrapper per native component and invokes
collision or trigger methods with typed arguments. Rigidbody2D properties and
box/circle colliders read and write the native physics components. Raycast returns
the nearest native hit; OverlapCircle returns the first native collider identity.
Native component clone rows bind physics and UI wrappers before script activation.

StartCoroutine checks native target eligibility before executing the iterator to
its first yield immediately. Native state
owns next-frame, scaled/unscaled time and fixed-update readiness. Managed code
executes iterator bodies, including nested iterators, and returns a typed wait for
the suspended native callback. Completion and cancellation dispose iterators.
MonoBehaviour.enabled delegates eligibility changes to native lifecycle scopes.
Deactivation, destruction and callback-failure cancellation notifications transfer
once. Unload releases the world even when an iterator disposer throws; disposal
failures remain errors. `UnloadWorld` destroys the scenes' objects and then the
DontDestroyOnLoad objects and assets, and runs each cleanup through
`disunity_world_advance_teardown`, so no `Update` or other frame message runs while
the world unloads. Coroutine joins, end-of-frame and custom yields are not
supported.

Loading a world installs Unity's main thread `SynchronizationContext`
(`UnitySynchronizationContext`), which unloading removes. Work posted to it from
any thread, including `await` continuations, runs on the main thread once a frame
in the native delayed-tasks phase, after Update coroutines and before LateUpdate.
`disunity_world_delayed_tasks` names the identity that receives that phase as
message 14, animator evaluation as message 13 before script LateUpdate, and the
post-LateUpdate canvas phase as message 15. Work posted while the queue runs waits
for the next frame, and a `Send` from another thread waits until a frame runs it.
Work that throws is logged with `Debug.LogException` and the rest of the queue runs, as in Unity. Unloading drops
queued work, fails waiting `Send` callers with `ObjectDisposedException`, and drops
later posts. LoadWorld, Step and UnloadWorld must run on one thread, the main thread.

Host PushKey, PushAxis and PushFocus accept timestamped input. Input.GetKey,
GetKeyDown and GetKeyUp query native phase views. Fixed and dynamic edges are
independent. The host converts external seconds once to integer nanoseconds,
including the actual value represented by a float frame delta.

Register project keyboard axes before advancing the world with
`DisunityHost.RegisterInputAxis(ushort id, InputAxisDefinition definition)`.
Definitions contain Name, Negative/Positive, AltNegative/AltPositive, Gravity,
Sensitivity, Dead, Snap and Invert. IDs identify entries; replacing an ID resets
its values. No names are implicitly registered. Input.GetAxis reads the native
smoothed value; GetAxisRaw bypasses smoothing. Missing names throw ArgumentException.
Duplicate names select the greatest absolute value, with the lowest ID breaking
ties. PushAxis resolves the lowest matching ID. Smoothing advances once per
projection using unscaled elapsed time, independently for fixed and dynamic
views. Repeated reads never advance it. Simultaneous opposite keys cancel.
Focus loss clears held keys and raw/smoothed axis values. Registry state belongs
to the world and is released on unload. Mouse movement and joystick configuration
are not represented by this keyboard registry.

Canvas and RectTransform use native layout. SetViewport supplies presentation
extent. RegisterFont accepts explicit font bytes; CreateText attaches native text
using that selected font. No implicit replacement font is selected. Text.text,
fontSize and the style properties (font, color, alignment, lineSpacing, both
overflow modes, fontStyle, supportRichText, resizeTextForBestFit) update native
TextRun values. Unsupported styles and text coverage fail without changing the old
text. Canvas.scaleFactor reports the factor for the current viewport;
DisunityHost.ScaleWithScreenSize applies a CanvasScaler's scale-with-screen-size
settings. The test font consists of generated triangle outlines and
metrics, without external font data. Screen Canvas and rectangle resize, text
updates and cloned UI wrappers are exercised through production imports.

Object name/tag properties and active flags read and write native object state.
Active-object and component lookup preserves existing wrapper identities. Transform
exposes local position, scale and quaternion rotation, plus native world rotation.
Instantiate world-pose overloads apply their pose before Awake and OnEnable.
Vector2/Vector3 conversions, mutable coordinates, Vector2Int arithmetic, Quaternion
identity, Mathf, random values, logging and generic UnityEvent listeners are managed
value/delegate utilities. Keyboard held state delegates to native input. Nested
lifecycle callbacks inherit their suspended parent's fixed/dynamic input view.
Time.fixedDeltaTime reads the native fixed step.

Rigidbody2D.MovePosition submits a native target for the next nonzero physics step.
Physics derives movement velocity and applies its existing continuous collision
solver rather than teleporting. Invalid targets are rejected before mutation;
retiring a body releases its target.

ScriptableObject.CreateInstance creates a standalone native-owned script asset,
without a scene object or transform. Creation delivers Awake and OnEnable;
Object.Destroy suppresses further ordinary callbacks immediately. Pending scene
objects remain readable, writable, searchable and non-null until final frame
cleanup, after Update, coroutines and LateUpdate and before presentation. Cleanup
runs OnDisable then OnDestroy once in component order and drains nested Destroy
requests before retiring handles. Destroy(obj, delay) uses scaled world seconds;
duplicate requests retain the earliest deadline. World unload also retires live
assets. Assets do not receive frame-update messages.

Pending AudioListener, Light2D, GUILayer, FlareLayer and additional-camera-data
components remain readable, writable and cloneable until their owner's retirement.
Pending listeners are excluded from the active-listener count immediately, even
if re-enabled, so a replacement can become the single active listener before
cleanup. The zero/multiple-listener diagnostics count only non-pending, enabled
listeners on active published objects. Components attached beneath a pending
owner inherit its retirement; independent clones do not inherit it.

Rigidbody2D.Sleep, IsSleeping and WakeUp use native body state. Sleeping bodies
skip gravity and integration; collision impulses and explicit wake resume motion.

Sprite and SpriteRenderer now use native immutable content identities and renderer
state. Camera exposes its orthographic lens, clip planes, clear flags, background
colour, depth and enabled state; perspective projection is unsupported. Missing
surface includes
object constructors, delayed component destruction, body forces, broader
colliders/queries, materials/resources, script tile/grid APIs, application/scene controls,
the CanvasScaler component, bold/italic text, rich text markup, best fit and generic
AddComponent<Text>. The three pinned game script trees compile unchanged against
Disunity through `csharp/OriginalGames`. The scene and window tests described above
exercise their loading and play behavior; this does not establish arbitrary game
compatibility.

### Callback failures and dependency checks

Scene scripts and standalone script assets use the same native callback tickets,
nested scopes and resume path. A failed callback suppresses ordinary work and
attempts each required cleanup callback once, including live assets. Cleanup
failures do not replace the first diagnostic. Suspended ancestor pumps check
callback admission before resuming and receive an AbortedScope reason after a
nested failure. Cancellation disposal belongs to the current callback dispatch.

Position reads and writes are world space. Local position remains local TRS.
Foreign clones remain unpublished until bindings and serialized fields are
complete. Wrapper lifetime follows native subtree invalidation, including
inactive descendants without scripts.

DisunityException exposes Code and Reason. Stable reason tags and diagnostic
limits are generated from the ABI. Valid UTF-8 failure diagnostics are clipped
at a character boundary before native ownership, so oversized messages cannot
prevent failure teardown. The Rust host retains the full managed diagnostic.

Regeneration covers these checked outputs: NativeErrors.g.cs,
NativeLayouts.g.cs, every NativeBindings
part, NativeRecords.g.cs and crates/disunity-ffi/abi/surface.g.txt.
Build first, inspect the generated output named by the drift failure, copy that
artifact explicitly, and rebuild until every drift check passes. Builds do not
rewrite these files. Managed imports and records are checked first, followed by
reasons, the ABI surface, native records and layouts.

Dependency regressions inspect cargo metadata's resolved runtime edges,
evaluated MSBuild project/package references, resolved assembly paths and the
built consumer/engine assembly references. Imported managed references have
negative fixtures, and the runtime's resolved edges must reach exactly one engine image. Source policy searches are
additional checks rather than dependency-graph evidence.

Rigidbody2D.constraints supports FreezePositionX, FreezePositionY, FreezeRotation,
FreezePosition and FreezeAll with Unity's flag values. Position masks constrain
integration, MovePosition, continuous sweeps, impulses and penetration correction.
The freezeRotation property preserves the position constraints.

## Hot presentation reads

The host validates cached reads against native slot stripes, using the existing
object-liveness address to find the row. An edit refreshes the affected objects
and, for ancestor-dependent reads, their descendants. Repeated reads within a
frame still see intervening writes. The [ABI contract](../crates/disunity-ffi/abi/managed-read-revisions.md)
describes the shared counters, table discovery, and cancellation polling.

World position reuses the native observation until its object's or an ancestor's
pose changes. Canvas depth keeps both depth values from a single read until the
relevant hierarchy, layout, or activity revision changes. Overlay and world-space
canvas fields do not depend on camera layout changes; screen-space camera canvases
follow the assigned camera’s orthographic size. After a zoom, the world span of a
fixed rectangle changes while its pixel corners and logical dimensions stay the same.
Assigning another `worldCamera` switches which camera controls the scale.
