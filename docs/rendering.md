# Rendering features

The renderer is built on [wgpu](https://wgpu.rs) and runs on Vulkan, Metal and DX12. A game never talks to the GPU directly. It describes what to draw, either as native world state that the engine extracts each frame (2D) or as a `RenderScene` (3D), and the renderer validates the description before allocating anything. An unsupported or out-of-range setting fails with a typed error at that point, before the first frame.

Each section below links to the developer page with the exact contract, for when you need units, ranges or ordering guarantees.

## 2D: sprites, tiles and UI

2D games draw from the native world. Each frame, the engine extracts sprites, tiles, UI text and the active camera, and draws them in the scene's color target.

- **Sprites and tiles** take a texture region, pivot, pixels-per-unit, linear RGBA tint, flips and a sorting layer and order. Sorting is stable: equal keys keep their submission order. Screen-space UI draws after world sprites with its own sorting.
- **Cameras** are orthographic. The enabled camera with the highest depth is drawn. Solid Color and Skybox clear to the background color, including alpha; a skybox material is not drawn. Depth Only and Nothing need a camera below them and are rejected.
- **Texture sampling** is set per texture: point, bilinear or trilinear filtering, and repeat, clamp or mirror wrapping on each axis independently.
- **Lit sprites** use global 2D lights that multiply sprite color per sorting layer, following URP's behavior for global lights. Point, spot and freeform lights and 2D shadows are not implemented.
- **UI text** is laid out natively from a Canvas and RectTransforms, rasterized from a TrueType font the game supplies, and drawn as sprites.
- **Pixel-art upscaling** for a game that draws a finished low-resolution screen: `XbrUpscale` in `worldrunner-render-post` scales an `Rgba8Unorm` texture by a whole factor from 2 to 6 with Hyllian's xBR-lv2 rules, which smooth diagonal and curved edges and leave flat areas unchanged. It is a compute pass: write `XbrUpscale::uniform_bytes` for an `XbrFrame` (source extent, factor, row order) to a 16-byte uniform buffer, bind the source texture and an `Rgba8Unorm` storage texture `factor` times larger, and call `record`. Then draw the result to the window with a nearest copy. Source alpha is ignored and the output is opaque. `xbr_scale` computes the same pixels on the CPU, byte for byte, for tests and offline use.

Contracts: [native sprites](../dev-docs/simulation/sprites.md), [2D textures and lighting](../dev-docs/rendering/2d.md), [UI layout and text](../dev-docs/simulation/ui.md).

## 3D scenes

A `RenderScene` holds meshes, materials, textures, object placements, optional terrain and an optional lighting environment. Scene coordinates are right-handed and Z-up, authored in integer millimetres.

- **Materials** are metallic-roughness, opaque, alpha-masked or blended, with optional baked or vertex ambient occlusion, tint, wind animation and thin-surface transmission.
- **Meshes** can have several LOD levels with distance ceilings, and any level can be a camera-facing billboard card. Objects can be added, moved, hidden and removed every frame without re-uploading the scene.
- **Terrain** is a rectangular heightfield with material layers blended by terrain weights. This layer blending is separate from mesh alpha blending. Large terrains can stream adaptive material pages based on screen-space detail.
- **Local lights** are point and spot sources with linear RGB radiance, finite range, and 32-bit receiver masks.
- **Shadows** come from one directional light with one to four cascades, as fixed coverage boxes or camera-distance splits. Far cascades can refresh less often than the near one to save GPU time.
- **Water** bodies are rectangles, basin heightfields or authored meshes, with refraction, absorption, animated or texture-driven normals and flow, and environment reflections.
- **Sky** can be a procedural gradient with a sun disc, or an equirectangular dome texture, plus textured discs and meshes for moons and planets. Height fog applies to geometry, sky and water.
- **Image-based lighting** prefilters an environment cube map and a BRDF lookup table on the GPU for reflections.

Contracts: [scene materials and water](../dev-docs/rendering/scene-materials.md), [terrain material pages](../dev-docs/rendering/terrain-pages.md), [atmosphere and fog](../dev-docs/rendering/atmosphere.md), and the [render-scene README](../crates/render-scene/README.md) for LOD, instance editing and shadows.

### Blended meshes

Use `SceneAlphaMode::Blend(SceneBlend::new(kind))` for translucent 3D meshes.
The renderer blends in linear scene colour using the product of texture alpha and the material's alpha factor, clamped to [0, 1].
Instance tint multiplies the base RGB per channel and does not change alpha. Zero RGB tint alone does not suppress an opt-in depth write.
`Straight` and `Premultiplied` both composite over the destination; the latter multiplies the lit RGB by alpha in the shader, so both take straight-alpha textures.
`Additive` adds the alpha-weighted light to the background and leaves destination alpha unchanged.
Fog attenuates additive light without adding fog colour per layer.
Scene validation refuses `SceneAlphaMode::Blend` on terrain surfaces with `SceneValidationError::TerrainBlendMaterial` and on celestial meshes with `SceneValidationError::CelestialBlendMaterial`.
The fixed-function blend sum can overflow the half-float scene target.
With MSAA, hardware resolves the scene colour without a per-sample cap.
HDR post shaders cap positive overflow at 65,504 when they first read the resolved colour (or the stored colour at one sample), before using it for filtering, metering or temporal accumulation.
The `QuarterTexelAfterAverage` Gaussian bloom reduction uses four additional texel loads per sample at the first reduction to check for overflow, even when none is present. The explicit-tap reduction caps the samples it already loads.
Gaussian bloom uses half-float intermediates, which can still overflow with large tints or weights.

The stock alpha pass draws after opaque and masked meshes, their snapshots, water, and the reflections of those surfaces.
Reflections use depth captured before mesh alpha; the post-water depth available to later consumers includes opt-in mesh depth writes.
Set `RendererConfiguration::mesh_alpha` before loading a scene with stock blended meshes.
For a retained scene, use `SceneEffects::with_mesh_alpha(true)`; changing the setting rebuilds the configuration.
A stock blended placement without the capability returns `FrameError::MeshAlphaNotConfigured`.
When screen-space reflections are enabled, the configured capability costs three single-sample `R32Float` textures at the internal render extent, or 12 bytes per render pixel.
The raw `FrameRenderer` is unbudgeted.
A depth-writing blended surface writes depth and no velocity. Temporal anti-aliasing and temporal upscaling reproject with that surface’s depth and the motion of what is behind it. The SSR-only pre-alpha snapshot is resolved linear depth and does not preserve the device depth or MSAA sample identity that temporal motion selection needs.
Blends use material ambient occlusion and compute shadow receiver gradients at their own surface.
The shadow fit uses whole-mesh bounds, so a non-casting blended slot can widen the fit of a mesh with other shadow-casting slots.
Each frame it sorts objects back to front by the camera-space depth of each transformed bounds centre, breaking ties by the retained object slot.
Skinned blended meshes sort by their bind-pose bounds.
Intersecting meshes and triangles within one mesh are not sorted individually.
Blends test against the scene depth, do not enter the depth/normal prepass, and default to no forward depth write and no casting shadows.
Set `SceneBlend::depth_write` or `SceneBlend::cast_shadows` to opt in; shadow casting uses solid geometric coverage and also requires an object that casts shadows.
Use the material's existing `double_sided` setting when the surface must be visible from both sides.

### Local lights

A lit `RenderScene` accepts up to 256 point and spot lights. Positions and ranges
are authored in millimetres, and lighting is evaluated in metres. Local lights
use the stock forward diffuse and GGX specular BRDF for opaque, alpha-masked and blended
meshes, including cards, skinned meshes and terrain. Each light scales its own
specular lobe. Water, native 2D draws and custom shader programs do not receive
these lights. Local lights cast no shadows. Foliage back-scattering and
thin-surface transmission still use only the sun.

Light and receiver positions use absolute `f32` metres. Each authored light
position component must lie within ±8,000,000 mm (8 km), where adjacent `f32`
values are at most 0.489 mm apart. A receiver within the maximum 1 km light
range can be up to 9 km from the origin on each axis, where spacing reaches
0.977 mm. These are coordinate spacing limits; transforms and interpolation
also contribute error. Use coordinates close to the origin for sub-millimetre
lighting detail.

A mesh receives a light only when their 32-bit masks intersect. Meshes default
to all bits, and terrain always receives all layers. A zero light mask or zero
intensity disables the light. Zero sun and ambient irradiance are valid; use a
black sky and no nonblack environment illumination for local lighting alone.

Distance attenuation is `max(1 - (d / range)^4, 0)^2 * max(d, 0.0001)^(-decay)`.
Spots also multiply by a cone weight that is 1 inside the inner half-angle and
0 at and beyond the outer half-angle. Between them, the shader linearly blends
in unit-vector chord distance (`2 * sin(angle / 2)`) and raises the result to
the authored angular exponent. At the light's exact position the surface
contribution is zero because the incoming direction is undefined.

Before the stock mesh, card and terrain forward paths store scene colour, they
cap the largest absolute RGB component at 65,504, the largest finite
`Rgba16Float` channel value. The limit applies to the combined colour,
including sun and local lights, after fog and any shader-side exposure. The
shader scales all three channels by the same factor to preserve their ratios.
Alpha is unchanged.

The CPU bins light range bounds on each world axis into 32 slabs. A fragment
intersects the three candidate bitsets for its world position, then checks
mask, exact range and cone before evaluating the BRDF. The grid does not
change as objects, skinning and the camera move. No intersecting light is
silently dropped. If all 256 ranges overlap or slabs are very coarse, a
fragment can still check all of them.

## Frame profiles and post-processing

A renderer is built with one frame profile. Every profile renders 16-bit float radiance with 1x, 2x, 4x or 8x MSAA, then runs a post chain before writing the display image; the profiles differ in sample count, tone curve and upscaling. A frame that already holds display values, such as unlit 2D or a game that draws its own finished screen, uses `ToneMap::Clamp`, which shows the radiance unchanged up to 1. The post chain offers:

- **Exposure**: fixed, or adaptive from a luminance histogram with separate rates for brightening and darkening. Capture modes can fix the exposure or the time step so output is reproducible.
- **Bloom**: a threshold with a soft knee, up to eight pyramid levels, using either a tent-filter pyramid or a separable Gaussian pyramid.
- **Tone mapping**: Reinhard, Filmic, AcesFitted, or Clamp for no curve.
- **FXAA** and **SMAA 1x**, which can be combined with MSAA. See [choosing antialiasing](#choosing-antialiasing).
- **Upscaling**: render at 50% to 100% of the output size and reconstruct with FSR 1 EASU or bilinear filtering, with optional RCAS sharpening.
- **SSAO**: hemisphere or spiral sampling with a depth-aware filter. It darkens ambient light only.
- **Screen-space reflections** on opaque surfaces and water, blended with the environment reflection by confidence and roughness.

`SceneHdrPost::grading` supports a linear color scale, per-channel display powers, and an optional vignette that tints and darkens the image. Omitting grading leaves the color unchanged by this stage. The legacy `ScenePostStage::Vignette` entry is rejected with `FrameError::UnsupportedEffect("post-processing")`.

### Choosing antialiasing

One `AntiAliasing` value holds the choice: an `MsaaSamples` count (`X1`, `X2`, `X4` or `X8`) and a `PostResolve` (`None`, `Fxaa`, `Smaa`, `Cmaa2` or `Taa`) and optional CAS sharpening. Pass it to `FrameRenderer::hdr_antialiased`.

| Choice | Cost | What it smooths |
| --- | --- | --- |
| MSAA | Memory and fill rate grow with the count. | Geometry edges, using coverage samples. Shader aliasing and thin alpha-tested detail stay. |
| FXAA | One full-screen pass after tone mapping, reading an `Rgba16Float` intermediate (8 bytes a texel per frame slot). | Edges by contrast, including shader and texture aliasing, with some softening. |
| SMAA 1x | Three full-screen passes after tone mapping, plus two small intermediate targets. | Edges by contrast, blended by the shape of the edge. Near-horizontal, near-vertical and diagonal lines come out cleaner and thin lines stay crisper than with FXAA. |
| CMAA2 | A buffer clear, three compute passes and one full-screen pass after tone mapping, plus about 32 MB of storage at 1080p. | Edges by contrast, blended by shape, with extra care for text and thin detail. Needs compute shaders. |
| TAA | One full-screen pass and one texture copy before exposure metering, one `Rgba16Float` history texture, sub-pixel camera jitter and a depth contract (see [Temporal antialiasing](#temporal-antialiasing)). | Accumulates many jittered frames, so it smooths geometry, shader and texture aliasing and thin lines over time. Moving objects soften and can ghost slightly. |
| CAS (sharpening) | One full-screen pass after the resolve, with an `Rgba16Float` intermediate. Active FXAA followed by CAS and spatial upscaling reuses the tone target. About 0.4 to 0.5 ms at 1920x1080 on a Radeon 780M. | Nothing is smoothed. It restores local contrast that FXAA, SMAA or a soft texture filter removed. |

MSAA 4x with no post resolve is the usual starting point. Add FXAA when the scene has specular or alpha-tested aliasing that coverage samples do not reach. 1x and 4x work on every adapter. 2x and 8x depend on the adapter and format: a count the adapter cannot render for `Rgba16Float` color and `Depth32Float` depth fails with `PostError::SampleCount` before any target is allocated. It is never reduced to a nearby count. Mesa lavapipe supports 1x, 4x and 8x and rejects 2x.

Prefer SMAA over FXAA when the image is dominated by long high-contrast edges (UI-like geometry, wireframe, fences, power lines, text in the world) and the extra passes fit the frame budget. SMAA reads clean stair-step shapes, so it works best on the geometry edges that remain after MSAA, or with no MSAA at all. It does not smooth texture or shader aliasing inside a surface, and it leaves a perfectly straight axis-aligned edge alone because there is no stair step to resolve. FXAA is cheaper and touches more of the image, which suits noisy specular detail. Use `PostResolve::smaa(SmaaPreset::Medium)` as a starting point. `High` adds diagonal and corner handling and `Ultra` searches further and lowers the edge threshold. `SmaaSettings` exposes the threshold, search distances, corner rounding and luma or color edge detection for custom tuning.

Choose CMAA2 (`PostResolve::cmaa2(Cmaa2Preset::High)`) when the scene mixes long edges with text or thin detail that must stay crisp and the adapter runs compute shaders. It is a port of Intel's CMAA2 2.3 single-sample path and works on the image after tone mapping, like FXAA and SMAA. The four presets differ only in the edge threshold (0.15, 0.10, 0.07 and 0.05, with `High` the default), and `Cmaa2Settings::with_extra_sharpness` keeps more small detail. On a Radeon 780M at 1920x1080 the CMAA2 passes took about 3.5 ms, SMAA 1.9 to 2.4 ms and FXAA 1.1 ms, so it is the most expensive of the three. Its MSAA path is not ported; the post chain receives the resolved image, so that path is not needed here. The shader is Apache-2.0 licensed; see the [post crate README](../crates/render-post/README.md#cmaa2) for the deviations and the license.

FXAA, SMAA and CMAA2 are alternatives, because `resolve` holds one choice. If the scene effects already author a resolve, leave the descriptor's `resolve` at `None`; setting both is rejected. `PostResolve::taa` is a fourth alternative and is described below.

Retained HDR scenes can select `SceneAntiAlias::smaa(SceneSmaaPreset::Ultra)`
through their effects without a frame-profile override. The four scene presets
map exactly to `SmaaSettings::{LOW, MEDIUM, HIGH, ULTRA}` and default to luma
edges. For color edges or custom parameters use
`SceneAntiAlias::Smaa(SceneSmaaSettings { edge_detection: SceneSmaaEdgeDetection::Color, ..SceneSmaaSettings::ULTRA })`.
Threshold is authored in millionths (`1..=500_000`); horizontal/vertical search
steps are `0..=112`, optional diagonal steps `0..=20`, and optional corner
rounding `0..=100`. `None` skips a feature, while `Some(0)` keeps it enabled.
Out-of-range settings fail effects construction with a field-specific
`SceneValidationError::RangeViolation`. SMAA selects no automatic jitter and runs
`smaa_edges`, `smaa_weights` and `smaa_blend`, each with its own timing identity.
The programmatic scene policy has no JSON field. CMAA2 currently requires the
post descriptor; it is not a `SceneAntiAlias` variant.

Contrast adaptive sharpening is a separate setting, `AntiAliasing::sharpen`, and works with any resolve: `AntiAliasing::new(MsaaSamples::X4, PostResolve::fxaa(1.0, FxaaQuality::default())).with_sharpen(CasSettings::new(0.5))`. It is AMD FidelityFX CAS in its no-scaling form. For each pixel it compares the pixel with its four neighbours and sharpens where there is headroom to black and white, so flat areas and edges that already reach black or white are left alone. `sharpness` runs from 0 (the reference default, least ringing, still sharpens) to 1 (strongest). It is off by default and then costs nothing. Use it after FXAA or SMAA, which soften fine detail, or at native resolution when the image looks soft. It runs at the render extent before any upscale. RCAS, the sharpening pass of the FSR 1 upscale, is a different stage: it runs at the output extent after reconstruction, is set with `UpscaleSettings::sharpness` in stops and exists only when an upscale is configured. Use RCAS to recover detail lost by upscaling and CAS to offset the softness of the antialiasing resolve. Both can be on, but check that the combination does not over-sharpen.

### Temporal antialiasing

`PostResolve::taa(0.9)` or `PostResolve::taa_with(TaaSettings { .. })` accumulates frames. Each frame the projection moves by a sub-pixel offset from a Halton(2,3) sequence. The resolve rebuilds the pixel from the jittered samples around it, reprojects the previous result with the camera motion and a depth, clips that history to the colors of the current neighborhood and blends the two. Over about ten frames a static edge converges toward a supersampled one. The technique follows Brian Karis, "High Quality Temporal Supersampling" (SIGGRAPH 2014).

Settings, both finite and range checked by `TaaSettings::validate`:

| Field | Range | Default | Effect |
| --- | --- | --- | --- |
| `history_weight` | 0.0 to 0.99 | 0.9 | Share of the reprojected history in the blend. Higher is smoother and slower to follow change. |
| `clip_scale` | 0.5 to 2.0 | 1.0 | Scale of the min/max color box of the 3x3 neighborhood, about its centre. Smaller rejects history sooner and ghosts less. |

The scene recipe `SceneAntiAlias::Taa { history_micro, clip_scale_micro }` maps to the same resolve: `history_micro` is `history_weight` in micro-units (0 to 990_000) and `clip_scale_micro` is `clip_scale` in micro-units (`500_000..=2_000_000`, validated when the effects are built). `SceneAntiAlias::taa(history_micro)` keeps the engine default clip scale of `1_000_000`. The recipe is programmatic only; the JSON v4 `hdr_post` block has no TAA field. Jitter is automatic: a TAA resolve selects `ProjectionJitter::default()`, and `FrameRenderer::set_projection_jitter(None)` returns an error while TAA is resident. TAA is one resolve, so it excludes FXAA, SMAA and CMAA2.

The pass runs before exposure metering, bloom and tone mapping, on the scene-referred `Rgba16Float` image. History therefore holds no exposure, so an adaptive exposure change cannot ghost, and metering and bloom see the accumulated image instead of a shimmering jittered one. The color box uses luminance-compressed values so a bright pixel cannot dominate the clip, and the blend is linear because luminance weights pulled every edge toward its darker side. The current frame is reconstructed from the sample nearest the pixel centre, so the jittered frames accumulate to a box-filtered pixel instead of a blurred one. MSAA works with TAA: the hardware resolve runs first, and with 4x or 8x samples the depth used for reprojection is the per-sample minimum. A multisampled frame is not jittered (`ProjectionJitter::offset_pixels_for` returns zero for more than one sample): its pixels are already box-filtered area averages, and accumulating those at shifted positions converges to the box convolved with the jitter distribution, a tent twice as wide as a pixel. Resampling the shifted frame at `p + 0.5 + jitter` with Catmull-Rom before accumulating did not recover the box (static 4x error 0.00153 against 0.00046 for MSAA alone). TAA on MSAA input therefore stabilises over time and adds no spatial supersampling; a static 4x image equals the MSAA image.

`ProjectionJitter::for_extents(render, output)` builds the sequence for a scene rasterised below its output extent. The length is `ceil(8 * max(Ow / Rw, Oh / Rh)^2)`, computed per axis with exact integer arithmetic from the rounded extents: 8 phases at equal extents, 32 at a render scale of 0.5, 18 at 0.67 and 14 at 0.77 (the same for 1920x1080 and 1452x921). Offsets are in internal raster pixels, and the projection shift divides them by the internal extent. It rejects empty extents, a render extent larger than the output on either axis, a ratio below 0.5 (the `RenderScale` limit) and a length above 64. Native TAA and TAA with spatial upscaling keep the 8-phase default; `UpscaleMode::Temporal` selects it by itself (see [Temporal upscaling](#temporal-upscaling)).

Depth contract: draw the scene into `FrameRenderer::targets().depth()`. The resolve reads that texture, and `encode_scene` refuses another depth attachment while TAA is resident. Call `FrameRenderer::reset_temporal_history()` on a camera cut. History also resets on the first frame, on resize, when the jitter changes and after a cancelled or failed frame. A reset frame equals the first frame of a fresh renderer.

Limits of this release:

- Wind, instance motion and the motion of camera-facing cards are produced. Scenes drawn with `ScenePipelines::with_taa_velocity` write the residual of an object's wind deformation and of its own transform change (opaque, masked and relief) into the velocity target, and the resolve adds it to the camera reprojection. Each batch keeps a previous-transform buffer beside its instance buffer while a pass draws velocity pipelines: a frame that edits a slot (`set_instance_transform`) first writes that slot's last published transform there, a slot left alone for one frame converges to previous equal to current, and new or reused slots start equal to current. A cancelled frame leaves the buffer as the last published frame had it. Velocity pipelines bind it as a third per-instance vertex buffer at locations 12 to 15 (instance layout and stride; only the matrix columns are read); shadow casters and non-TAA pipelines keep two buffers. A yaw-locked or spherical billboard and an impostor card build their basis from the camera, so their previous vertex position is rebuilt from the previous camera position, the previous pivot and scale and the previous clock, through the same basis helper as the current frame: a card that turns toward an orbiting camera, or whose instance moves, writes the world motion of its vertices, and an unchanged camera, instance and clock write exactly zero. Relief impostors use the same cropped plane point for both frames. An impostor's atlas frame switches with the view direction; that changes the card's appearance, not its position, so it is not motion and stays with the neighborhood clip. Crossed-quad cards do not turn and follow the instance transform like any fixed mesh. Terrain, water, decals, dynamic quads, sky and celestial meshes keep a zero residual. Shadow receivers built with `ShadowedTarget::velocity` set write the same residual (caster depth draws have no colour target). With SSR on, the reflection forward draws write it as a fourth colour target beside the three reflection targets when the device allows 28 bytes per sample (`max_color_attachment_bytes_per_sample`, 32 by default); on a device with a lower limit they keep the camera reprojection. SSAO without SSR writes it through `ScenePipelines::with_ssao_taa_velocity` (the SSAO metadata prepass itself writes no velocity); `ScenePipelines::with_ssao` keeps the camera reprojection. With 4x MSAA the velocity attachment stays multisampled and the resolve reads the minimum-depth sample; the gain from wind velocity is small there because MSAA is not jittered. At 1x the resolve takes the camera reprojection and the residual of the closest-depth texel in the 3x3 neighborhood (Karis dilation). At 4x it does not dilate: both come from the minimum-depth sample of the pixel itself, because the samples already resolve the edge and a neighbor's residual handed to a background pixel cancelled the card's camera reprojection, so that pixel kept history with card colour. On an orbiting camera-facing card at 4x (64x64, 12 frames, lavapipe, mean 8-bit error against the unjittered frame), the whole-band error with the previous camera basis went from 0.002897 with the dilated residual to 0.000895 with the pixel's own residual and 0.000428 with no dilation; the moving-instance 4x band error went from 0.00988 to 0.00028 (0.00321 without velocity). The camera-only frame (`without`) equals the plain MSAA frame because 16 times the card's 0.8 px camera motion zeroes its history weight, so a whole-band comparison against it measures history lag. The test splits the error by region: the background (0.0 with and without, away from and beside the card) and the card (0.00135 with, 0.00005 without, under one 8-bit step of 0.0039). The edge pixels of the card carry most of the lag (0.0037 against 0.0005 in the interior, measured before pooling).
- Sky and other pixels at depth 1.0 reproject approximately.
- SSAO and SSR run on the jittered matrix. Measured on lavapipe at 64x64 with a fixed camera over 16 frames (frames 8 to 15, 8-bit sRGB values on a 0 to 1 scale), this adds no visible flicker and no bias at 1x or 4x. Frame-to-frame change of the resolved image is 0.00073 with SSAO against 0.00072 without it, and 0.00059 with SSR against 0.00057 without it. At 4x the jitter is zero, so the output is static (0.0). SSAO moves by 0.00047 and SSR by 0.00011 between TAA on and off, against feature contributions of 0.0093 and 0.0068, so the prepass and the reflection rays keep the jittered matrix. The tests are in `crates/render-scene/src/draw/tests/taa_screen_space_tests.rs`. The scene is one creased floor and card, so a thin or high-frequency receiver can still shimmer; no such case was measured.
- History is read with a Catmull-Rom filter (nine bilinear taps, negative lobes clamped to zero) and blended with a motion-adaptive weight: the history weight is scaled by `clamp(1 - k * offset, 0, 1)`, where `offset` is the pixel's reprojection displacement in pixels, with k = 1.5 for jittered 1x frames and k = 16 for multisampled frames. A static pixel keeps the full weight. The trade-off is that a moving pixel supersamples less: at 1x, TAA in motion is only 0.73x to 0.88x the error of a history-free frame, because the jitter accumulation needs frames at the same scene position, and a multisampled image in motion is the MSAA image with history only on pixels that move less than 1/16 px per frame. Measurements showed that the earlier loss did not grow with the number of resampled frames (the error was at its plateau from the first moving frame); the likely cause is that edge pixels take the closest neighbor's motion and thin features resample poorly, errors the weight avoids by trusting history less where there is motion (not isolated further). Motion-weight sweep at 1x (same scene, ratio of TAA to history-reset error, +41 mm / -29 mm): k = 0 gives 1.009 / 0.888, 0.5 gives 0.918 / 0.813, 1.0 gives 0.886 / 0.761, 1.5 gives 0.883 / 0.732, 2 gives 0.891 / 0.717, 2.5 gives 0.906 / 0.736 and 3 gives 0.933 / 0.771. Using only the sub-pixel fractional part of the offset gives the same numbers at k = 1.5 and 3, because the camera paths move the nearest object 0.27 px per frame, below the half pixel where the fractional part differs from the length. Quadratic and squared-linear falloffs reached at best 0.880 / 0.714. Swaying foliage under the object residual (error against the unjittered frame, 0.014172 without velocity) measures 0.011956 at k = 0, 0.008500 at 0.5 and 0.008560 from 1.0 to 3, so object velocity already removes the sway loss and k does not matter there. No variant reaches the 0.85x target on the +41 mm path: the ratio bottoms out at about 0.88 for k between 1.0 and 1.5, and k = 0 is worse than a reset frame. The remaining loss is not set by the weight (its cause, history resampling or edge selection, is still not isolated), so the weight is unchanged.
- A depth history rejects history that belonged to another surface. The resolve stores the linear view depth of each pixel's closest-depth texel (`R32Float`, a second target of `taa resolve`, copied by `taa depth history`) and, for the next frame, predicts the depth the history sample should have from the reprojection. History is dropped (the pixel takes the current color) when the prediction lies outside the stored depths of the 2x2 footprint at the history position, widened by 2 percent. The interval, rather than the minimum, keeps steep surfaces at grazing angles from rejecting themselves. The test runs only on pixels with a zero object-motion residual: the residual is XY only, so a moving object that changes its view depth would fail falsely, and such pixels still rely on the color clip. It needs a perspective projection with standard Z; an orthographic camera or a singular one disables it. Sky is predicted at the far plane and is not rejected against sky. The linearisation is read off the camera's own unjittered view-projection (the camera crate uses 0..1 depth, not reversed, with a finite far plane). In a test where a bar sweeps over a checkerboard whose range contains the bar colour, so the colour clip accepts the stale bar, the mean error in the uncovered strip is 0.00024 with the test and 0.180 without it on the GPU (0 and 0.180 in the f64 reference); the tests require a factor of 100 on the GPU and 10 in the reference. Under camera motion the test changes nothing measurable: the 1x motion ratios stay 0.883 and 0.732, and swaying foliage with velocity stays at 0.00856, while the same foliage without velocity improves from 0.01417 to 0.01251. Cost at 1920x1080 on a Radeon 780M: `taa resolve` is 1.99 and 2.01 ms (2.04 and 1.93 ms before the depth history) and the untimed whole chain is 3.99 and 4.18 ms per frame (3.78 and 3.77 ms before), so the second target and its copy add 0.2 to 0.4 ms per frame.

Measured on lavapipe at 64x64 against a 4x supersampled reference, after 32 static frames: mean error 0.0020 (1x) and 0.00046 (4x MSAA, unjittered) on 8-bit sRGB values, against 0.0044 for one unantialiased frame and 0.00046 for 4x MSAA alone. In motion (16 frames, +41 mm per frame, about 0.27 px on the near object), the mean error over frames 4 to 15 at 1x is 0.00230 for TAA against 0.00260 when history is reset every frame (0.88x, 0.0031 against 0.0033 on the last frame); on the -29 mm path it is 0.00185 against 0.00254 (0.73x). At 4x the TAA last frame measures 0.00036 (+41 mm) and 0.00043 (-29 mm), equal to 4x MSAA alone, from 0.0027 before the motion weight (7.7x MSAA alone). Diagnosis at 4x before the change: history weight 0.9 gave 0.0025, 0.5 gave 0.0009 and 0.0 equalled MSAA alone (0.0004), and the error was flat from the first moving frame. A second camera path moving the other way keeps the edge within half a pixel at 1x and 4x. The tests are in `crates/render-scene/src/compositor/taa_end_to_end_tests.rs`. The history copy is a texture copy shared by all frame slots, about 0.4 ms at 1920x1080 on a Radeon 780M against 0.9 ms for a fullscreen copy pass, and a test reuses slot 0 every frame to check the history does not depend on slot order. Details of the passes are in the [post crate README](../crates/render-post/README.md#temporal-antialiasing) and [render-scene README](../crates/render-scene/README.md#temporal-antialiasing).

### Temporal upscaling

`UpscaleSettings { mode: UpscaleMode::Temporal, sharpness }` reconstructs the output image from jittered frames rendered below the output extent. Use it when the scene is mostly static or slow, TAA is already on, and the render scale is 0.5 to 0.77: the accumulated frames recover edges that one frame at that scale cannot hold. For fast motion or MSAA keep `Easu`, which needs no history.

Requirements, each rejected with a typed `PostError::UnsupportedProfile` before any allocation: the HDR profile, a TAA resolve (`PostResolve::taa`), one sample per pixel, a render extent of at least half the output on each axis, and no standalone `SpatialUpscale`. At equal extents `Temporal` is the native TAA path. Cameras that are not finite standard-Z perspective, such as an orthographic camera, are not rejected: the disocclusion depth test is switched off (the depth terms are zero), while reprojection, history validity and the colour clip stay in force, so such a camera relies on the colour clip alone to drop history from another surface. Temporal upscaling is expressed only through the HDR upscaled profile. The capture and accumulation recipes are not qualified for `Temporal`.

The projection jitter comes from `ProjectionJitter::for_extents(render, output)`: `ceil(8 * max(Ow / Rw, Oh / Rh)^2)` phases (32 at 0.5, 18 at 0.67, 14 at 0.77), offsets in internal raster pixels. `FrameRenderer::hdr_antialiased` installs it, and so does `ConfiguredFrameRenderer`: at construction and on every reconfiguration it selects the default eight-phase sequence under native TAA, the sequence derived from both extents under reduced `Temporal`, and none without TAA. `ConfiguredFrameRenderer::projection_jitter` reports the selection, so a host that builds its renderer from a `RendererConfiguration` needs no jitter setup of its own. A rejected replacement keeps the previous renderer and its jitter. An explicit sequence shorter than the derived one is rejected. Output pixel `p` reads the current frame at `q = (p + 0.5) / O * R + jitter - 0.5` with a normalised Lanczos2 kernel, reads the Catmull-Rom history on the output grid, clips it in YCoCg to the 3x3 neighbourhood and blends. Exposure metering, bloom, tone mapping, CAS and RCAS then run at the output extent; `UpscaleSettings::sharpness` becomes a display-linear RCAS after reconstruction. The reconstruction keeps two `Rgba16Float` histories at the output extent, reads one and writes the other, and has no separate output texture: tone mapping, exposure metering and bloom read the history the pass wrote. There is no history copy; the host selects which one by the parity of the frames it has submitted, so a cancelled frame does not change what the next frame reads (see the [post crate README](../crates/render-post/README.md#temporal-upscaling)). History is keyed by both extents: a change of either one, the first frame, a camera cut, a settings change and a cancelled or failed frame reset it, and a reset frame equals the first frame of a fresh renderer.

Measured ratios, temporal error over reset-every-frame error (the same pipeline with the history discarded before each frame), lavapipe, static scene, zero camera motion, mean absolute error over one full jitter cycle after one warm-up cycle:

| Render scale | Render-post harness, 160x96, analytic truth | Render-scene `FrameRenderer`, 64x64, 4x supersampled reference |
|---|---|---|
| 0.50 | 0.62 | 0.39 |
| 0.67 | 0.52 | 0.80 |
| 0.77 | 0.45 | 0.66 |

The design bound is 0.90, and both tests assert it. The gain sits on edges (edge pixels carry about 90% of the error); on the smooth interior the render-post harness measured temporal worse than reset at 0.67 and 0.77 (ratio 1.12 and 1.32, absolute error about 0.002). A single EASU frame is not beaten at 0.5 in that harness (0.0237 against 0.0250). The table above is static. Motion and disocclusion are measured in [Camera motion, dilation and depth clip](#camera-motion-dilation-and-depth-clip); colour is not measured. The history weight falls with motion as for native TAA. The tests are `crates/render-post/src/temporal_quality_tests.rs` and `crates/render-scene/src/compositor/temporal_upscale_end_to_end_tests.rs`.

#### Qualification on the Radeon 780M

Section 7 of issue #256 measured `Temporal` against fixed gates on a composite scene that no tuning used. The runner is `qualification_matrix` in `crates/render-scene/src/compositor/qualification_matrix_tests.rs`. It drives `ConfiguredFrameRenderer` at two outputs (1920x1080 and 1452x921), three scales (0.50, 0.67, 0.77) and five modes: M1 bilinear, M2 EASU, M3 reduced TAA plus EASU, M4 `Temporal` and M5 full-resolution 1x TAA with no upscale. RCAS is off in all of them, `Temporal` ships with locks off and no mask producer, and the mip bias is 0. The gates and the outcome rule were fixed before the first measurement and are not changed here.

Device: AMD Radeon 780M, Mesa 26.0.8 RADV. Quality cells use a 4x4 supersampled reference, 64 warm-up frames and 4 measured frames per cell. Cost cells use the whole-frame GPU timestamp envelope (a timestamp pair around scene, post, copies and clears), 30 warm-up frames and 120 measured frames, one frame submitted and waited for at a time, so the numbers are per-frame latency on an idle queue. The full matrix took 1470 s. Lavapipe ran the same tests for correctness only; its times come from a CPU rasteriser and are not cost evidence.

**G1, static quality.** Converged static edge MAE of `Temporal` against EASU (M2), bound 0.90. All six cells pass.

| Output | Scale | Temporal edge MAE | EASU edge MAE | Edge ratio | Whole-image MAE ratio |
|---|---|---|---|---|---|
| 1920x1080 | 0.50 | 0.0247 | 0.0306 | 0.807 | 0.709 |
| 1920x1080 | 0.67 | 0.0211 | 0.0284 | 0.743 | 0.737 |
| 1920x1080 | 0.77 | 0.0176 | 0.0272 | 0.647 | 0.655 |
| 1452x921 | 0.50 | 0.0308 | 0.0354 | 0.870 | 0.780 |
| 1452x921 | 0.67 | 0.0155 | 0.0248 | 0.625 | 0.592 |
| 1452x921 | 0.77 | 0.0113 | 0.0221 | 0.511 | 0.514 |

**G7, cost.** Median whole-frame GPU time of `Temporal` against full-resolution TAA (M5), bound 0.90, and p95 of `Temporal` no higher than the p95 of M5. All six cells fail both conditions.

| Output | Scale | Temporal median (p95) ms | Full-resolution TAA median (p95) ms | Ratio |
|---|---|---|---|---|
| 1920x1080 | 0.50 | 8.60 (8.74) | 7.06 (7.21) | 1.22 |
| 1920x1080 | 0.67 | 9.58 (9.83) | 7.06 (7.21) | 1.36 |
| 1920x1080 | 0.77 | 10.36 (10.54) | 7.06 (7.21) | 1.47 |
| 1452x921 | 0.50 | 5.27 (5.58) | 4.50 (4.63) | 1.17 |
| 1452x921 | 0.67 | 6.25 (6.40) | 4.50 (4.63) | 1.39 |
| 1452x921 | 0.77 | 6.69 (6.83) | 4.50 (4.63) | 1.49 |

At 0.77 on 1920x1080 the bound needs `Temporal` at or below 6.35 ms; the matrix run measured 10.36 ms.

**Per-stage breakdown at 1920x1080.** The former `qualification_stage_timings` probe (since removed) reported the median GPU time of every timed pass over 30 warm-up and 120 measured frames. Scene rasterisation, clears and texture copies have no timing slot (the measured temporal versions still copied the output-sized history, which `temporal upscale` now writes itself) and sit in the gap between the whole-frame median and the sum of the stage medians.

| Mode and scale | Stage medians, ms | Sum of stages | Whole frame median (p95) | Gap |
|---|---|---|---|---|
| M3 0.50 | taa resolve 0.891, tone 0.775, easu 1.162 | 2.828 | 3.898 (4.049) | 1.070 |
| M4 0.50 | temporal depth clear 0.121, reconstruct dilate 0.431, depth clip 0.251, mask dilate 0.051, **temporal upscale 5.002**, tone 0.792 | 6.649 | 8.876 (13.622) | 2.228 |
| M5 | taa resolve 3.079, tone 0.816 | 3.896 | 7.201 (10.873) | 3.306 |
| M3 0.77 | taa resolve 1.929, tone 1.800, easu 1.432 | 5.161 | 7.290 (10.474) | 2.129 |
| M4 0.77 | temporal depth clear 0.302, reconstruct dilate 1.085, depth clip 0.617, mask dilate 0.095, **temporal upscale 5.031**, tone 0.877 | 8.007 | 10.719 (14.044) | 2.712 |

The output-resolution `temporal upscale` pass costs about 5.0 ms at 1080p whether the scene renders at 0.50 or 0.77. That is 4.3 times the EASU pass at 0.50 and 1.6 times the full-resolution TAA resolve. The stages that run at the internal extent grow with the render scale but stay near or below 1.1 ms each. This stage-timing run was a separate invocation from the matrix, so its whole-frame medians (for example 8.876 ms for M4 at 0.50) differ from the matrix cost table (8.60 ms); the two were not averaged.

**Conclusion under the predeclared rule.** A scale that misses a gated item is not recommended, and if 0.67 and 0.77 both miss, the mode keeps its experimental label. G1 holds everywhere and G7 fails everywhere, so `Temporal` is not recommended at any of the three scales and stays experimental. `Easu` and native TAA remain the supported choices. Optimising the `temporal upscale` pass is separate work with its own proposal and measurements, and the matrix is rerun afterwards.

**Reported, not gated.** On the composite scene with a 0.3 px per frame pan, `Temporal` edge MAE against M3 (reduced TAA plus EASU) is 0.849, 0.876 and 0.882 at 0.50, 0.67 and 0.77 on 1920x1080 and 0.905, 0.800 and 0.807 on 1452x921. The reference-relative instability ratio against M3 is 1.373, 1.165 and 1.089 on 1920x1080 and 1.310, 1.168 and 1.105 on 1452x921, above the 1.10 bound in five of six cells. The gate G3 itself uses the thin-feature fixtures, so these values are context only.

**Not run yet.** G3 and G4 on the thin-feature fixtures at the matrix sizes, and G5 (reset, cancel and resize against a fresh renderer) at the matrix sizes. The matrix has no reset-every-frame mode, so G2 at the matrix sizes has no row either; the small-size ratios above (160x96 and 64x64) are the only G2 evidence. The small-size tests for these behaviours still pass. G6 is a report and the matrix table carries the full-resolution TAA numbers for it. G8 is carried over from the mip bias decision above.

**Reproducing.** `qualification_matrix` is `#[ignore]` and prints its table:

```sh
cargo test --locked -p worldrunner-render-scene --all-features --lib -- --exact compositor::temporal::qualification_matrix::qualification_matrix --ignored --nocapture --test-threads=1
```

The `RD_QUAL_*` variables shrink the runs: `OUTPUTS` (`WxH,...`, matrix default `1920x1080,1452x921`), `SCALES` (millionths, default `500000,670000,770000`), `MODES` (`M1,...,M5`), `PAN` (output pixels per frame, default `0,0.3`), `FRAMES` (4), `WARM` (64), `FACTOR` (reference supersampling per axis, 4), `TIMING_WARM` (30) and `TIMING_FRAMES` (120). Select the Radeon with `VK_DRIVER_FILES` pointing at the RADV ICD. A device without `TIMESTAMP_QUERY` prints `unavailable` for cost, never zero.

#### Camera motion, dilation and depth clip

The temporal stage reprojects history with the total backward motion of each texel: the camera term plus the object residual that `velocity.rs` writes. Three compute stages at the internal extent run ahead of `temporal upscale` in every slot, and `taa_reconstruct.wgsl` holds all of them.

* **Camera term.** `TemporalCamera` (80 bytes, its own per-slot uniform) carries the f64 `previous * inverse(current)` reprojection of the unjittered cameras, the same producer native TAA uses, uploaded as f32. The dilate stage turns the dilated depth of a texel into its position one frame ago. An unusable camera uploads zeros and means "no camera term", which is what a slot holds before its first upload.
* **Dilation.** Each texel takes the depth and residual of the nearest valid depth in its 3x3 neighbourhood (ties go to the first texel in raster order) and writes them to the dilated depth and dilated motion planes. A moving silhouette therefore hands its motion to the texels one step outside its edge. Valid means `0 < z < 1`: a cleared depth, sky, a negative or a non-finite value is not a candidate.
* **Depth clip.** The dilate stage also scatters its dilated depth to `s + motion * R` with `atomicMin` over the 2x2 footprint into a reconstructed previous depth buffer. The clip compares the linear depth of a texel with the nearest depth that reached the texel its history position falls on. It writes confidence exactly 0 or 1: 0 when the two differ by more than the largest step to a 3x3 neighbour plus `2^-20` of the linear depth (f32 and raster precision), or when the history position is outside the frame or nothing reached it. `temporal upscale` takes the minimum confidence of the 2x2 texels around its sample position and scales the history weight by it, so confidence 0 gives the current Lanczos2 reconstruction exactly.

A texel without a valid depth (sky, cleared) has confidence 1, and so has every texel when the camera block carries no depth terms: nothing there says the history is wrong, and the YCoCg clip still applies. The residual stays XY only, so a surface that moves along the view axis is reconstructed with its current depth as its previous depth; the clip then costs it history at the edge where its depth changes (see the numbers below) and never accepts the wrong surface for the screen-plane part of the motion.

Resources per slot at the internal extent R: dilated depth (R32Float), dilated motion (Rg32Float), confidence (R32Float) and the reconstructed depth buffer (4R bytes), 20R bytes in all. They are per generation entries of the allocation set, not shared, because a resize builds the new bank while the retiring generation still holds the old one. Rg16Float and R16Float would halve two of the planes, but a single or double channel 16 bit float storage texture is not a core format.

Measured on lavapipe, analytic scenes, static camera with depth terms, mean absolute HDR error against the 4x4 box filtered f64 reference, last 8 of 48 frames. The first scene is a 24x48 bar of colour 0.5 at depth 0.4 moving 2 canvas pixels per frame over a 12 pixel checkerboard (0.3 and 0.7) at depth 0.8, next to a static striped plane with a depth ramp. The strip is the pixels the bar vacated in the last 8 frames.

| Scale | R | Strip error, PR 2 path | Strip error, reset every frame | Strip error, dilation only | Strip error, dilation and clip |
|---|---|---|---|---|---|
| 0.50 | 80x48 | 0.06213 | 0.04297 | 0.03772 | 0.03772 |
| 0.67 | 107x64 | 0.04883 | 0.03194 | 0.02956 | 0.03009 |
| 0.77 | 123x74 | 0.04816 | 0.03026 | 0.02955 | 0.02904 |

The target was fixed before any of it was implemented. The spatial reconstruction of the strip (reset every frame) is the floor that history rejection can reach, 63 to 69% of the PR 2 error, so a cut of the total by half is out of reach. The target is on the excess over that floor: `new <= reset + 0.5 * (pr2 - reset)` at 0.5, 0.67 and 0.77, with the PR 2 path recomputed on the same device in the same test (`WithoutDilation` and `WithoutClip`, test-only switches). It holds with 25 to 28% margin on lavapipe, and the Radeon 780M passes the same tests. On the Radeon the dilation-only numbers (new over reset) are 0.0377 over 0.0430, 0.0293 over 0.0319 and 0.0296 over 0.0303; the PR 2 baseline there matches lavapipe to 0.1% (0.06214, 0.04891, 0.04817).

The plane (static, depth ramp) is unchanged by dilation and clip to every digit (error 0.0714, 0.0383, 0.0336 and flicker 0.0109, 0.0086, 0.0074 at the three scales, against reset flicker of 0.164, 0.132, 0.122). A bar that jumps its own width in one frame, 20 frames into the sequence, leaves a vacated region whose image after the clip equals the image of a renderer with no history on that frame: maximum difference 0 (bound `2^-11`), against 0.24 without the clip.

**Thin-feature locks (implemented, shipped off, no measured gain).** The locks do not improve the output in any measured configuration, so `LOCKS_DEFAULT` in `taa_upscale_gpu` is `false` and the default output is byte for byte the output without them (the thin-feature sweep asserts `to_bits` equality of the default chain and the `WithoutLocks` chain on all 15 fixture and speed cases at each of the three scales). Enabling them is tracked in issue #436.

With locks off, the default and `WithoutLocks`, the chain schedules no `temporal create locks` and no `temporal lock history`, writes no lock bank and allocates no candidates, lock bank or lock history: `temporal upscale` runs its `taa_upscale_unlocked` entry point with the history as its only target and without the lock bindings. The pipeline override `locks` still gates the lock branches of the locked entry point. Everything below describes the path with locks on (`WithLocks`, test only).

Pipeline with locks on. `temporal create locks` (`taa_thin.wgsl`, compute at the internal extent R) marks one texel features: the luminance `y / (1 + y)` of a texel differs from both neighbours on one of four axes by at least 1/16 while the two neighbours agree within a quarter of the smaller contrast. It writes `Rg32Float` (strength, luminance). `temporal upscale` gathers the strongest candidate of the 2x2 texels around its sample (0 at confidence 0 and at nonfinite motion), reprojects the per-slot `Rgba16Float` lock bank at the output extent O with the total motion (exact texel load), and writes the new bank beside the colour. The bank holds frames left, reference luminance, contrast and one unused lane. A lock lives one jitter cycle (`phase_count` frames) after its last candidate and is killed by an unusable history (reset, outside the frame), confidence 0, or a one frame jump of the 3x3 YCoCg box centre larger than the stored contrast. A locked texel raises its history weight from `w` to `1 - (1 - w) / 2`; `history_weight == 0` stays 0. `temporal lock history` copies the bank to the shared history.

Resources with locks on, measured by the real-`StageSet` allocation test (with locks off none of them is allocated and the same test shows no lock bytes): candidates 8R per slot, lock bank 8O per slot and one shared lock history 8O, so 24R + 32O bytes for three slots, only when the locks are enabled. The design counted 16O (two 16 bit channels at 4O per image). A single or two channel 16 bit float storage texture is not a core format, so the candidates use `Rg32Float` and the bank uses the four channel `Rgba16Float` that the output already uses. At 160x96 with R 80x48 that is 24 * 3840 + 32 * 15360 = 583,680 bytes.

Rules, fixed by the coordinator before any lock code. Rule 1: on 18 designated cases (the masked grid, wire 45 and wire 90, static and at 0.3 px per frame, scales 0.5, 0.67 and 0.77) the ROI error with locks is at most 0.90 times the error of the same chain without locks on the same device. Rule 2: on the other 27 cases (wire 0 and wire 30, and speed 0.1) at most 1.10 times. Rule 3: a vanished line (wire 30 and grid) is within 2/255 display levels of the line-free truth after at most two submitted frames. The ROI is the set of output pixels within 2 px of a line centre, the error is the mean absolute HDR error against the 8x8 box filtered f64 truth over the last 8 frames of two jitter cycles. The bounds exceed the 8 to 10% lavapipe to Radeon spread of a ratio of two same-device runs.

Attempt 1 (the lock bank and the raised weight, as shipped). Lavapipe, ratio of lock-on to lock-off error; rule 1 held on 0 of 18 (0.952 to 1.045 on the designated cases), rule 2 held on 27 of 27 (largest 1.097 at 0.77, wire 30, static), rule 3 held (cleared after 1 frame). Ratios by scale (0.5 / 0.67 / 0.77):

| Fixture | Static | 0.1 px per frame | 0.3 px per frame |
|---|---|---|---|
| wire 0 | 0.995 / 1.007 / 1.021 | 0.996 / 1.006 / 1.019 | 0.982 / 0.972 / 0.962 |
| wire 30 | 1.005 / 1.050 / 1.097 | 0.978 / 0.987 / 0.992 | 0.979 / 0.979 / 0.975 |
| wire 45 | 0.992 / 1.025 / 1.045 | 0.952 / 0.996 / 1.011 | 0.968 / 0.975 / 0.964 |
| wire 90 | 0.997 / 1.017 / 1.026 | 0.946 / 1.009 / 1.011 | 0.982 / 0.952 / 0.954 |
| grid | 0.999 / 1.017 / 1.030 | 0.979 / 1.006 / 1.016 | 0.985 / 0.974 / 0.975 |

The static ratios are 1.007 to 1.097 at 0.67 and 0.77 and 0.992 to 1.005 at 0.5; the best moving case is 0.946. The raised weight alone brings no gain that meets rule 1.

Attempt 2 (one rectification chosen from the design before measuring: on a live lock the YCoCg clip box is widened by the lock's stored contrast on every axis). Lavapipe, same ratios; this change is not kept in the tree. Rule 1 held on 6 of 18 (the static cases at 0.67 and 0.77, ratios 0.618 to 0.859) and failed on all 0.5 cases and on every 0.3 px per frame case (0.902 to 1.192). Rule 2 failed on 1 of 27 (0.5, wire 0, 0.1 px per frame: 1.118). Rule 3 failed on all 6: a vanished line stayed beyond 2/255 for 32 and 27 frames (0.5, wire 30 and grid), 18 and 18 (0.67) and 14 and 14 (0.77), with 25.6 to 30.9 levels of error after one frame, because the lock outlives its line by a jitter cycle and the wider box admits the stale wire. An abrupt x4 shading change left 44.3 levels after the first and 32.8 after the second frame, against 0.0 without locks. Ratios by scale (0.5 / 0.67 / 0.77):

| Fixture | Static | 0.1 px per frame | 0.3 px per frame |
|---|---|---|---|
| wire 0 | 1.097 / 0.905 / 0.799 | 1.118 / 0.902 / 0.724 | 1.096 / 0.961 / 0.923 |
| wire 30 | 0.889 / 0.819 / 0.846 | 0.953 / 0.863 / 0.820 | 0.975 / 0.923 / 0.937 |
| wire 45 | 1.043 / 0.755 / 0.760 | 1.042 / 0.861 / 0.790 | 1.050 / 0.960 / 0.966 |
| wire 90 | 1.065 / 0.806 / 0.618 | 1.088 / 0.918 / 0.795 | 1.192 / 1.139 / 1.007 |
| grid | 0.948 / 0.859 / 0.852 | 0.991 / 0.836 / 0.777 | 1.071 / 0.936 / 0.902 |

A diagnostic with the clip disabled on locked texels gave the same reading: the clip accounts for the static cases at 0.67 and 0.77 and not for the moving cases or scale 0.5, where removing it is neutral or worse (up to 1.19). These two attempts are the only measurements; no further iteration was made in this change. Remaining work, tracked in #436: a lock kill when the contrast vanishes (compare the live 3x3 luminance against the stored reference at a locked texel) before any clip relaxation, a separate diagnosis of the 0.5 scale and 0.3 px per frame cases, and a re-measure on lavapipe and the Radeon.

The rule table is reproducible: `lock_rule_measurement` in `temporal_thin_feature_tests.rs` builds the chain with `WithLocks` and with `WithoutLocks`, runs all 45 cases and prints the ratio, the bound and whether `lock_rule_holds` for each row (27 of 45 hold with the shipped shader). It asserts only finite, positive errors and the 45 rows. Enabling locks requires changing it to assert `lock_rule_holds` on every row on both devices, together with the staleness rule.

Exposure and radiance. The path is already scale invariant, so no separate luminance normaliser pass was added. The relative ROI error (error divided by the radiance scale) at 0.67 and 0.1 px per frame is 0.16360 at scale 1 and 0.16376 (x1.001) at 2^-10, 0.16400 (x1.002) at 2^10 and 0.15830 (x0.968) at 2^13 for wire 45, and 0.21957, 0.22284 (x1.015), 0.22135 (x1.008) and 0.21502 (x0.979) for the grid. The scene is `Rgba16Float`, so 2^13 is the largest power of two that does not overflow. `radiance_scale_keeps_outputs_sane` asserts finite, nonnegative output and at most 1.10 times the unscaled error. Luminance is computed only where the locks need it (the reference luminance of the bank). The exposure guard `display_exposure_leaves_the_pre_tone_history_unchanged` sweeps the adaptive `fixed_exposure` over 2^-6, 2^-3, 2^3 and 2^6 against 1 and asserts the history texture (copied before the tone stage) differs by at most 2^-11 relative plus a 2^-24 floor, one half precision step, while more than a quarter of the display bytes differ.

Shading change. `a_shading_change_leaves_no_stale_colour_beyond_two_frames` (wire 45 and grid at 0.67, radiance x4 and x0.25) bounds the display-domain ROI error at the second frame of the lock-on chain to at most 2 levels above the lock-off chain. The bound is relative because a dark thin feature carries 14 to 15 levels of reconstruction error after two frames in both chains (x0.25: wire 45 14.674 on against 14.270 off, grid 15.375 against 15.238; x4: 0.0 and 0.036 against 0.0 and 0.035). It guards the lock path for when it is enabled.

**Known trade-off.** At 0.67 the clip makes the strip error 1.8% worse than dilation alone (0.03009 against 0.02956), still below the reset floor and inside the bound. A bar that moves 1 to 1.5 texels per frame is below what the clip resolves: the 3x3 slope term of its tolerance includes the dilated edge, so the texel directly behind the bar keeps confidence 1, and the clip fires only two or more texels away, where the 2x2 minimum gather takes history from a few texels that were still correct. A faster mover converges exactly. The clip was not tuned for this.

A surface that moves along the view axis is a square bar of constant colour whose half size grows by 1 canvas pixel per frame for 24 frames and then shrinks for 24, its depth falling from 0.5 to 0.3 as it grows, with its analytic residual and a static camera. Ring is the pixels swept in the last 8 frames of the approach (newly covered) or of the recession (uncovered); edge is the band within 2 pixels of the edge.

| Scale | Window | Ring, new / PR 2 / reset | Edge, new / PR 2 / reset |
|---|---|---|---|
| 0.50 | recession | 0.0302 / 0.0662 / 0.0401 | 0.0460 / 0.0888 / 0.0487 |
| 0.67 | recession | 0.0223 / 0.0516 / 0.0279 | 0.0339 / 0.0760 / 0.0352 |
| 0.77 | recession | 0.0239 / 0.0477 / 0.0256 | 0.0365 / 0.0729 / 0.0344 |
| 0.50 | approach | 0.0290 / 0.0271 / 0.0321 | 0.0456 / 0.0450 / 0.0485 |
| 0.67 | approach | 0.0199 / 0.0167 / 0.0220 | 0.0353 / 0.0293 / 0.0366 |
| 0.77 | approach | 0.0185 / 0.0158 / 0.0216 | 0.0356 / 0.0319 / 0.0379 |

Receding, the new path removes more than half of the PR 2 excess over the reset floor in the ring and the edge band (asserted). Approaching, the new path is 1 to 20% worse than the PR 2 path in this scene and better than reset every frame (0.86 to 0.96 times). The PR 2 path is exact there because the bar is a uniform colour inside the checker range, so the YCoCg clip pulls any history inside it to the bar colour, and the new path rejects history at the growing edge where its depth changes, which costs the accumulated edge pixels. The asserted bound for the approach is therefore 1.2 times the reset error, not the PR 2 error: a surface that moves along the view axis gives up history at its changing edge and converges to the spatial reconstruction. A previous-depth or depth-delta channel in `velocity.rs` would remove that loss; it is not part of this change. Two overlapping movers in opposite directions behave as designed: the nearer one's motion fills the overlap and the texels next to it in the dilated motion, the farther one's uncovered texel has confidence 0, and no value is non-finite.

Policy and limits:

* Sky and texels with no valid depth have confidence 1 (see above). The same holds when the camera block has no depth terms.
* Masks. A frame that reconstructs the output grid temporally owns one `Rg8Unorm` mask at the internal extent (`FrameTargets::temporal_mask_texture`, `TEMPORAL_MASK_FORMAT`): red is the reactive value, green the composition value, both in [0, 1]. The host clears it once per frame before any producer (`FrameTargets::encode_mask_clear`, first in the frame's encoder, so a frame whose encoder is dropped leaves nothing behind). Producers draw with `Max` blend on both channels and `Load`, declare the view with retained contents (the host clear is their producer), and must be 1x. A 3x3 per-channel max (`temporal mask dilate`) prepares the mask per slot; reactive scales the history weight by `1 - reactive`, composition above zero weakens the thin feature locks and at 1 removes them (locked entry point only). An absent mask schedules nothing and the output equals the path before masks. No pass in the tree writes the mask: a water producer that wrote a constant reactive value of 0.9 raised the mean error on the water texels from 0.00643 to 0.01206 on lavapipe and was deleted, so the reconstruction reads zero. A producer (alpha, particles) declares the mask `Load` with the host clear as its producer, writes with `Max` blend per channel and never clears it. The contract and tables are in the [render-post](../crates/render-post/README.md#reactive-and-composition-mask) and [render-scene](../crates/render-scene/README.md#temporal-reactive-mask) READMEs. Thin feature locks also ship off (see above, #436). Dynamic content that does not write a residual relies on the camera term and the depth clip alone.
* Motion coverage: terrain writes zero residual, which is correct. Water, dynamic quads, sky and celestial meshes write none, so they carry only the camera term. The depth clip rejects history where a covered surface moves in front of them, and nothing rejects history on a surface that moves in place.
* The dilate pass does not apply the jitter to the camera term (sub-pixel).
* All numbers are from static analytic scenes on lavapipe and, where stated, the Radeon 780M. GPU floating point results differ by 8 to 10% between the two, so every bound has a margin above that. The toward and away scene and the end-to-end camera tests were not run on the Radeon at the time of writing.

#### Material mip bias

The shipped material mip bias is exactly +0.0 in every mode, `Temporal` included. `HdrPostSettings::material_mip_bias(config)` returns +0.0, and the frame block carries it in its last f32 lane (bytes 316 to 320). The sampling sites are in place and tested, so a policy can be switched on with one change in `material_mip_bias`; none is active. The sites are the stock atlas sample, impostor and relief atlases with mips, decal and terrain gradients and layered terrain gradients. A nonzero bias would not touch explicit LOD 0 sampling, control fields (wind, flow), the BRDF lookup and environment roughness LOD, or the sky. Water normals stay unbiased: they are animated, and a finer mip mainly adds shimmer there. Shadow casters are drawn with a bias of exactly 0 (the light view is not reconstructed). A bias could not add terrain pages that are not resident; a page that was not streamed at the finer level would stay at the coarser level.

Why the policy is 0. The candidates were `log2(s) - 1`, `log2(s) - 0.5` and `log2(s)` with `s = min(Rw / Ow, Rh / Oh)` from the rounded integer extents. The first measurement, on lavapipe, compared each against the bias-0 reduced render and exceeded the original cap of 10% over its shimmer at all three scales. That cap compared against a render that is blurrier than native by construction, so the bar was changed after that first measurement to the shimmer of native-resolution TAA (scale 1.0, bias 0) on the same scene. The rule was then fixed before the second measurement: choose the most negative candidate whose shimmer is at most 1.10 times the native TAA shimmer and whose detail error is below the bias-0 error, at every scale 0.5, 0.67 and 0.77. A production quality claim has to hold on every tested device, and the rule is not changed a second time. On lavapipe `log2(s) - 0.5` passed. On the AMD Radeon 780M (RADV) no nonzero candidate passes at scale 0.5, so the policy is 0.

Setup for both tables: a static scene, a 64x64 output, TAA history weight 0.9, the central 32x32, one jitter cycle after one warm-up cycle, against a 4x supersampled reference. The stripe fixture (4 dark and 4 light output pixels per period, at the render Nyquist) is the worst case and is the one measured on both devices. The smooth fixture (five sinusoids with periods of 64 to 11 texels) was measured on lavapipe only. Error is the mean absolute difference of sRGB bytes scaled to 0..1.

Lavapipe, native TAA stripes: error 0.0324, shimmer 0.00919.

| Scale | Candidate | Bias | Stripes error | Stripes shimmer / native | Stripes error / bias-0 error | Smooth shimmer / native | Smooth error / bias-0 error |
|---|---|---|---|---|---|---|---|
| 0.50 | log2(s) - 1 | -2.000 | 0.1483 | 1.147 | 0.839 | 0.858 | 0.434 |
| 0.50 | log2(s) - 0.5 | -1.500 | 0.1538 | 1.087 | 0.871 | 0.705 | 0.466 |
| 0.50 | log2(s) | -1.000 | 0.1604 | 1.053 | 0.908 | 0.509 | 0.522 |
| 0.50 | 0 | 0.000 | 0.1766 | 0.760 | 1.000 | 0.426 | 1.000 |
| 0.67 | log2(s) - 1 | -1.574 | 0.0736 | 0.801 | 0.615 | 0.564 | 0.361 |
| 0.67 | log2(s) - 0.5 | -1.074 | 0.0802 | 0.619 | 0.670 | 0.524 | 0.443 |
| 0.67 | log2(s) | -0.574 | 0.0925 | 0.512 | 0.773 | 0.340 | 0.571 |
| 0.67 | 0 | 0.000 | 0.1197 | 0.430 | 1.000 | 0.273 | 1.000 |
| 0.77 | log2(s) - 1 | -1.385 | 0.0541 | 0.751 | 0.595 | 0.392 | 0.324 |
| 0.77 | log2(s) - 0.5 | -0.885 | 0.0615 | 0.554 | 0.678 | 0.408 | 0.432 |
| 0.77 | log2(s) | -0.385 | 0.0706 | 0.407 | 0.777 | 0.329 | 0.648 |
| 0.77 | 0 | 0.000 | 0.0908 | 0.268 | 1.000 | 0.221 | 1.000 |

AMD Radeon 780M (RADV), native TAA stripes: error 0.0320, shimmer 0.00846.

| Scale | Candidate | Bias | Stripes error | Stripes shimmer / native | Stripes error / bias-0 error |
|---|---|---|---|---|---|
| 0.50 | log2(s) - 1 | -2.000 | 0.1481 | 1.239 | 0.837 |
| 0.50 | log2(s) - 0.5 | -1.500 | 0.1540 | 1.181 | 0.871 |
| 0.50 | log2(s) | -1.000 | 0.1605 | 1.159 | 0.907 |
| 0.50 | 0 | 0.000 | 0.1769 | 0.833 | 1.000 |
| 0.67 | log2(s) - 1 | -1.574 | 0.0733 | 0.864 | 0.605 |
| 0.67 | log2(s) - 0.5 | -1.074 | 0.0802 | 0.679 | 0.662 |
| 0.67 | log2(s) | -0.574 | 0.0933 | 0.576 | 0.771 |
| 0.67 | 0 | 0.000 | 0.1211 | 0.462 | 1.000 |
| 0.77 | log2(s) - 1 | -1.385 | 0.0538 | 0.822 | 0.581 |
| 0.77 | log2(s) - 0.5 | -0.885 | 0.0617 | 0.581 | 0.667 |
| 0.77 | log2(s) | -0.385 | 0.0712 | 0.439 | 0.769 |
| 0.77 | 0 | 0.000 | 0.0926 | 0.274 | 1.000 |

Outcome. Every nonzero candidate lowers the detail error at every scale on both devices (error ratios 0.58 to 0.91). At 0.67 and 0.77 every candidate also passes the shimmer limit with wide margins on both. At 0.5 on the Radeon the shimmer ratios are 1.239, 1.181 and 1.159, all above 1.10, while lavapipe gives 1.147, 1.087 and 1.053. The two devices differ by about 8 to 10%. Bias 0 stays within the limit on both (stripes 0.760 on lavapipe and 0.833 on the Radeon at 0.5).

Enabling a bias needs the accumulation work first: thin feature locks (shipped off, #436) and reactive masks (the mask ships; nothing produces it yet, see above). A policy is then switched on in `material_mip_bias`, measured again with this harness (`crates/render-scene/src/draw/tests/mip_end_to_end.rs`, which prints the table) on both devices. A per-scale rule may be declared at that point, before measuring. The scope here is a static scene; nothing measures motion, disocclusion or other drivers, and GPU float results are not bit-exact across drivers.

Migration: `UpscaleMode` gained the variant `Temporal` and is not `#[non_exhaustive]`, so an exhaustive `match` over it needs a new arm. A `match` that maps `Bilinear` and `Easu` to a spatial pass should send `Temporal` to the TAA path, or reject it where no TAA is configured; the engine's own `SpatialUpscale::validate_config` rejects it. Nothing else changes: existing settings and outputs are byte-identical.

## Windows, headless rendering and capture

`scene-viewer` presents a scene in a desktop window with up to three frames in flight, handles resize and minimize, and recovers from a lost surface. The same renderer can render headless to an offscreen target and read the pixels back, which is how the GPU tests check exact output bytes. A host can also schedule its own render passes alongside the stock ones, or read back GPU timings for every pass.

Contracts: [rendering services](../dev-docs/rendering/services.md), [frame executor](../dev-docs/rendering/frame-executor.md), [resource contracts](../dev-docs/rendering/resource-contracts.md).
