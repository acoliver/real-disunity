# Budgeted configuration replacement

`render-gpu::configuration::Configuration<T>` owns a published value and its allocation inventory. It reserves the owning submission authority before preparing a replacement. A prepared but unsubmitted frame prevents replacement; submitted frames may remain in flight.

The inventory is checked before the allocator runs. Peak usage includes the published generation, every unretired generation and the proposed replacement. Retained allocations with the same name and descriptor are counted once. Names for retained allocations must identify the same physical storage across generations. A new backing allocation must use a different name or an ordinary, non-retained entry.

`Configuration::reserve` admits independently owned storage and returns an `AllocationReservation`. Admission and replacement include every live reservation exactly once. Dropping its owner releases the charge. Reservations do not replace targets or advance the configuration generation. A pending scene owns its transient preparation reservation; scene texture and mesh storage belongs to its resident. `Configuration::reserve_each` checks the entire scene against the cap and device. `Configuration::reserve_each_within_budget` checks edits against the cap and leaves the device check to the upload. Both return independent reservations, so a resident holds one for every texture and one for the meshes of each upload, which share buffers. Replacing a texture, or the last mesh of an upload, releases that storage once the device has finished with it. If a resource edit is refused only because such retired storage is still in flight, admission waits for its last submission and retries once. The rest remains charged through retirement. These inventories do not enter compositor generation descriptors.

Texture entries account for compression blocks, mip extents, layers and samples. Depth24Plus uses four bytes per texel. Stencil8 and combined depth/stencil use a conservative eight-byte backing bound, including backend stencil emulation and depth promotion. Readback entries use 256-byte row pitch. Counts describe physical allocation multiplicity, rather than the number of views or references. Buffer entries must include their actual padded size. CPU accumulation and temporary storage can be declared separately. These are descriptor bytes, not a measurement of driver-private bookkeeping or total process memory.

`Configuration::new` adopts an already constructed value. Custom builders must preflight its inventory before constructing it and resolve GPU error scopes before returning a replacement. The stock constructor supplies that preflight and captures out-of-memory, validation and internal driver errors. Device loss takes precedence over an allocation result after construction and scope resolution.

The allocation closure creates private replacement objects. It must not publish CPU state or write shared GPU state. An error discards the replacement and leaves the previous value and generation published. A successful replacement publishes once at the admission boundary. `collect` releases old values after the authority's completion serial reaches their last preceding submission. Hosts should call it while polling, including when no new frame is requested.

`ConfigurationError::Budget` is a predictable configured-budget rejection. `Invalid` identifies an invalid inventory. `Allocation` reports an allocator or driver failure. `Submission` covers busy admission and device loss. None chooses a lower-quality rendering policy. Device loss stops admission and requires device recreation.

## Stock renderer

`render-scene::compositor::ConfiguredFrameRenderer` supplies the stock inventory and replacement builder. `RendererConfiguration` describes targets, HDR output, post settings, SSAO, reflections, shadow depth fitting, water, active frame slots and timing. Depth fitting, like SSAO and reflections, makes the frame own the depth and normal prepass and budgets its metadata. Storage whose lifetime follows compositor replacement belongs in `additional`; imported references do not create additional physical allocations. Work and scene resources with independent owners use `ConfiguredFrameRenderer::reserve`.
The compositor's `ResourceClass::RenderTarget` census tracks the GPU-backed allocations admitted for each live renderer generation. SSR accounting includes each separate radiance level or one shared mip-chain backing, final-depth levels, material and forward targets, slot-local color and depth snapshots, uniforms, reduction buffers, environment storage and staging buffers. Prepass metadata is inventoried once by its owning feature; borrowed metadata inputs and texture views add no backing storage. The census entry retires with its renderer generation.

Stock effect implementations retain three physical slots. `frame_slots` restricts the active subset and does not reduce the physical inventory. Timing capability selection is fixed at device setup. Exposure carry and slot history remain retained across replacement, including temporary disabling of the HDR output. Exposure reset stays explicit. Unread timing storage is also retained.

The stock wrapper exposes explicit frame operations and a restricted `FrameEncoding` handle for stock scene composition. It does not dereference to the low-level renderer or expose resize, timing setup, registration or arbitrary borrowed features. Reconfiguration rejects a foreign device with `ConfigurationError::ForeignDevice` before validation or construction. The raw `FrameRenderer` remains unbudgeted, including its pre-alpha depth snapshot.

Custom compositions can use `Configuration<T>` with a builder that includes their feature objects and allocation inventory.

The viewer uses this transaction for attachment resize and retained settings changes.
`RendererConfiguration::allocations_with_history` describes the complete allocation set,
including retained exposure storage after effects are disabled or a recipe is restored.
At startup and replacement the viewer validates the full plan against the device's limits, and
the device memory census checks the GPU portion against available device capacity. GPU readback
slots count even when their owner records them in the census only at creation. The padded CPU
read and completed images are host memory and are not counted.

An append needs space for the new textures, mesh buffers and one uniform per new material.
A replacement reuses the existing material uniforms. When an edit needs space held by a
retired scene, the viewer waits for its submission to complete before uploading. The scene
checks the census again before creating resources. The viewer never retries a partially
completed upload.

`scene-viewer::plan_presentation` uses the same descriptors and capture reservations
without constructing a device; recipe plans use
the recipe's raster extent and native RCAS selection. `PresentationPlanning` also carries
the retained effect-history state exposed by `ConfiguredFrameRenderer::has_effect_history`.

Retained desktop and windowless hosts include `ViewerOptions::capture_pool` in the initial
inventory, defaulting to a fixed 256 MiB. `CapturePoolPolicy::Derived` evaluates the largest
declared recipe once at host creation, at the policy's nonzero `max_extent`, using initial
frame samples and AO format. It retains its own checked headroom, granularity and optional
cap rule. The pool reserves host memory and consumes no device capacity.
Capacity stays constant across resize, effect reconfiguration and capture raster
overrides. The inventory uses `AllocationSet::shared_cpu` with the same descriptor
across replacements, counting the host pool once even after GPU retirement.
Planning and request admission share the recipe storage and pool checks, returning
`CaptureRequestError::RecipeBudget` on excess. Queued derived-policy reservations
cover the larger of current and `max_extent` storage, without checking the
recipe's own `max_bytes` at the hypothetical extent. Admission checks that limit
at the current extent; execution checks it again at the execution extent and
charges the frozen capture extent until result delivery. Larger extents are
accepted only when they fit. Growth beyond the declared maximum or the recipe's
own byte limit after admission can fail execution. Runtime reservation failures
remain `ViewerError::Driver`, including with the default fixed pool.
Constant capacity is exposed as `RetainedFrameStatistics::capture_pool_bytes`.
Recipe admission does
not reconfigure targets. Actual
attachment replacement still counts the old and new generations because the
allocator constructs new targets before publishing and retiring the old ones.
Surface configuration remains a separate native operation requiring idle
submission exclusion.

`RendererConfiguration::mesh_alpha` defaults to `false`.
Set it for scenes that place stock blended meshes, including meshes with blended LOD material slots.
With screen-space reflections enabled, the flag reserves and allocates one single-sample `R32Float` pre-alpha depth texture per physical snapshot bank: three textures at the internal render extent, for 12 bytes per pixel.
The normal configuration budget covers the allocation on startup and replacement, even before any blended placement is resident.
With reflections disabled, the capability adds no storage.
A stock blended placement without the capability returns `FrameError::MeshAlphaNotConfigured`.
The retained host reads the capability from `SceneEffects::with_mesh_alpha`; changing it takes the settings rebuild path.

## Retained settings admission

`RetainedHost::apply` can refuse an invalid edit immediately, before changing CPU state or queuing GPU work.
For a settings edit that `apply` accepts and queues, the renderer configuration validates the candidate before publishing its effects, shadow fitting state or scheduler.
If the census cannot admit the replacement allocation set, the viewer discards the refused settings and queued edits based on them.
The last published generation remains drawable and supplies the base for the next edit.
The session delivers `RetainedEvent::SettingsRefused` before any capture cancellations for the discarded edits.
The viewer cancels the pending offscreen packet and its receipt. The next frame can offer another packet.
The refused attempt advances neither the submitted frame count nor its statistics.
Play reports the required peak and the limit that refused it, in bytes.
For a derived budget, this limit can differ from the effective budget reported for the last successful frame.
The same rule applies with or without mesh alpha.

## Reusing the FXAA input

For active FXAA followed by CAS and spatial upscaling, tone mapping writes texture A, FXAA reads A and writes B, CAS reads B and overwrites A, and the upscale reads A. Both targets use the render extent and `Rgba16Float`. No stage samples its own attachment. A later consumer of the original tone output would invalidate this reuse.

The builder and admission check share `reuse_tone_for_cas`. The budget now charges two eight-byte texels per render pixel per slot. The previous budget charged an additional sixteen-byte upscale input even though CAS actually wrote eight bytes per pixel. The physical saving is one eight-byte texture per slot. An optional output-sized RCAS input remains separate. Slots share no scratch textures and rebuilding the chain reevaluates the condition.
