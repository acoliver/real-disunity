# Render planning

`worldrunner-render-plan` is the CPU-only scene boundary for Real
Disunity. With the `simulation` feature it also extracts native `world-simulation`
mesh instances into retained scene objects and holds the scene textures that
sprites draw with. Sprite, tile, camera and UI extraction lives in
`world-simulation`; `worldrunner-render-scene` draws its plan.

- `RenderScene` owns validated geometry, materials, textures, optional terrain,
  and an optional environmental profile. No profile means unlit albedo plus
  emission, without lighting or grading. It does not resolve paths or load assets.
- `SceneResources` clones share texture and material tables. `with_materials`
  replaces materials and validates the complete result without copying textures.
  `try_into_tables` returns both original vectors only when both tables are
  uniquely owned, preserving table allocations and texture payload addresses.
  Otherwise it returns the resource value unchanged. Callers can append to the
  owned vectors and validate them again with `SceneResources::new`.
- `SceneTexture::Released` stands in for a texture whose source bytes were
  dropped. It holds a `SceneTextureDescriptor`: the texel format, extent and mip
  count of a texel grid; the block format, colour space, extent and mip count of a
  validated `DDS` container; or the format, size, mip count, preparation request and
  face order (+X, -X, +Y, -Y, +Z, -Z; face-major, finest mip first) of a specular
  cube. Every descriptor also records the exact source length in bytes. A
  descriptor is validated like the source it replaces, so a released table keeps
  dense texture handles, material channel admission and fade-threshold admission.
  `SceneResources::with_textures` swaps the texture table, shares the material
  table and validates the result. `logical_texture_bytes` returns the checked
  source-payload total of every texture, released or not. Adoption, append and
  replacement reject aggregate overflow; failed mutations preserve the table and
  total. Incremental updates account only for the changed textures, and the total
  query does not scan the table. `retained_texture_source_bytes` sums
  only the payload bytes that table value still reaches, so it is zero after every
  texture is released. Both are table arithmetic: another table value that shares
  or clones the sources keeps its own bytes, and neither number measures process
  memory. Operations that need source bytes report the texture as released.
  `worldrunner-render-scene` validates a table and converts it with
  `release_texture_sources`, because only its DDS reader can establish container facts.
- `SceneDirection` validates a unit vector quantized to integer micro-components.
  A scene sun points from a surface toward the light in right-handed Z-up
  coordinates: `[east, north, elevation]`. The direction type performs no basis
  conversion. JSON directions contain three integers, never a quaternion.
- `SceneLocalLight` validates an authored point source or spot cone. Position
  components are within ±8,000,000 mm for millimetre resolution in absolute
  `f32` metres. Range is 1 to 1,000,000 mm.
  Intensity, distance decay and specular scale are nonnegative, with maxima
  of 1000, 4 and 16 respectively (authored in millionths). Linear colour uses
  `SceneTint` (0 to 4 per channel). A spot points away from the emitter. Its
  inner and outer half-angles are strictly ordered within 0 to 90 degrees and
  its angular exponent is 0.000001 to 16. A set of up to 256 lights can be
  attached to a scene with effects. The scene plan does not extract simulation
  light components or load local lights from an external document.
- `world_schema::scene_vector_from_world`, `SceneTransform::from_world_schema`,
  and `SceneVertex::from_world_schema` share the checked basis change from schema
  Y-up XYZ to scene Z-up `(x, -z, y)`. Producers quantize units before crossing
  this boundary. Positions, normals, and quaternion axes must cross together.
- `DeclaredVertexFormat::skinned` selects one exclusive rigid or skinned layout. A packed skinned LOD names its skeleton and the number of joints it uses with `SceneMeshLod::with_skin_declaration`; influence lanes remain in its declared vertex bytes. Validation checks the declaration against the format and skeleton, rejects camera-facing billboards, and checks object pose joint counts. A mesh may mix rigid and skinned formats across separate LODs. Declared format, packed byte length and index closure are checked when a scene is validated and whenever a mesh is appended or replaced.
- `SceneMeshLod` optionally carries authored `[red, green]` UNORM8 byte pairs in vertex order.
  `with_vertex_colors_rg` requires exactly one pair per vertex and preserves both bytes.
  `vertex_colors_rg` returns `None` when no stream was supplied, independently of baked occlusion.

## CPU object picking

`RenderScene::pick(ScreenRay, objects, include)` tests world-space metre rays
against `(ObjectId, SceneObject)` placements referencing the scene's resident
mesh and material tables. `ObjectId` is the shared retained identity type.
The predicate can implement inclusion or exclusion sets without allocating a
query-specific object list. Nonfinite and zero-direction rays return `None`;
other directions are normalized, so `PickHit::distance_meters` is a distance
from the supplied origin. Camera screen rays start on the near plane.

Each mesh LOD caches its local bounds at construction. A query transforms the
LOD-zero bounds to a world AABB, rejects nonintersecting placements, then tests
indexed triangles with a double-precision ray in local space. It uses the same
affine model matrix as rasterization, including float unit conversion. Exact
distance ties choose the lowest `ObjectId`, then the lowest triangle index.
Single-sided materials reject back faces; LOD material slots override the
placement material. Misses return `None`.

This query uses undeformed LOD-zero geometry. It does not sample texture alpha,
shader wind, fade dithering, billboard replacements, terrain or water.
`SceneTransform` stores a signed linear basis in millionths and translation in
millimetres. After inverse-transforming the ray, the authored local winding
matches rasterization, which flips its front-face convention for mirrored
placements.

`RenderScene::pick` allocates no spatial index or per-query triangle storage. It
tests every included placement's bounds, so a ray that misses everything costs
O(objects). Callers that pick repeatedly against one placement set build a
`PickIndex::new(&scene, objects)` once and query it with
`RenderScene::pick_indexed(ray, &index, include)`. The index is a bounding-volume
hierarchy over the same world AABBs, with four placements per leaf, built by
median splits and about O(n log n) to construct. A query walks it with a fixed
64-entry stack and no allocation, visits the nearer child first, and skips a
subtree when the ray misses its box or the box begins beyond the best hit. The
distance comparison is strict and carries a 1e-9 relative margin, so exact ties
still resolve by `ObjectId` and triangle. `pick_indexed` returns exactly what
`pick` returns for the same objects, including exclusions, mirrored transforms,
sidedness and barycentrics. `include` is consulted only for placements whose
bounds the ray enters, so a complete miss never calls it. The index holds one
copy of each placement and its world bounds; a moved, added or removed placement
needs a new index, and an index must be queried with the scene it was built from.
`pick_indexed_measured` also returns a `PickWork` count of bounds tests (inner
nodes and placements).

The `measure_pick_cost` test prints timings for 1000 objects with 100 triangles
each, both all-hit bounds and all-rejected bounds, and the bounds-test counts of
both queries on a sparse scene (25 groups of 40 placements 1 km apart) for a full
miss, a localized hit and heavy overlap. It makes no machine-dependent timing
assertion. Typical counts: a full miss tests 1000 placements per placement and 1
bound through the index; a localized hit 1000 versus 29; 1000 coincident
placements 1000 versus 1511, because every placement is a candidate and the inner
nodes add tests, so overlap-heavy scenes gain nothing from the index.

## Terrain normal inputs

Terrain source texel columns and rows increase layer U and V without a vertical
flip. Normal channels decode as `2 * value - 1`. Appearance rotation is inverted
on each layer normal before blending into the common east/north material frame.
Page callbacks supply already-unrotated directions. See the public
[`LayerSample::normal`](../render-scene/src/terrain/pages/composition.rs) and
[`TerrainPageSource::sample`](../render-scene/src/terrain/pages/scene.rs) contracts
and the [terrain page contract](../../dev-docs/rendering/terrain-pages.md).

## Material scalar channels

`SceneMaterial::with_channels(SceneMaterialChannels)` selects `TextureChannel::R`,
`G`, `B` or `A` for roughness, metalness, ambient occlusion and self-illumination.
The default is G/B/R/R. Roughness and metalness share the roughness-metallic map;
the other two selectors address their respective maps. Scalar factors still
multiply the selected values. Translucency masks reinterpret selected metalness.

`SceneMaterial::with_emission_color(SceneEmissionColor::new([r, g, b])?)`
sets an independent linear RGB multiplier in millionths.
Each channel supports `0..=64_000_000` (0.0 to 64.0 linear); higher values return
`SceneValidationError::RangeViolation` naming the emission colour channel.
The colour multiplies the selected self-illumination sample in place of albedo.
If no emission map or packed emission lane is available, the mask is one and the
colour emits constantly without a texture. Call `material.without_emission_color()`
to clear the override. An absent colour restores mask times albedo, with no emission
if there is no mask. An explicit black override suppresses emission even under a
nonzero mask. Terrain palette materials reject emission colour with
`SceneValidationError::UnsupportedInput`.

Packed impostors use `SceneImpostor::with_material_channels` independently of
mesh sampling. Their default is R/G/G/R: roughness and metalness/translucency
from RT, then occlusion and emission from the ambient-occlusion map. Material-mode
impostors and fixed mesh LODs use `SceneMaterial::channels` instead. Decals reject
non-default material selectors with `UnsupportedMaterialChannels` and keep their
separate R/B roughness/metalness layout. Ordinary terrain palettes also reject
non-default selectors with that typed error and keep G/B sampling. Layered terrain
keeps its independent `TerrainLayerChannelMap` contract.

Scalars may share a stored channel, with their factors applied independently.
For example, R8 and BC4 can provide R for both roughness and metalness.
`TextureChannel::try_from(u32)` rejects indices outside 0..4 with
`InvalidTextureChannel`. Resource admission rejects absent stored channels with
`MissingTextureChannel`, including BC4's non-R lanes and BC5's B/A lanes. DDS
header parsing reads metadata without copying or decoding blocks; malformed scalar
map headers return `InvalidMaterialTextureFormat`. Scene closure also checks any
packed-impostor material used on a fixed mesh against its mesh-channel selectors.
Unsupported encoded container types remain the renderer's texture-admission errors.

## Reducible textures

`RenderScene::with_reducible_textures` declares the textures whose top mip levels
the renderer may drop at upload to fit adapter memory (GitHub #376). None is
reducible by default, so a texture keeps its authored chain until its producer
opts in. `SceneResources::reducible_textures` returns the declaration, which
survives placement edits and `with_textures`. Validation refuses a handle outside
the table, and refuses by name a declared handle that the scene also binds through
a consumer reading level 0 or the authored size: the environment cube and BRDF
table, the sky dome, celestial discs, water normal, flow and wind maps, material
wind fields, fade threshold textures, impostor relief and border maps, terrain
palette maps, layer sources and colorization. Impostor material atlas maps also
stay authored so dropping levels cannot invalidate their frame grid. UI overlay
textures are a separate dynamic table and never use scene handles.

## Material anisotropy

`SceneMaterial::with_anisotropy` accepts a validated `TextureAnisotropy` and applies
it to all resident material channels, including impostor auxiliary maps. The
default is 1. Construction accepts only 1, 2, 4, 8 and 16. Resident material
samplers use linear minification, magnification and mip filtering with repeat
wrapping regardless of per-texture `TextureSampler` settings. Materials with
equal levels share a sampler; shared textures do not force equal material levels.
Dynamic quads and sprites continue to use their texture filter/wrap settings
without anisotropy. `TerrainLayeredSource::anisotropy` selects the same validated
levels for source images; 1 preserves isotropic sampling bytes. Higher levels use
portable shader taps along the major footprint axis with explicit trilinear LOD,
bounded by the footprint ratio and authored level. Hardware source samplers stay
at 1 to avoid backend-dependent anisotropy. The same setting governs cached-page
reads, with at most 16 manual trilinear taps and per-tap gutter-safe page lookup.
See [texture sampling](../../dev-docs/rendering/2d.md#texture-sampling) for device
clamping and [terrain pages](../../dev-docs/rendering/terrain-pages.md) for the
terrain sampling limitations.

## Independent shadow light

`SceneEffects::with_shadow_direction(Some(direction))` selects a validated
`SceneDirection` toward the shadow light in scene Z-up coordinates. The default
is `None`, which follows `SceneSun::direction`. Passing `None` restores that
behavior. Direct irradiance, sky lighting and the celestial sun keep the direct
sun direction. Zero or non-unit integer directions return
`SceneValidationError::DirectionNotNormalized`; non-finite components cannot be
represented. Both hemispheres are supported, matching the lighting service.

## Screen-space reflections

The optional `SceneSsr` policy carries `enabled`, `max_steps`,
`thickness_millimeters`, `roughness_cutoff_micro` and `resolution_scale_micro`.
`SceneEffects::with_ssr` installs the validated policy; omitting it leaves
reflections off.

The HDR compositor traces the immutable after-opaque colour snapshot against
single-sample prepass depth and shading normals. A separate matching geometry
pass records material F0 and roughness, including metallic-roughness textures
and terrain blends. Reflections affect only the environment-specular lobe;
direct specular and diffuse ambient are unchanged. Reflection textures carry
premultiplied confidence and use up to six ceil-divided blur levels. No
temporal history is retained. This is a screen-space approximation with a
100-metre maximum ray length and no offscreen reflection data. Composition with
installed environment maps and water receivers is described in
[screen-space reflection composition](../../dev-docs/rendering/reflections.md).

## HDR post processing

The optional `SceneHdrPost` policy requires `adaptive_exposure`, `bloom`
and `fxaa_subpixel_micro`, with explicit null for disabled options. Callers
adopt it with `SceneEffects::with_hdr_post`. All nested quantities are required.
Adaptive exposure defines a 256-bin log2 luminance range in milli-stops, a
retained low/high percentile interval, middle-grey key, exposure bounds and
separate exponential approach rates per second. Rates use milli-units; exposure,
percentiles and key use millionths. Capture policies select fixed delta in
microseconds or an absolute fixed exposure. Fixed exposure bypasses adaptation.

Bloom defines linear threshold, fractional soft knee, intensity and one to eight
pyramid levels. Existing runtime `ScenePostStage::Bloom` selects knee 0.5 and five
levels. Only one bloom is accepted; duplicate controls and vignette fail
with typed errors. FXAA may be requested through `hdr_post` or `SceneAntiAlias`;
TAA and SMAA use `SceneAntiAlias` programmatically. Only one resolve is accepted. `SceneAntiAlias::Taa { history_micro, clip_scale_micro }` takes a history weight and a clip-box scale in micro-units (`clip_scale_micro` within `500_000..=2_000_000`, 1_000_000 by default through `SceneAntiAlias::taa`); TAA has no serialized field, only this programmatic setting. `render-scene` maps authored TAA to `PostResolve::Taa` with those values (history weight at most 0.99). Bloom and exposure precede the selected tone curve (Reinhard or
fitted ACES), followed by FXAA or SMAA when selected. MSAA can accompany either:
MSAA resolves HDR coverage before metering and the spatial resolve filters the
display-linear result.
Contrast and saturation remain unsupported.

`SceneAntiAlias::smaa(SceneSmaaPreset::Ultra)` selects SMAA 1x with luma edges.
`SceneSmaaSettings::{LOW, MEDIUM, HIGH, ULTRA}` provide the four presets;
`SceneAntiAlias::Smaa(settings)` accepts custom settings with
`SceneSmaaEdgeDetection::{Luma, Color}`. `threshold_micro` is in `1..=500_000`,
`max_search_steps` in `0..=112`, `max_search_steps_diag` is `None` or `0..=20`,
and `corner_rounding` is `None` or `0..=100`. Optional zero enables the feature
with zero steps or rounding; `None` disables it. `validate` returns
`SceneValidationError::RangeViolation` naming the field and its bounds.
Effects construction validates the same quantities before adopting the policy.
These integer scene types carry no GPU dependency. `render-scene` translates them
into the existing three-pass post resolve without automatic projection jitter.
There is no serialized SMAA field. CMAA2 is not exposed by `SceneAntiAlias`.

## Shared specular environment

`SceneEffects::with_environment` selects an optional `SceneEnvironment` by texture
handles. Its cube is `SceneTexture::SpecularCube`, using the existing
`SceneSpecularCube`: linear BC6H unsigned-float radiance with a complete mip chain,
or linear RGBA16Float radiance with an explicitly sized mip chain. Faces are
+X, -X, +Y, -Y, +Z, -Z, with finest-to-coarsest levels per face.

The split-sum LUT is a square, single-mip linear RG16Float or RGBA16Float texel
grid. RG stores A,B at x = view cosine, y = roughness. Its roughness and visibility
convention must match the scene. Consumers select water, reflection fallback, or
both, and must be enabled. Scene construction rejects missing handles, wrong
resource kinds, LUT formats and mismatched conventions with `SceneValidationError`.
`SceneEnvironment::new` defaults `specular_intensity_micro` to `1_000_000`.
The accepted range is `0..=64_000_000`; larger values return
`SceneValidationError::EnvironmentIntensity`. This linear multiplier scales only
the cube-derived lobe, once per selected consumer. Diffuse SH, direct light,
BRDF factors, scene-hit radiance and source payloads remain unchanged. Water
retains its independent per-body environment amplitude.
Retained settings updates replace or remove the environment without uploading the
scene again. Omitting it preserves the stock empty-environment rendering.

## Water surface sampling

`SceneWaterSettings::normal_anisotropy` uses `TextureAnisotropy`, accepting only
1, 2, 4, 8 or 16. `STOCK` selects 1. Enable `normal_mips` to use derivative-selected
normal sampling with the authored ratio. Without normal mips, the explicit
mip-zero bilinear path is unchanged. Water uses the scene's `direct_diffuse`
convention, including `SceneDirectDiffuse::LambertianPrepared` for prepared sun
colours. Per-body `sun_disk` controls remain independent of the scene surface disk.

`SceneSsao.receiver` selects nearest filtered-AO lookup by default, or a depth-aware four-tap gather. Both enum choices are valid with every supported kernel/filter pair. See [ambient occlusion](../../dev-docs/rendering/ambient-occlusion.md#full-resolution-receivers) for metre weighting and composition.

## Post-processing admission

`worldrunner_render_plan::post` owns `RenderScale`, `UpscaleMode`,
`UpscaleSettings`, `PostContractError` and `MAX_GAUSSIAN_RADIUS`. These CPU contracts
are shared with `render-post` without a GPU dependency or forwarding aliases.
`RenderScale::new` accepts integer millionths in `500_000..=1_000_000`;
`extent` rejects zero dimensions and rounds to nearest, with ties upward, using
64-bit integer arithmetic. `UpscaleSettings::validate` accepts absent RCAS or
finite sharpness in `0..=2` stops. The Gaussian support radius bound is 64 texels.
Admission failures use `UnsupportedProfile(&'static str)` or `EmptyExtent`.
The CPU-consumer integration tests cover the contracts, and `cargo xtask policy`
rejects GPU dependencies anywhere in this crate's transitive closure.

## World-space procedural triangles

- `world_procedural::WorldProceduralFrame::submit` appends a non-indexed triangle list and a material. Positions are right-handed, Z-up scene metres; convert authoring units and apply object transforms before submission.
  Each vertex carries straight RGBA8 (sRGB for RGB, linear for alpha) and two normalized `u16` UVs. The current untextured materials do not sample UVs.
  The list preserves submission order. Submit back to front when overlapping meshes need ordered alpha blending.
- A frame holds at most 262,144 vertices and 4,096 draws. Empty and incomplete triangle lists, non-finite positions, and non-positive or non-finite soft fade distances are rejected without changing the list.

## Native glTF

The `gltf` feature loads self-contained glTF 2.0 binary (`.glb`) assets on the CPU.
The loader expands indexed and non-indexed triangle strips and fans into triangle lists before generating normals and tangents. It preserves winding by swapping the first two corners of each odd-numbered strip triangle (counting from zero) and keeps the first vertex as the fan pivot. Points and lines remain unsupported.
`load_glb` borrows the input during parsing; `load_glb_path` reads a bounded file.
The returned asset owns its scene, node, camera, light, mesh, material, variant and decoded texture tables. `into_parts` transfers those tables, the authored default scene index and required extension list to the caller.
`GltfOptions::images` set to `GltfImages::Undecoded` skips decoding and mipmaps, for a caller that holds its own compressed copies. The asset then returns `undecoded_textures` in place of `textures`: each entry has the embedded PNG or JPEG bytes, the image index and the colour space of its use, and an image used both as colour and as data has two entries. `GltfUndecodedTexture::decode` produces what a default load would have. Only image headers are checked at load, `max_texture_bytes` limits the stored bytes instead of decoded ones, and images that no material uses are left out.
`GltfLimits` sets independent ceilings for encoded input, JSON bytes, nesting depth and total JSON items, top-level records, total primitives, decoded RGBA8 mip chains, vertices and indices.
`max_indices` counts explicit and generated indices across all primitives after expansion (12,000,000 by default). A strip or fan with `n` source indices (or `n` vertices when unindexed) contributes `3 * (n - 2)` indices.
The JSON preflight counts each value, array entry and object member, including extras and extensions.
It rejects reserved `serde_json` object keys after unescaping.
The loader discards `extras` of every JSON type before the typed parse.
JSON limits above 64 MiB, 1,800,000 items or 127 nested containers return `GltfError::InvalidLimits` before parsing.
The default byte limit is 32 MiB and the default item limit is 1,800,000.
A node with all three TRS fields takes 28 items before any names, links or other fields, so 60,000 such nodes fit with default options.
The scanner also enforces a combined 232 MiB estimate for encoded string data and parser scratch, object overhead and typed record storage; files can hit that limit before reaching the item ceiling.
The JSON allocation estimate also counts the value tree and its container capacities. Typed vectors are charged for old and new buffers coexisting during growth; the estimate does not account for that overlap in the JSON value tree or for serde's buffered copy of unknown extension payloads retained in the typed document.
The estimate targets less than one quarter of `i32::MAX` to leave room for those unmodeled allocations, the encoded GLB buffer itself and other loader allocations. It is not a peak-memory bound. No 32-bit target is built or tested here.
These ceilings do not make allocation failure recoverable: the JSON tree, typed records and decoder buffers allocate infallibly, so running out of memory inside the limits can abort the process.
Scene root lists and node child lists cannot exceed the number of nodes in the document.
The per-image scratch ceiling estimates temporary decoder memory from the pinned decoder sources, separately from the retained texture budget. It excludes JPEG decoder worker thread stacks.
Before PNG decoding, the loader validates pixel chunk order, palette and transparency metadata, and the CRCs of chunks it keeps. It checks that IDAT contains one complete zlib stream with a valid Adler-32 and the exact scanline byte count for the declared image, including Adam7 passes.
Indexed pixels outside the supplied palette return `GltfError::Image`, including in packed and Adam7 images.
PNG decoder panics are not contained.
Embedded images support still PNG and 8-bit one- or three-component Huffman DCT JPEG, including progressive JPEG with dimensions at most 65,528 pixels per axis. Other image MIME types return `GltfError::Unsupported`.
The JPEG preflight checks component selectors and table availability through the end marker and returns typed errors before decoding.
Progressive JPEGs with more than 128 scans return `GltfError::Unsupported`.
`catch_unwind` contains JPEG decoder panics in builds with `panic = "unwind"` and reports `GltfError::JpegDecoderPanic`.
A unit test drives the decode path with a panicking closure and checks the typed error.
The panic hook still runs and the default hook prints the panic; that is how `catch_unwind` behaves, and no test observes the hook itself.
Programs that depend on this crate with `gltf` enabled inherit the exact `gltf`, `png` and `jpeg-decoder` version pins. Source validation and scratch estimates depend on those implementations.
Enabling `gltf` also enables `serde_json/float_roundtrip` for the whole build, so stock conversion receives the parsed factors at their `f64` precision.
`jpeg-decoder` can accept an early JPEG end marker in a truncated scan and fill missing blocks while returning the full image dimensions. This affects pixel fidelity and stays within the same dimension and allocation checks.
Vertex attributes, instance transforms and primitive indices support sparse accessors. Packed replacements override a packed or interleaved attribute stream or a packed index stream. Omit the base `bufferView` and `byteOffset` to start from zeros.
Replacement slots must be strictly increasing unsigned 8-, 16- or 32-bit indices within the accessor. Both replacement views must be tightly packed and omit `target`.
Before decoding images the loader checks sparse ranges and slot order, even for unused accessors. `GltfLimits::max_sparse_entries` defaults to 12,000,000 replacements per file, counting shared data once per accessor. The vertex and index limits still charge the full logical streams.

List `KHR_mesh_quantization` in both `extensionsUsed` and `extensionsRequired` to use the additional vertex formats. `POSITION` and `TEXCOORD_n` can use signed or unsigned bytes or shorts, raw or normalized. `NORMAL` and `TANGENT` can use normalized signed bytes or shorts. Colour and index formats stay unchanged.
Raw integers keep their numeric values. Normalized components divide by the largest positive value of their type, clamping signed results at −1. For example, a normalized signed byte of −128 decodes to −1, and a raw byte of 64 decodes to 64.
Use node transforms for position scale and offset and `KHR_texture_transform` for UV scale and offset. The loader never infers a transform from accessor bounds. Material variants use the same decoded UV sets as the base material.
Keep vertex accessor offsets and strides aligned to four bytes. For example, a byte `VEC3` needs a stride of at least four bytes in its base view. Sparse replacements still use three bytes each.

The loader bakes a static morph pose for each mesh. Mesh weights default to zero. A node's weights replace the entire mesh weight list and may be negative or greater than one. Every primitive in a mesh must have the same number of targets. Supply one finite weight per target when specifying a list.
Each target supplies `VEC3` deltas for existing `POSITION`, `NORMAL` or `TANGENT` attributes. Position targets require ordered, finite `min` and `max` triples. Deltas may be sparse. With `KHR_mesh_quantization`, signed bytes and shorts can encode deltas; direction deltas must be normalized. The loader sums weighted deltas in authored space before packing positions to millimetres, computing bounds or generating missing frames. It normalizes affected directions and preserves the tangent sign.

`asset.meshes()` starts with one default pose per source mesh in file order. Distinct node overrides append unnamed meshes in first-use order. Equal weight lists on the same source share geometry. Use `node.mesh` or the placement iterators to find the posed mesh for stock conversion. Instances of a node share its pose and retain their independent transforms.
`max_meshes`, `max_primitives`, `max_vertices`, `max_indices` and `max_variant_bindings` include every distinct pose. `max_morph_deltas` defaults to 12,000,000 logical XYZ rows across poses, counting each target attribute even when sparse or weighted by zero. A three-vertex target with position and normal deltas costs six rows per pose. Animation playback and skinning remain unsupported.

Application-specific vertex attributes beginning with `_` are ignored after checking their accessor indices.
Multiple buffers are unsupported; raising `max_buffers` above one has no effect.
Animated PNG and lossless, arithmetic-coded, differential, hierarchical, 12-bit non-baseline JPEG, and JPEG with zero height or a component count other than one or three return `GltfError::Unsupported`.
A 12-bit baseline JPEG is malformed and returns `GltfError::Image`.
Optional Draco, meshopt and Basis Universal are unsupported even with fallbacks.
The loader accepts `asset.version` of `2.<minor>` when `asset.minVersion` is absent or `2.0`.
The loader accepts required and optional `KHR_materials_variants`. `asset.variants()` and `parts.variants()` list names in file order. Select by index: `asset.material(primitive.material_for_variant(Some(index)))` resolves one primitive without changing other instances. An absent or unmapped selection uses the primitive's original material, including the implicit default. Ordinary scene traversal always uses that original material.
`primitive.variant_mappings()` lists sparse `(variant, material)` pairs in variant order. A variant may select a different material on each primitive, but can occur only once per primitive. Both indices must be in range. `GltfLimits` defaults to 8,192 names (`max_variants`) and 100,000 references across all primitives (`max_variant_bindings`).
The loader retains the effective UV sets of all choices. Each primitive may add up to 16 higher UV sets beyond those retained for its base material. Pass the selected material to `into_stock_with_losses` to bake its UV mapping and regenerate tangent frames when needed.

Required and optional `KHR_materials_volume` populate `material.extensions.volume`. `GltfVolume` keeps the authored thickness factor (default zero), attenuation colour (default white) and attenuation distance (`None` for infinite). The green channel of the linear thickness texture multiplies the factor. The binding retains its sampler and `KHR_texture_transform`, and its effective UV set must exist even at zero thickness.

Authored material factors must be finite as `f32` and in range for their fields, including supported material extensions and texture transforms.
Both stock conversions also check the current values they use, including caller edits, and name invalid factors in `StockConversionError`. Each core `emissiveFactor` component is in `0..=1`. `KHR_materials_emissive_strength` supplies a separate nonnegative multiplier.

- `GltfSpace::Authored` gives right-handed Y-up positions, bounds and transform translations in metres.
- `GltfSpace::EngineScene` gives right-handed Z-up positions, bounds and transform translations in millimetres using `(x, -z, y)`.
  Both spaces round source metres to whole millimetres in `f64` before permuting axes and store the result in the packed `SceneMesh`.
  `collapsed_after_rounding()` and `reversed_after_rounding()` count triangles that were non-degenerate before rounding. The counts do not drop triangles or reject a load.
  A node can specify a matrix or TRS fields. The authored rotation quaternion must have length one within an absolute tolerance of `1e-4`.
  Transforms are affine; input last-row roundoff within `1e-6` is snapped to `(0, 0, 0, 1)`.
- `GltfAsset::cameras()` and `GltfAssetParts::cameras()` expose all camera definitions in file order.
  `GltfNode::camera` indexes this table. Nodes can share a camera and each supplies its own world transform.
  A node may also carry a mesh. Use `scene_nodes` to find camera nodes in the selected scene.
  Clipping distances and orthographic magnifications use metres in `Authored` and millimetres in `EngineScene`.
  Perspective `yfov` stays in radians. An omitted aspect ratio or far plane remains `None`.
  The loader rejects invalid projection ranges and lengths that overflow in the selected space.
- UVs and unit tangent frames are dimensionless. The raw UV streams use full precision; stock mesh UVs and tangent lanes use micro-units.
  Authored normals and tangents must form usable directions after quantization. A non-finite frame lane, invalid tangent sign, zero normal, zero tangent or parallel tangent is a typed load error with the mesh, primitive and vertex indices.
  If a primitive omits `NORMAL`, the loader checks the tangent accessor structure, ignores its payload and generates flat normals. Zero-area faces return an error with the mesh, primitive and triangle indices.
  Generated tangents assign handedness per corner before averaging, using derivatives computed in `f64` from the normal texture's mapped UV edges before stock UV quantization.
  The corner tangent `T_corner` is `+dP/dU` projected onto the normal plane and normalized. A nonzero computed handedness dot product sets W to the sign of `dot(cross(N, T_corner), -dP/dV)`.
  If the projected tangent cannot be normalized, the corner uses an orthonormal fallback direction and still uses the computed `dP/dV` to determine handedness.
  A zero computed handedness dot product gives the corner W = -1 and keeps its direction, whether projected or fallback.
  A corner joins a group at its vertex if it has the same W as the group's first corner and its direction is within five degrees of that first corner's direction.
  Each group keeps its W and stores the normalized area-weighted sum of its tangent directions, or the first corner's direction if the sum cannot be normalized.
  Triangles with collinear source UVs or a singular UV mapping contribute no area to those groups. The loader checks collinearity on the original UVs before rounding edge differences.
  Each such triangle uses one W. Each corner votes once for each W present among its groups with UV derivatives. The more common W wins, with W = -1 on a tie.
  A corner uses the matching group with the lexicographically smallest normalized tangent in source space. If none matches, it uses an orthonormal fallback with the triangle's W. The fallback can share a vertex with another fallback of the same W and never votes on later triangles.
  An unreferenced vertex uses the orthonormal fallback with W = -1.
  The stored bitangent `cross(N, T) * W` need not point toward decreasing V for every triangle contributing to the average. This basis differs from MikkTSpace.
  Generated and regenerated frames must pass the scene frame check after quantization.
  `tangents_generated()` reports the loader's choice. Strict conversion rejects a generated basis for a normal map; lossy conversion reports `StockLoss::GeneratedTangents`.
  With a normal map, any UV rotation (including quarter turns) or UV-set change replaces authored tangents. Strict conversion rejects that change; lossy conversion reports `StockLoss::RegeneratedTangents`.
  Offsets and nonzero diagonal scales preserve authored frames. Negative U flips the tangent; a negative determinant flips handedness.
  Without an active normal texture, stock conversion leaves tangents untouched.
  A normal texture with zero scale still appears in the raw material but does not drive tangent generation or stock UV and sampler checks.
- `stock_primitive(mesh_index, primitive_index)` resolves the material and white fallback inside the asset and returns a copied stock mesh and an owned material.
  The material's texture handles still index the asset's texture table. When combining different assets, rebase those handles to the combined table.
  To move the mesh, use `into_parts` and `parts.take_stock_primitive(mesh_index, primitive_index)`.
  `GltfPrimitive::into_stock` uses a caller-supplied material override.
  Read the unconverted mesh and vertex streams with `mesh()`, `positions()`, `uv0()`, `uv1()`, `uv_set()` and `colors()`. Use `into_mesh()` to take the mesh without material conversion.
- `required_extensions()` returns the file’s required extension list, including after `into_parts`.
- An occlusion strength that rounds to zero millionths omits the binding. A strength that rounds to one uses the sample unchanged. Lossy conversion uses full strength for intermediate values because stock does not blend from white toward the sample.
- `GltfPrimitive::into_stock_with_losses` reports each omitted or approximated feature and slot as `StockLoss`. `GltfPrimitive::into_stock_lossy` reports the same slots as strings.
  Lossy conversion clamps out-of-range normal scales and makes masks with cutoffs above one fully transparent, reporting each adjustment separately.
  Stock multiplies `emissiveFactor` by `emissiveStrength` and stores the effective RGB in millionths. A nonzero result without a texture produces constant emission. A result that rounds to zero omits emission.
  `StockLoss::ColoredEmission` and `StockLoss::UntexturedEmission` were removed because stock supports coloured and constant emission.
  `StockLoss::TexturedEmission` at `emissiveTexture` means lossy conversion uses only the texture's decoded red channel as a scalar mask for the effective RGB, discarding the green and blue texture channels.
  `StockLoss::ClampedEmission` at `emissiveStrength` means at least one effective channel exceeded 64.0 and lossy conversion capped it at 64.0.
  Both losses can apply to the same material. Strict conversion rejects active textured emission and effective channels above 64.0.
  Lossy conversion still returns `StockConversionError` for blend, incompatible UV mappings across active stock slots and invalid geometry. A failure during tangent regeneration or application carries the typed loader error.
- `SceneMaterial::try_map_stock_textures` remaps the albedo, normal, roughness/metallic, occlusion and emission handles without rebuilding the material. The GLB viewer uses these slots after conversion to keep only the mip chains its selected scene needs. Auxiliary texture bindings on other scene materials are outside this mapping.
- Decoded texture entries do not carry samplers. Each texture binding carries its sampler.
  Stock sampling uses repeat, linear magnification and trilinear minification.
- `lights()` returns the `KHR_lights_punctual` table in file order on the asset and its owned parts, including unused lights. The JSON scan enforces `max_lights` (8,192 by default).
  `GltfNode::light` indexes that table independently of the mesh. Use the node's world transform for the pose. Multiple nodes may share a definition.
  Point and spot ranges use the selected distance unit. Linear RGB, intensity (lux for directional, candela for point and spot) and spot half-angles in radians remain unchanged. The loader does not submit lights for rendering.
- `nodes()` and `worlds()` return read-only slices after `into_parts`. `scenes()` and `default_scene()` provide read-only access to the authored scene table and default index, including after `into_parts`. `scene_instances` walks that scene’s roots and descendants. `instances` walks all nodes in file order, including orphans.
- For `EXT_mesh_gpu_instancing`, both iterators visit each placement in accessor order and each primitive in mesh order. They reuse the mesh and material. The placement matrix is `node_world * translation * rotation * scale` in the selected coordinate space. Children inherit the node world once. The loader adds no nodes or extra uninstanced copy.
  After `into_parts`, use `mesh_placements()` or `scene_mesh_placements(scene)` for `(mesh_index, world)` pairs before moving the meshes.
- An instanced node needs a mesh and at least one attribute. Translation and scale use float `VEC3` accessors. Rotation uses float or normalized signed byte or short `VEC4` quaternions. Missing components default to zero translation, identity rotation and unit scale. All streams, including custom `_` attributes, must reference valid accessors with the same count. Custom data does not affect the transforms.
  `GltfLimits::max_mesh_instances` defaults to 100,000 placements across instanced nodes. Each node consumes its own count even if it shares accessors with another node or belongs to no scene.

`gltf-check <directory>` reports load and stock conversion results and exits nonzero on load failure, including when no GLBs are found. Add `--require-strict` to also fail if any primitive fails strict conversion.

### Strict stock checks

Strict conversion assumes the renderer’s default ambient-only occlusion policy.
Stock stores numeric factors in millionths. Range checks use values before rounding, and the mask coverage check compares authored coverage with rounded stock coverage. Occlusion compares rounded strength with zero and one, so `0.99999994` passes strict. Effective emissive channels are rounded before testing zero; IOR, specular factor and colour, transmission, volume thickness, clearcoat and sheen colour are also compared after rounding. An omitted sampler filter selects the stock default, the mask check covers the texel alphas rather than filtered samples, and the strict tangent check verifies the tangents the file authored rather than the ones an exporter computed.

Both stock conversions validate current factors, including caller edits, before rounding. Invalid values return `StockConversionError` naming the field:

- Base colour (including alpha), roughness, metallic, occlusion strength, emissive colour, specular factor, transmission, clearcoat and sheen colour must be finite and in `0..=1`.
- Emissive strength, specular colour and volume thickness must be finite and nonnegative.
- Each attenuation colour channel must be in `0..=1`. An explicit attenuation distance must remain finite and positive as `f32`.
- IOR must be finite and either zero or at least one.
- Mask alpha cutoff must be finite and nonnegative; strict also rejects a cutoff above one.
- Normal scale must be finite; strict also rejects values outside `0..=4`.
- Offset, scale and rotation must be finite on each texture binding the conversion uses. The error names the binding and the transform field.

Separately, the strict entry points return `StockConversionError` for these conditions, where applicable:

- The requested mesh or primitive index does not exist (indexed conversion only).
- The primitive’s material is absent from the asset tables (asset-based entry points only).
- The alpha mode is blend.
- There is no base-colour texture and no white albedo handle was supplied.
- Stock rounding changes mask coverage for any possible RGBA8 base-colour texel alpha (only opaque alpha when untextured).
- A nonzero scale on a bound normal texture rounds to zero.
- Active stock texture slots use different UV sets or transforms.
- The selected UV stream is missing.
- The selected UV stream count differs from the mesh vertex count.
- A transformed UV is non-finite or cannot be stored in stock micro-units.
- A mirrored tangent cannot be stored in stock micro-units.
- The primitive has non-white vertex colours.
- An active texture binding uses a sampler other than repeat, trilinear minification and linear magnification (including omitted filter defaults).
- A bound occlusion texture has rounded strength strictly between zero and one.
- An emissive texture is active.
- A double-sided material has an active normal texture.
- A normal texture would use a generated tangent basis instead of tangents authored in the file. Strict does not check the authoring algorithm.
- The UV mapping of an active normal texture would require replacing authored tangents.
- `KHR_materials_clearcoat` has a positive factor.
- An effective emissive channel (factor times strength) exceeds 64.0. The error names `emissiveStrength`.
- `KHR_materials_ior` specifies an IOR other than 1.5.
- `KHR_materials_sheen` has a positive colour component.
- `KHR_materials_specular` has a non-unit factor or colour component, or specifies a texture.
- `KHR_materials_transmission` has a positive factor.
- `KHR_materials_volume` has positive thickness after rounding. Lossy conversion reports `StockLoss::Extension { slot: "KHR_materials_volume" }`. At zero rounded thickness, the texture and attenuation cause no stock loss.
- The material declares an unrecognized extension, including an optional one.
