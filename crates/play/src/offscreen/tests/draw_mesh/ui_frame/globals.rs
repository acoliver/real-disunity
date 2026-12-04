use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::RenderTextureId;
use worldrunner_world_simulation::presentation::Camera;

use super::super::super::ordered_globals_gpu::set_last;
use super::super::super::support::camera;
use super::super::{
    ARGB32, FRAGMENT, PassSpec, ResourceKind, SyntheticShader, WGSL, binding, no_cull, parameters,
    record, slot, synthetic_shader, target, variant,
};
use super::{
    MESH, Mat4, OffscreenWork, RED, TargetRef, TextureRef, World, draw, draw_mesh, flat, left_half,
    material, plan, quad, stored, world,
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
    let atlas = draw(&mut world, &plan, &layers, &stored([(MESH, left_half())]));

    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    assert!(
        atlas.is([2, 0, 2, 2], BLACK),
        "overlay draw uses frame-end globals"
    );
    assert!(
        atlas.is([4, 0, 2, 2], BLACK),
        "unrendered camera uses frame-end globals"
    );
    assert_eq!(
        atlas.at(0, 0),
        RED,
        "camera canvas uses globals at its last draw"
    );
    assert!(atlas.is([0, 0, 2, 2], RED));
}
