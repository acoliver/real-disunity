use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, RenderTextureId};
use worldrunner_world_simulation::presentation::Camera;

use super::super::super::ordered_globals_gpu::set_last;
use super::super::super::support::camera;
use super::super::{
    ARGB32, FRAGMENT, PassSpec, ResourceKind, SyntheticShader, WGSL, binding, no_cull, parameters,
    record, slot, synthetic_shader, target, variant,
};
use super::{
    MESH, Mat4, OffscreenWork, PlayerKernels, RED, TargetRef, TextureRef, UiFrame, World, atlas_id,
    draw_mesh, flat, flush_atlas, host, joined, left_half, material, plan, quad, stored, world,
};
use crate::offscreen::tests::draw_mesh::Meshes;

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

#[test]
fn camera_canvas_samples_globals_at_its_last_draw_and_overlay_samples_at_frame_end() {
    let mut world = world();
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let black = filled(&mut world, [0., 0., 0., 1.]);
    let output = target(&mut world, ARGB32);
    let canvas_camera = new_camera(&mut world);
    let other_camera = new_camera(&mut world);
    let unrendered = new_camera(&mut world);
    set_last(&mut world, TextureRef::Render(black));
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
    set_last(&mut world, TextureRef::Render(red));
    let paint = flat(&mut world, [1.; 4]);
    draw_mesh(&mut world, (MESH, Mat4::IDENTITY), paint, (0, -1));
    set_last(&mut world, TextureRef::Render(black));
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
        is([2, 0, 2, 2], BLACK),
        "overlay draw uses frame-end globals"
    );
    assert!(
        is([4, 0, 2, 2], BLACK),
        "unrendered camera uses frame-end globals"
    );
    assert_eq!(at(0, 0), RED, "camera canvas uses globals at its last draw");
    assert!(is([0, 0, 2, 2], RED));
}

fn authored_atlas(
    frame: &UiFrame,
    snapshot: &GraphicsSnapshot,
    meshes: &Meshes,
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
        .frame(work, &frame.assets(meshes), Settling::Wait, &[])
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
