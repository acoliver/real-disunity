use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, PropertyValue, RenderTextureId};
use worldrunner_world_simulation::presentation::Camera;

use crate::offscreen::assets::Assets;
use crate::player_textures::FIRST_PLAYER_TEXTURE;

use super::super::super::assets::texture;
use super::super::super::support::{camera, set_global_in_earlier_take, texture_slot};
use super::super::{
    ARGB32, FRAGMENT, PassSpec, ResourceKind, SyntheticShader, WGSL, binding, no_cull, parameters,
    record, slot, stored_assets::Meshes, synthetic_shader, target, variant,
};
use super::{
    Atlas, BLUE, GREEN, MESH, Mat4, OffscreenWork, PlayerKernels, RED, TargetRef, TextureRef,
    UiFrame, World, atlas_id, draw_mesh, flat, flush_atlas, host, joined, left_half, material,
    plan, quad, stored, world,
};

const BLACK: [u8; 4] = [0, 0, 0, 255];

pub(in super::super) fn sampling_passes() -> SyntheticShader {
    let source = format!(
        "{WGSL}\n{}",
        r"
@group(0) @binding(2) var last: texture_2d<f32>;
@group(0) @binding(3) var last_sampler: sampler;
@fragment fn fs_sample(in: VOut) -> @location(0) vec4<f32> {
    return material.tint * textureSampleLevel(last, last_sampler, in.uv, 0.0);
}"
    );
    let mut params = parameters();
    params.bindings.extend([
        binding(
            "_Last",
            slot(0, 2, FRAGMENT),
            ResourceKind::Texture {
                sampler: Some(slot(0, 3, FRAGMENT)),
                dimension: 4,
            },
        ),
        binding("", slot(0, 3, FRAGMENT), ResourceKind::Sampler { state: 0 }),
    ]);
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], &source, "fs_sample", params)],
        }],
    ))
}

fn filled(world: &mut World, value: [f32; 4]) -> RenderTextureId {
    let id = target(world, ARGB32);
    record(
        world,
        OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(id)],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
    record(
        world,
        OffscreenWork::ClearRenderTarget {
            color: true,
            depth: false,
            stencil: false,
            value,
            depth_value: 1.,
            stencil_value: 0,
        },
    );
    id
}

fn new_camera(world: &mut World) -> ComponentHandle {
    camera(
        world,
        Camera::default(),
        glam::Vec3::ZERO,
        glam::Quat::IDENTITY,
    )
}

const RESET: TextureRef = TextureRef::Asset(FIRST_PLAYER_TEXTURE);

fn start_with_asset(world: &mut World) {
    set_global_in_earlier_take(
        world,
        PropertyValue::Texture("_Last".into(), texture_slot(RESET)),
    );
}

fn write_last(world: &mut World, texture: TextureRef) {
    // Preserve every command, even when no draw separates the writes.
    record(
        world,
        OffscreenWork::SetGlobal(PropertyValue::Texture(
            "_Last".into(),
            texture_slot(texture),
        )),
    );
}

fn cull(world: &mut World, camera: ComponentHandle, id: u64) {
    record(
        world,
        OffscreenWork::Cull {
            id,
            camera,
            culling_mask: u32::MAX,
            planes: Vec::new(),
            options: 0,
        },
    );
}

fn sampling_frame(
    world: &mut World,
    cameras: &[Option<ComponentHandle>],
    asset_color: [u8; 4],
) -> (UiFrame, GraphicsSnapshot, Meshes) {
    let sample = super::super::material(world, "ui_global", [1.; 4], [0.; 4]);
    let sampler = Some(material(world, sample));
    let draws = cameras.iter().zip(0_u16..).map(|(&camera, index)| {
        let mut draw = quad(sampler, None, [2. * f32::from(index), 0., 2., 2.]);
        draw.canvas_camera = camera;
        draw
    });
    let (plan, layers) = plan(draws.collect());
    let mut assets = stored([]);
    assets.textures.insert(
        FIRST_PLAYER_TEXTURE,
        texture(4, true, asset_color.repeat(2)),
    );
    let (frame, snapshot, _) = joined(world, &plan, &layers);
    (frame, snapshot, assets)
}

fn sample_atlas(
    world: &mut World,
    cameras: &[Option<ComponentHandle>],
    asset_color: [u8; 4],
) -> Atlas {
    let (frame, snapshot, assets) = sampling_frame(world, cameras, asset_color);
    let atlas = flush_atlas(&frame, snapshot, &assets);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    atlas
}

#[test]
fn camera_canvases_sample_the_frame_grab_before_reset() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let source = new_camera(&mut world);
    let canvas = new_camera(&mut world);
    let other = new_camera(&mut world);
    cull(&mut world, source, 1);
    write_last(&mut world, TextureRef::Render(red));
    cull(&mut world, canvas, 2);
    write_last(&mut world, RESET);
    cull(&mut world, other, 3);

    let atlas = sample_atlas(&mut world, &[Some(canvas), None, Some(other)], BLACK);
    assert!(
        atlas.is([2, 0, 2, 2], BLACK),
        "overlay samples the reset asset"
    );
    assert_eq!(
        atlas.at(0, 0),
        RED,
        "the grab precedes the canvas camera's cull"
    );
    assert!(atlas.is([0, 0, 2, 2], RED));
    assert!(
        atlas.is([4, 0, 2, 2], RED),
        "both camera canvases sample the grab"
    );
}

#[test]
fn camera_canvas_samples_the_unrestored_frame_global() {
    let mut world = world();
    start_with_asset(&mut world);
    let blue = filled(&mut world, [0., 0., 1., 1.]);
    let camera = new_camera(&mut world);
    write_last(&mut world, TextureRef::Render(blue));

    let atlas = sample_atlas(&mut world, &[Some(camera), None], BLACK);
    assert!(atlas.is([0, 0, 2, 2], BLUE), "camera canvas samples blue");
    assert!(atlas.is([2, 0, 2, 2], BLUE), "overlay samples blue");
}

#[test]
fn camera_canvas_keeps_an_unchanged_frame_start_global() {
    let mut world = world();
    start_with_asset(&mut world);
    let camera = new_camera(&mut world);
    cull(&mut world, camera, 1);

    let atlas = sample_atlas(&mut world, &[Some(camera)], BLUE);
    assert!(atlas.is([0, 0, 2, 2], BLUE));
}

fn reset_after_two_writes(world: &mut World) -> ComponentHandle {
    start_with_asset(world);
    let red = filled(world, [1., 0., 0., 1.]);
    let green = filled(world, [0., 1., 0., 1.]);
    let camera = new_camera(world);
    write_last(world, TextureRef::Render(red));
    write_last(world, TextureRef::Render(green));
    cull(world, camera, 1);
    write_last(world, RESET);
    camera
}

#[test]
fn camera_canvas_samples_the_last_different_value_after_a_reset() {
    let mut world = world();
    let camera = reset_after_two_writes(&mut world);
    let atlas = sample_atlas(&mut world, &[Some(camera), None], BLACK);
    assert_eq!(
        atlas.at(0, 0),
        GREEN,
        "green was the last value before the reset"
    );
    assert!(atlas.is([0, 0, 2, 2], GREEN));
    assert!(atlas.is([2, 0, 2, 2], BLACK));
}

#[test]
fn authored_atlas_scopes_the_last_different_value_to_the_camera_canvas() {
    let mut world = world();
    let camera = reset_after_two_writes(&mut world);
    let (frame, snapshot, assets) = sampling_frame(&mut world, &[Some(camera), None], BLACK);
    let (width, texels) = authored_atlas(&frame, &snapshot, &assets);
    for row in 0..2 {
        let start = row * width as usize;
        assert_eq!(&texels[start..start + 4], &[GREEN, GREEN, BLACK, BLACK]);
    }
}

#[test]
fn camera_canvas_uses_the_atlas_value_when_the_frame_started_unset() {
    let mut world = world();
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let camera = new_camera(&mut world);
    let other = new_camera(&mut world);
    cull(&mut world, camera, 1);
    write_last(&mut world, TextureRef::Render(red));
    cull(&mut world, other, 2);
    write_last(&mut world, RESET);

    let atlas = sample_atlas(&mut world, &[Some(camera), None], BLACK);
    assert_eq!(
        atlas.at(0, 0),
        BLACK,
        "black differs from the unset frame start"
    );
    assert!(atlas.is([0, 0, 4, 2], BLACK));
}

#[test]
fn camera_canvas_overlay_and_unrendered_camera_sample_the_atlas_value() {
    let mut world = world();
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let black = filled(&mut world, [0., 0., 0., 1.]);
    let blue = filled(&mut world, [0., 0., 1., 1.]);
    let output = target(&mut world, ARGB32);
    let canvas_camera = new_camera(&mut world);
    let other_camera = new_camera(&mut world);
    let unrendered = new_camera(&mut world);
    write_last(&mut world, TextureRef::Render(black));
    record(
        &mut world,
        OffscreenWork::CameraRender {
            camera: canvas_camera,
            target: output,
        },
    );
    record(
        &mut world,
        OffscreenWork::SetupCamera {
            camera: canvas_camera,
            view: Mat4::IDENTITY.to_cols_array(),
            projection: Mat4::IDENTITY.to_cols_array(),
            target: TargetRef::Render(output),
            buffers: None,
        },
    );
    write_last(&mut world, TextureRef::Render(red));
    let paint = flat(&mut world, [1.; 4]);
    draw_mesh(&mut world, (MESH, Mat4::IDENTITY), paint, (0, -1));
    write_last(&mut world, TextureRef::Render(blue));
    record(
        &mut world,
        OffscreenWork::CameraRender {
            camera: other_camera,
            target: output,
        },
    );

    let sample = super::super::material(&mut world, "ui_global", [1.; 4], [0.; 4]);
    let sampler = Some(material(&world, sample));
    let mut from_camera = quad(sampler, None, [0., 0., 2., 2.]);
    from_camera.canvas_camera = Some(canvas_camera);
    let overlay = quad(sampler, None, [2., 0., 2., 2.]);
    let mut fallback = quad(sampler, None, [4., 0., 2., 2.]);
    fallback.canvas_camera = Some(unrendered);
    // These three draws share a material, texture and clip rectangle.
    let (plan, layers) = plan(vec![from_camera, overlay, fallback]);
    let (frame, snapshot, _) = joined(&mut world, &plan, &layers);
    let meshes = stored([(MESH, left_half())]);
    let atlas = flush_atlas(&frame, snapshot.clone(), &meshes);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    assert_canvas_globals(atlas.width, &atlas.texels);
    let (width, texels) = authored_atlas(&frame, &snapshot, &meshes);
    assert_canvas_globals(width, &texels);
}

fn assert_canvas_globals(width: u32, texels: &[[u8; 4]]) {
    let at = |column, row| texels[(row * width + column) as usize];
    let is = |[x, y, w, h]: [u32; 4], expected| {
        (y..y + h).all(|row| (x..x + w).all(|column| at(column, row) == expected))
    };
    assert!(
        is([2, 0, 2, 2], BLUE),
        "overlay draw uses frame-end globals"
    );
    assert!(
        is([4, 0, 2, 2], BLUE),
        "unrendered camera uses frame-end globals"
    );
    assert_eq!(at(0, 0), BLUE, "camera canvas uses globals at the atlas");
    assert!(is([0, 0, 2, 2], BLUE));
}

fn authored_atlas(
    frame: &UiFrame,
    snapshot: &GraphicsSnapshot,
    assets: &dyn Assets,
) -> (u32, Vec<[u8; 4]>) {
    use crate::offscreen::{FrameWork, Settling, ids};
    use worldrunner_render_scene::compositor::FrameRenderer;
    use worldrunner_scene_viewer::entry_observation::{FrameEntries, FramePlan};

    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let work = FrameWork {
        snapshot,
        ui: Some(frame),
    };
    let (operations, report) = host
        .frame(work, &frame.assets(assets), Settling::Wait, &[])
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.examples);
    let mut operations = operations.unwrap();
    let read = operations
        .read_back(ids::render_texture(atlas_id()), 0, 0)
        .unwrap();
    let runtime = host.runtime_mut();
    let device = runtime.device();
    let mut encoder = runtime.authority().begin(device).unwrap();
    let admitted = operations.admit(&encoder).unwrap();
    let entries: Vec<_> = admitted.entries().collect();
    let plan = FramePlan {
        entries: FrameEntries::Mixed {
            entries: &entries,
            imports: admitted.imports(),
        },
        views: &[],
        requested: &[],
        operations: &[],
    };
    FrameRenderer::new(device)
        .encode_frozen(device, &mut encoder, &plan, &mut [])
        .unwrap();
    encoder.finish().submit().unwrap();
    assert_eq!(read.format(), wgpu::TextureFormat::Rgba8UnormSrgb);
    let [width, _] = read.size();
    let texels = read
        .bytes(device)
        .chunks_exact(4)
        .map(|texel| texel.try_into().unwrap())
        .collect();
    (width, texels)
}
