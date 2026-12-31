# Writing a Rust game

A native Rust game uses the engine directly: it owns a `World`, adds objects and components to it, advances it each frame, and passes what the world contains to the renderer. This is the same world that runs C# scripts, so everything here also explains what a `MonoBehaviour` is doing underneath.

The examples on this page compile against the current `main` branch.

## Add the dependency

The engine is not published to crates.io. Depend on the `worldrunner` facade crate from Git and pin a commit, because the API changes between commits:

```toml
[dependencies]
worldrunner = { git = "https://github.com/acoliver/real-disunity", rev = "<commit>", features = ["scene-viewer"] }
```

`worldrunner` re-exports the engine crates behind feature flags, so a game needs no other engine dependency. It also re-exports `glam` for vectors and quaternions.

| Feature | What it adds |
| --- | --- |
| `simulation` | `worldrunner::simulation`: the native world, physics and input. CPU only. |
| `ui` | Canvas, RectTransform and text layout in `worldrunner::ui`. CPU only. |
| `physics3d` | `worldrunner::physics3d`: nearest-hit segment queries over axis-aligned boxes, backed by Rapier (f64). CPU only. See the [world-simulation README](../crates/world-simulation/README.md) and its [dependency licences](../crates/world-simulation/THIRD-PARTY-LICENSES.md). |
| `gltf` | `worldrunner::gltf`: CPU-only loading of self-contained glTF assets. |
| `scene` | `worldrunner::scene`: render planning, the GPU renderer, post-processing and headless capture. |
| `scene-viewer` | `worldrunner::scene::viewer`: a desktop window that presents a scene. Implies `scene`. |
| `world` (default) | World documents, deterministic world generation and save files. |
| `assets` (default) | Asset identities, packages, meshes, materials and textures. |
| `script` | A sandboxed Lua 5.4 host for game logic and a game's original scripts; see [Lua scripts](lua-scripts.md). |

## Build and advance a world

A `World` holds objects. Each object has a transform and any number of typed components: 2D bodies and colliders, sprites, cameras, UI elements and script slots. The world advances on an exact rational clock. Each call to `advance` runs whole fixed steps (1/50 second by default) with physics inside them, then the per-frame update.

This program drops a ball onto a floor and then reads a key press:

```rust
use worldrunner::glam::{Vec2, Vec3};
use worldrunner::simulation::{
    Advance, ComponentDesc, InputAction, InputEvent, InputPhase, KeyCode, LocalTransform,
    ObjectDesc, TimeSpan, World, WorldSettings,
    physics2d::{Body2d, Collider2d, Shape2d},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut world = World::new(WorldSettings::default())?;

    // A static floor: a collider with no body.
    let floor = world.create_object(ObjectDesc::default())?;
    world.add_component(
        floor,
        ComponentDesc::Collider2d(Collider2d {
            shapes: vec![Shape2d::Box { half_extents: Vec2::new(10.0, 0.5) }],
            ..Default::default()
        }),
    )?;

    // A dynamic ball five metres above it.
    let ball = world.create_object(ObjectDesc {
        local_transform: LocalTransform {
            translation: Vec3::new(0.0, 5.0, 0.0),
            ..Default::default()
        },
        ..Default::default()
    })?;
    world.add_component(
        ball,
        ComponentDesc::Body2d(Body2d { restitution: 0.5, ..Default::default() }),
    )?;
    world.add_component(
        ball,
        ComponentDesc::Collider2d(Collider2d {
            shapes: vec![Shape2d::Circle { radius: 0.5 }],
            ..Default::default()
        }),
    )?;

    // Two seconds at 60 frames per second.
    let frame = TimeSpan::new(1, 60)?;
    for _ in 0..120 {
        match world.advance(frame)? {
            Advance::Complete(_) => {}
            other => return Err(format!("no scripts are attached: {other:?}").into()),
        }
    }
    println!("ball height: {:.2}", world.world_matrix(ball)?.w_axis.y);

    // Input carries an unscaled timestamp later than the time the world has
    // already reached (two seconds here), and is seen by the next advance.
    let space = KeyCode(32);
    world.push_input(&[InputEvent {
        timestamp: TimeSpan::new(121, 60)?,
        action: InputAction::Key(space, true),
    }])?;
    world.advance(frame)?;
    assert!(world.input(InputPhase::Dynamic).down.contains(&space));
    Ok(())
}
```

A few rules that the world enforces:

- Every fallible operation returns a typed error. Invalid input, stale handles and exhausted limits are rejected before anything changes.
- Handles are generation checked. `destroy` takes effect at the end of the frame, as in Unity; after that, using the handle returns an error, even once the storage slot has been reused.
- `advance` returns `Advance::Callback` when a script needs to run. A Rust game without scripts only ever sees `Advance::Complete`. The C# host is the main user of callbacks.
- Input timestamps must not go backwards, and an event at or before the time of the last completed frame is rejected with `InputOrder`.
- Key codes and axis identifiers are numbers the game chooses. `World::register_input_axis` defines a named axis from negative and positive keys, with Unity-style gravity, sensitivity, dead zone and snap, and `World::input_axis(phase, name, raw)` reads it.

Physics works in the XY plane by default, with gravity of -9.81 m/s² on Y. `World::set_physics_settings` selects the XZ plane, gravity and solver limits. Contacts are available from `World::contacts()` after each step, and `raycast`, `overlap_point` and `overlap_shape` query the same colliders.

## Draw a 2D world in a window

The renderer never reads world state directly. Each frame, `extract_world` turns the world's sprites, tiles and active camera into a render plan, the renderer prepares it, and the viewer presents it. Texture pixels come from the game in a `SpriteTextures` table keyed by the texture number that each `Sprite` refers to; the game passes that table to `WorldSceneContribution::new` beside the plan.

The desktop viewer is the retained host. A game implements `RetainedDriver` and `RetainedHost::run` calls it once per frame. Each frame the game advances its world, extracts the render plan and applies it to the host as `RetainedUpdate::World`. The frame carries the camera's view and background colour, so a world host needs no scene of its own: it starts from an empty `RenderScene` and ignores the options' `pose`, `camera` and `orbit`, which `ViewerOptions` still requires. This is a complete windowed program that draws one orange square:

```rust
use std::{collections::BTreeMap, sync::Arc};

use worldrunner::glam::Vec3;
use worldrunner::scene::{
    camera::ViewConvention,
    gpu::{CameraPose, simulation::WorldSceneContribution},
    plan::{
        RenderScene, SceneCamera, SceneGeometry, SceneParts, SceneResources, SceneTexture,
        TexelFormat, TextureColorSpace, simulation::SpriteTextures,
    },
    viewer::{
        ActivityReason, CapturePoolPolicy, FrameProfile, GameRendering, OrbitLimits, PresentMode,
        RenderClock, RetainedDriver, RetainedHost, RetainedTick,
        RetainedUpdate, ToneMap, ViewerOptions, ViewerStart, WindowMode, WindowSizeUnit,
    },
};
use worldrunner::simulation::{
    ComponentDesc, LocalTransform, ObjectDesc, TimeSpan, World, WorldSettings,
    presentation::{Camera, Sprite, SpriteRenderer, extraction::extract_world},
};

struct Game {
    world: World,
    textures: SpriteTextures,
}

impl Game {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let mut world = World::new(WorldSettings::default())?;
        let camera = world.create_object(ObjectDesc {
            local_transform: LocalTransform {
                translation: Vec3::new(0.0, 0.0, -10.0),
                ..Default::default()
            },
            ..Default::default()
        })?;
        world.add_component(camera, ComponentDesc::Camera(Camera::default()))?;

        let square = world.create_object(ObjectDesc::default())?;
        world.add_component(
            square,
            ComponentDesc::Sprite(SpriteRenderer {
                sprite: Some(Sprite {
                    identity: 0,
                    texture: 1,
                    rect: [0.0, 0.0, 8.0, 8.0],
                    pivot: [0.5, 0.5],
                    pixels_per_unit: 8.0,
                    texture_size: [8, 8],
                }),
                color: [1.0, 0.5, 0.0, 1.0],
                ..Default::default()
            }),
        )?;

        let white = SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Srgb,
            width: 8,
            height: 8,
            mips: 1,
            bytes: vec![255; 8 * 8 * 4].into_boxed_slice(),
        };
        let textures = SpriteTextures { textures: BTreeMap::from([(1, white)]) };
        Ok(Self { world, textures })
    }
}

impl RetainedDriver for Game {
    fn update(&mut self, viewer: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
        let nanos = u64::try_from(tick.dt.as_nanos()).map_err(|e| e.to_string())?;
        let dt = TimeSpan::from_nanos(nanos).map_err(|e| e.to_string())?;
        self.world.advance(dt).map_err(|e| e.to_string())?;
        let plan = extract_world(&self.world, viewer.size()).map_err(|e| e.to_string())?;
        let frame = WorldSceneContribution::new(plan, &self.textures.textures)
            .map_err(|e| e.to_string())?;
        viewer
            .apply(RetainedUpdate::World(Arc::new(frame)))
            .map_err(|e| e.to_string())
    }
}

fn options() -> ViewerOptions {
    ViewerOptions {
        activity_reason: ActivityReason::default(),
        capture_pool: CapturePoolPolicy::default(),
        presentation_cap_bytes: None,
        camera_convention: ViewConvention::RIGHT_HANDED,
        ssr: None,
        title: "My game".into(),
        window_size_unit: WindowSizeUnit::default(),
        window_mode: WindowMode::default(),
        size: [800, 600],
        pose: CameraPose {
            eye_millimeters: [0, -2000, 2000],
            target_millimeters: [0, 0, 0],
        },
        camera: SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 1_000_000,
        },
        orbit: OrbitLimits {
            min_distance_millimeters: 100.0,
            max_distance_millimeters: 10_000.0,
            min_elevation_radians: -1.4,
            max_elevation_radians: 1.4,
        },
        shadows: None,
        frame_profile: FrameProfile::Hdr {
            samples: 1,
            tone_map: ToneMap::Clamp,
        },
        frames_in_flight: 2,
        gpu_timing: false,
        present_mode: PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        texture_tiers: None,
        adapter_callback: None,
        render_clock: RenderClock::default(),
        game: GameRendering::default(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut game = Game::new()?;
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![], vec![])?,
        geometry: SceneGeometry::new(vec![], vec![])?,
        terrain: None,
        effects: None,
    })?;
    RetainedHost::new(scene, options())?.run(ViewerStart::new()?, &mut game)?;
    Ok(())
}
```

Keyboard, focus and resize events arrive in `RetainedDriver::event` as `RetainedEvent::Input`. Convert the keys you care about into `InputEvent`s and push them before calling `advance`. Call `RetainedEventHost::request_exit` to close the window. The tick's `dt` is the time the window took for the last frame; a replay that needs a fixed step uses its own constant in place of it.

`RetainedHost::request_capture` schedules an ordinary capture for a retained generation. The outcome arrives in `RetainedEvent::Capture`. Ordinary captures can also run windowless, so a successful capture alone does not establish that a drawable was handed to the window system.

For the first native drawable of a scene replacement, queue the replacement in `RetainedDriver::update`, read the new `host.accepted_generation()`, and call `host.request_first_presented_drawable(generation)` in that same update. Handle `RetainedEvent::FirstPresentedDrawable` for that generation. Successful completion returns the frame number and pixels after the presenting submission hands off the drawable. Handle a failure without substituting a capture of another frame. See the [scene-viewer capture contract](../crates/scene-viewer/README.md#first-native-drawable-readback) for details.

For UI text, enable the `ui` feature, register a TrueType font in a `FontBook`, add `Canvas`, `RectTransform` and `Text` components, and append `extract_ui` output to the plan with `presentation::extraction::append_ui`.

For a caller-owned immediate overlay without Canvas objects, see
[Drawing an immediate overlay](immediate-ui.md). It builds a detached presentation
for the existing retained compositor.

## Draw a 3D scene

3D content goes through `RenderScene`, a validated description of meshes, materials, textures, terrain, lights and effects. A game builds one with the constructors in `worldrunner::scene::plan` and hands it to `RetainedHost::new` for a window, or to `worldrunner::scene::gpu::offscreen::capture_scene` for a headless image. The same `RetainedDriver` that draws a 2D world edits a 3D scene: `RetainedUpdate::Add`, `Replace`, `Remove` and `Objects` move, add and hide instances without re-uploading the scene, and `RetainedUpdate::Camera` moves the camera. The host leaves camera control to the game; `OrbitNavigation` turns the window's pointer, wheel and the R and Home keys into orbit poses.

The viewer example in `crates/worldrunner/examples/scene-viewer.rs` builds a scene with meshes, terrain, water and shadows from code, and orbits it with `OrbitNavigation`. It is the best reference for the scene API. [Rendering features](rendering.md) lists what a scene can turn on.

### Change effects within the census

`viewer.apply(RetainedUpdate::Settings(...))` queues a settings change.
The viewer checks the memory needed to keep the current scene while preparing its replacement.
If that peak exceeds the presentation cap or the free device memory, the last published scene stays available.
`ViewerOptions::presentation_cap_bytes` sets the cap; `None` means 1 GiB.
Your driver receives `RetainedEvent::SettingsRefused` with the refused generation and the memory refusal.
The viewer skips that submission. `WindowlessRetained::frame` returns `Ok(false)` and the next frame can run another update.
Base your next edit on that scene and resubmit any changes that depended on the refused settings.

### Set a material's emission colour

Use `material.with_emission_color(SceneEmissionColor::new([2_500_000, 625_000, 0])?)`
with `SceneEmissionColor` from `worldrunner::scene::plan` to make a dark surface
glow orange. The values are linear RGB in millionths, with a maximum of 64.0 per
channel. The material's scalar self-illumination map controls where it glows.
Without a map or packed emission lane, the colour glows across the entire surface.
Use `material.without_emission_color()` to clear an existing override and restore
albedo modulation by the map. Set an explicit black colour to suppress emission
while keeping the map. Terrain and decals do not support emission colour.

### Make a mesh translucent

Set the material alpha mode and enable mesh alpha on the `SceneEffects` you supply to the scene:

```rust
use worldrunner::scene::plan::{SceneAlphaMode, SceneBlend, SceneBlendKind, SceneEffects};

let glass_alpha = SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight));
let effects = SceneEffects::with_mesh_alpha(effects, true);
```

Use `glass_alpha` for `SceneMaterialParts::alpha_mode` and call
`material.with_alpha_factor(350_000)?` for 35 percent opacity with an opaque albedo texture.
Set `SceneMaterialParts::double_sided` to see the pane from both sides.
The stock compositor sorts blended objects again when the camera or their placements move.
See [blended meshes](rendering.md#blended-meshes) for the depth, shadow and blend rules.

### Add or update local lights

Start with a scene that has `SceneEffects` so its materials are lit. Use
`RenderScene::with_local_lights` at construction and
`RetainedUpdate::LocalLights` in `RetainedDriver::update`. The update replaces
the entire set in generation order without re-uploading meshes or materials.
Pass `SceneLocalLights::empty()` to remove every lamp, or set a lamp's intensity
to zero to switch it off without removing it from the authored set.

```rust
use worldrunner::scene::plan::{
    SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights,
    SceneTint, SceneValidationError,
};

fn lamps(intensity_micro: u32) -> Result<SceneLocalLights, SceneValidationError> {
    let lamp = SceneLocalLight::new(SceneLocalLightParts {
        kind: SceneLocalLightKind::Point,
        position_millimeters: [0, 0, 2_000],
        color: SceneTint::new([1_000_000, 300_000, 150_000])?,
        intensity_micro,
        range_millimeters: 5_000,
        decay_micro: 2_000_000,
        specular_scale_micro: 1_000_000,
        layer_mask: 1,
    })?;
    SceneLocalLights::new(vec![lamp])
}
```

For example, install `scene.with_local_lights(lamps(4_000_000)?)?` at startup
and apply `viewer.apply(RetainedUpdate::LocalLights(lamps(2_000_000)?))?` to
fade the lamp to half intensity. To restrict an object's receivers, use
`object.with_light_layer_mask(mask)`. For a spot, pass
`SceneLocalLightKind::Spot(SceneSpotCone::new(direction, inner, outer, exponent)?)`.
The `SceneDirection` points from the lamp into the scene. The angles are
half-angles in millidegrees with `0 <= inner < outer <= 90_000`, and the
angular exponent is positive and measured in millionths.

## Loading glTF

Enable the `gltf` feature to load self-contained GLB assets directly. It does not require a GPU or an import step. Enable `scene` as well to render the loaded data.

```rust
use worldrunner::gltf::{GltfOptions, GltfSpace, load_glb_path};

fn inspect(path: &std::path::Path) -> Result<(), worldrunner::gltf::GltfError> {
    let asset = load_glb_path(path, GltfOptions { space: GltfSpace::EngineScene, ..GltfOptions::default() })?;
    for (world, primitive, material) in asset.instances() {
        println!("{:?}: {} vertices at {:?}",
            material.name, primitive.positions().len(), world.w_axis.truncate());
    }
    Ok(())
}
```

- `load_glb` takes a byte slice. `load_glb_path` reads a file. The returned asset owns the node, mesh, material and texture tables. Use `node_named`, `mesh_named` and `world_transform` to select parts, or `instances` to iterate primitives for every mesh-bearing node in file order, including nodes outside the default glTF scene. Use `scenes`, `default_scene` and `scene_instances` to select one scene instead.
- `GltfSpace::Authored` keeps the floating-point positions, bounds and node translations Y-up in metres. `GltfSpace::EngineScene` rotates them to right-handed Z-up and scales them to millimetres. The axis change preserves winding. Separately, rounding to the whole millimetres stored by `SceneMesh` can collapse or reverse individual triangles. For scene placement after loading with `EngineScene`, pass the world matrix to `SceneTransform::from_matrix(world, 1.0)`.
- The loader accepts triangle lists, strips and fans, including sparse vertex and index streams. To use quantized attributes, declare `KHR_mesh_quantization` in both `extensionsUsed` and `extensionsRequired`. Positions and UVs accept raw or normalized signed or unsigned bytes and shorts. Normals and tangents accept normalized signed bytes and shorts. Apply the node world matrix once for placement, including any scale and offset used to decode positions. Accessor bounds do not rescale the mesh.
- `GltfOptions::limits` bounds one load. Raising `max_buffers` above one has no effect because multiple buffers are unsupported. Defaults are 256 MiB encoded input, 512 MiB of decoded RGBA8 textures including mips, four million vertices including generated splits, and twelve million indices. The texture budget charges each source image once per colour space before decoding, including images that deduplicate after decoding.
- Textures are decoded from embedded PNG or JPEG into RGBA8 with a complete mip chain. Base colour, emissive, specular colour and sheen colour use sRGB; scalar and data maps use linear. Identical decoded images share a texture handle within a colour space. Samplers belong to texture bindings, not decoded texture table entries. Texture bindings expose their sampler, UV set and `KHR_texture_transform`. The loader retains full-precision UV0, UV1, any higher UV set a material references, and the first vertex colour stream. A missing referenced UV set is a load error.
- When the normal map needs generated tangents, the loader uses its effective UV set and transform. A clearcoat normal map supplies the basis if there is no active core normal map. The area-weighted basis differs from MikkTSpace. Corners with different signs or directions more than five degrees from the group's first frame get separate vertices, with the retained streams remapped together.
  If the projected tangent cannot be normalized, the corner uses an orthonormal fallback direction and still uses the computed `dP/dV` to determine handedness.
- Loading retains raw bindings, alpha mode, emissive RGB and strength, and material extension parameters. `asset.space()` reports the coordinate space, and `asset.into_parts()` moves the scene, mesh, material, texture, node and world-transform tables, the default scene index and required extension list out without cloning.
- Read `material.extensions.volume` for the authored `KHR_materials_volume` thickness factor, linear thickness texture (green channel), attenuation colour and optional distance. An omitted distance means infinite distance. Stock rendering omits volume shading. If thickness rounds to a positive number of millionths, strict conversion rejects it and lossy conversion reports `KHR_materials_volume`.
- For stock rendering, use `asset.stock_primitive(mesh, primitive)` to copy a mesh, or `asset.into_parts()` and `parts.take_stock_primitive(mesh, primitive)` to move it. Both resolve the primitive's own material and white texture. `primitive.into_stock(material, white_texture)` is a material override.
- See [strict stock checks](../crates/render-plan/README.md#strict-stock-checks) for the exact conditions. An omitted sampler filter selects the stock default; the mask check covers the texel alphas, not filtered samples; and the strict tangent check verifies the tangents the file authored, not the ones an exporter computed. Use `asset.validate_stock(primitive)` to check without taking ownership. Use `primitive.into_stock_with_losses(material, white_texture)` to accept the reported approximations. Blend and conflicting UV mappings still return `StockConversionError`.
- Stock supports opaque and masked coverage. It compares the three effective RGB channels after rounding to millionths. If all three round to zero, stock omits emission and does not treat the emissive texture as active. It omits the occlusion binding when its strength rounds to zero millionths. Lossy stock conversion samples occlusion at full strength for intermediate values. With the renderer’s specular occlusion option enabled, stock also attenuates direct light with ambient occlusion, which glTF does not specify. Stock multiplies the emissive factor by emissive strength and uses the resulting linear RGB for emission. Without a texture it emits constantly. Strict conversion refuses effective channels above 64.0 at `emissiveStrength`; lossy conversion caps them at 64.0 and reports `StockLoss::ClampedEmission`. Strict conversion also refuses active emissive textures. Lossy conversion multiplies the effective RGB by the texture’s red channel and reports `StockLoss::TexturedEmission` for the loss of RGB texture variation.
- Static morph targets apply `POSITION`, `NORMAL` and `TANGENT` deltas at load time. Node weights replace mesh defaults, which otherwise start at zero. Nodes with the same source mesh and weights share a pose. Use the mesh index from the node or placement iterator for stock conversion. The original mesh index selects the default pose.
- Draco, KTX2, meshopt, skins, animations, other morph target semantics, points, lines, multiple buffers and URI resources return `GltfError::Unsupported`. Optional Draco, meshopt and Basis Universal remain unsupported even with fallbacks. Differential JPEG is also unsupported. Missing or malformed mesh, buffer, or image data returns a typed load error.

Use the [headless viewer example](../crates/worldrunner/examples/gltf-viewer.rs) to see how to submit meshes and material handles to the stock renderer. With no variant argument, the viewer keeps each primitive's base material:

```sh
cargo run -p worldrunner --no-default-features --features gltf,scene --example gltf-viewer -- asset.glb capture.png
```

To select a material variant, append its zero-based decimal index in the GLB's `KHR_materials_variants` table. The viewer rejects an invalid index or a missing table before requesting a GPU device. Each primitive without a matching entry keeps its base material, including the implicit default. To select the first variant:

```sh
cargo run -p worldrunner --no-default-features --features gltf,scene --example gltf-viewer -- asset.glb capture.png 0
```

Use `--scene` followed by a zero-based authored scene index to choose a scene. It works with or without a variant index. For example, select scene 1 with the base materials:

```sh
cargo run -p worldrunner --no-default-features --features gltf,scene --example gltf-viewer -- asset.glb capture.png --scene 1
```

With `--scene`, the viewer frames and renders only that scene, and rejects an index the asset does not define before requesting a GPU device. Without it, the viewer uses the default scene, the first scene if no default is declared, or all nodes if the asset has no scenes. Before allocating scene objects, it releases decoded textures that the selected scene's resolved stock materials do not use. These include textures used only by other scenes or by effects lost during conversion. Repeated placements share mesh and texture storage. Different morph poses keep distinct geometry, and colour and linear data uses of the same image keep separate mip chains. Loading still validates and charges all images against the texture budget.
For `EXT_mesh_gpu_instancing`, the viewer places each copy on the CPU and frames their combined bounds. It converts each shared mesh once. A mesh with three primitives placed twice counts as six of the viewer's 100,000 primitive placements. The loader separately limits instanced copies across all nodes with `GltfLimits::max_mesh_instances` (100,000 by default).

## Next steps

- [Rendering features](rendering.md) describes the 2D and 3D renderer options.
- [Writing C# scripts](csharp-games.md) shows how `MonoBehaviour` code runs on this same world.
- The [developer documentation](../dev-docs/README.md) has the exact contracts for scheduling, physics, UI and rendering, if you need behavior this page does not cover.
