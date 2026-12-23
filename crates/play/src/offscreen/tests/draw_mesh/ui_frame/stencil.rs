//! Stencil masks: a mask's stencil write clips its children, a pop draw ends the mask, and
//! stencil does not carry into the next frame.

use super::super::super::gpu::{shader, vector};
use super::super::super::support::{available, world};
use super::super::{
    PassSpec, SyntheticShader, fixed, no_cull, parameters, synthetic_shader, variant,
};
use super::{BLUE, GREEN, RED, World, draw, flat, frame_snapshot, material, plan, quad, stored};
use crate::offscreen::frame::adapt_snapshot;
use crate::offscreen::ids;
use crate::offscreen::ui_frame::scratch_id;
use crate::offscreen::{FrameWork, Settings};
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_render_program::unity::synthetic::shaders::POSITION_AND_UV;
use worldrunner_world_simulation::graphics::{MaterialEdit, PropertyValue};

fn screen_pixel(
    atlas: &super::Atlas,
    atlas_origin: [u32; 4],
    bounds: [u32; 4],
    x: u32,
    y: u32,
) -> [u8; 4] {
    let [left, top, width, height] = bounds;
    assert!(
        x >= left && x < left + width,
        "x {x} outside run bounds {bounds:?}"
    );
    assert!(
        y >= top && y < top + height,
        "y {y} outside run bounds {bounds:?}"
    );
    atlas.at(atlas_origin[0] + x - left, atlas_origin[1] + y - top)
}

const WGSL: &str = "
struct Material { tint: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    clip.y = -clip.y;
    return VOut(clip, uv);
}
@fragment fn fs_tint(in: VOut) -> @location(0) vec4<f32> { return material.tint; }";

pub(in super::super) fn stencil_mask_shader() -> SyntheticShader {
    let mut spec = variant(&[], WGSL, "fs_tint", parameters());
    spec.channels = POSITION_AND_UV.to_vec();
    let mut shader = no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![spec],
        }],
    ));
    let state = &mut shader.shader.parsed.sub_shaders[0].passes[0].state;
    state.depth.write = fixed(0.0);
    state.depth.test = fixed(0.0);
    state.blend[0].color_mask.property = Some("_ColorMask".into());
    state.stencil.reference.property = Some("_Stencil".into());
    state.stencil.both.pass.property = Some("_StencilOp".into());
    state.stencil.both.compare.property = Some("_StencilComp".into());
    state.stencil.read_mask.property = Some("_StencilReadMask".into());
    state.stencil.write_mask.property = Some("_StencilWriteMask".into());
    shader
}

/// The mask shader with `ZTest LEqual` and `ZWrite Off`.
pub(in super::super) fn depth_tested_shader() -> SyntheticShader {
    let mut shader = stencil_mask_shader();
    shader.shader.parsed.sub_shaders[0].passes[0]
        .state
        .depth
        .test = fixed(4.0);
    shader
}

fn stencil_material(
    world: &mut World,
    name: &str,
    tint: [f32; 4],
    properties: &[(&str, f32)],
) -> super::MaterialId {
    let shader_id = shader(world, name);
    let id = world.create_material(shader_id).unwrap();
    vector(world, id, "_Tint", tint);
    for (name, value) in properties {
        world
            .edit_material(
                id,
                MaterialEdit::Property(PropertyValue::Float((*name).into(), *value)),
            )
            .unwrap();
    }
    id
}

fn mask_material(
    world: &mut World,
    tint: [f32; 4],
    properties: &[(&str, f32)],
) -> super::MaterialId {
    stencil_material(world, "ui_stencil_mask", tint, properties)
}

fn write_material(world: &mut World, tint: [f32; 4]) -> super::MaterialId {
    mask_material(
        world,
        tint,
        &[
            ("_ColorMask", 0.),
            ("_Stencil", 1.),
            ("_StencilOp", 2.),
            ("_StencilComp", 8.),
            ("_StencilReadMask", 255.),
            ("_StencilWriteMask", 1.),
        ],
    )
}

fn child_material(world: &mut World, tint: [f32; 4]) -> super::MaterialId {
    stencil_material(
        world,
        "ui_stencil_child",
        tint,
        &[
            ("_ColorMask", 15.),
            ("_Stencil", 1.),
            ("_StencilOp", 0.),
            ("_StencilComp", 3.),
            ("_StencilReadMask", 3.),
            ("_StencilWriteMask", 0.),
        ],
    )
}

fn pop_material(world: &mut World, tint: [f32; 4]) -> super::MaterialId {
    stencil_material(
        world,
        "ui_stencil_pop",
        tint,
        &[
            ("_ColorMask", 0.),
            ("_Stencil", 1.),
            ("_StencilOp", 1.),
            ("_StencilComp", 8.),
            ("_StencilReadMask", 255.),
            ("_StencilWriteMask", 1.),
        ],
    )
}

fn plain_material(world: &mut World, tint: [f32; 4]) -> super::MaterialId {
    stencil_material(
        world,
        "ui_stencil_plain",
        tint,
        &[
            ("_ColorMask", 15.),
            ("_Stencil", 0.),
            ("_StencilOp", 0.),
            ("_StencilComp", 8.),
            ("_StencilReadMask", 3.),
            ("_StencilWriteMask", 0.),
        ],
    )
}

#[test]
fn a_mask_writes_stencil_and_clips_a_larger_child_to_the_mask() {
    let mut world = world();
    let mask = mask_material(
        &mut world,
        [1., 0., 0., 1.],
        &[
            ("_ColorMask", 15.),
            ("_Stencil", 1.),
            ("_StencilOp", 2.),
            ("_StencilComp", 8.),
            ("_StencilReadMask", 255.),
            ("_StencilWriteMask", 1.),
        ],
    );
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, mask)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, child)), None, [3., 3., 5., 5.]),
    ]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    let run = &layers.runs[0];
    assert_eq!(
        screen_pixel(&atlas, run.atlas, run.bounds, 2, 2),
        RED,
        "visible mask outside child"
    );
    assert_eq!(
        screen_pixel(&atlas, run.atlas, run.bounds, 4, 4),
        GREEN,
        "child inside mask"
    );
    assert_eq!(
        screen_pixel(&atlas, run.atlas, run.bounds, 7, 7),
        [0, 0, 0, 0],
        "child outside mask"
    );
}

#[test]
fn a_mask_with_color_mask_zero_clips_its_child_and_leaves_no_colour() {
    let mut world = world();
    let mask = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, mask)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, child)), None, [3., 3., 5., 5.]),
    ]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 4, 4),
        GREEN,
        "child inside the mask is drawn"
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 2, 2),
        [0, 0, 0, 0],
        "mask writes no colour of its own"
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 7, 7),
        [0, 0, 0, 0],
        "child outside mask is clipped"
    );
}

#[test]
fn a_sibling_after_the_mask_children_is_not_clipped_by_the_pop() {
    let mut world = world();
    let mask = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let pop = pop_material(&mut world, [1., 1., 1., 1.]);
    let sibling = plain_material(&mut world, [0., 0., 1., 1.]);
    let after_pop = child_material(&mut world, [1., 1., 0., 1.]);
    let (presentation, layers) = plan(vec![
        quad(Some(material(&world, mask)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, child)), None, [0., 0., 8., 8.]),
        quad(Some(material(&world, pop)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, sibling)), None, [0., 0., 8., 8.]),
        quad(Some(material(&world, after_pop)), None, [0., 0., 8., 8.]),
    ]);
    let atlas = draw(&mut world, &presentation, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 0, 0),
        BLUE,
        "sibling after pop is not clipped"
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 3, 3),
        BLUE,
        "post-pop stencil test rejects a later draw"
    );
}

#[test]
fn nested_masks_clip_to_the_intersection() {
    let mut world = world();
    let outer = write_material(&mut world, [1., 0., 0., 1.]);
    let inner = mask_material(
        &mut world,
        [1., 0., 0., 1.],
        &[
            ("_ColorMask", 0.),
            ("_Stencil", 3.),
            ("_StencilOp", 2.),
            ("_StencilComp", 3.),
            ("_StencilReadMask", 1.),
            ("_StencilWriteMask", 2.),
        ],
    );
    let child = stencil_material(
        &mut world,
        "ui_stencil_child",
        [0., 1., 0., 1.],
        &[
            ("_ColorMask", 15.),
            ("_Stencil", 3.),
            ("_StencilOp", 0.),
            ("_StencilComp", 3.),
            ("_StencilReadMask", 3.),
            ("_StencilWriteMask", 0.),
        ],
    );
    let pop = pop_material(&mut world, [1., 1., 1., 1.]);
    let inner_pop = stencil_material(
        &mut world,
        "ui_stencil_pop",
        [1., 1., 1., 1.],
        &[
            ("_ColorMask", 0.),
            ("_Stencil", 1.),
            ("_StencilOp", 1.),
            ("_StencilComp", 3.),
            ("_StencilReadMask", 1.),
            ("_StencilWriteMask", 2.),
        ],
    );
    let outer_child = stencil_material(
        &mut world,
        "ui_stencil_child",
        [0., 0., 1., 1.],
        &[
            ("_ColorMask", 15.),
            ("_Stencil", 1.),
            ("_StencilOp", 0.),
            ("_StencilComp", 3.),
            ("_StencilReadMask", 3.),
            ("_StencilWriteMask", 0.),
        ],
    );
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, outer)), None, [1., 1., 6., 6.]),
        quad(Some(material(&world, inner)), None, [3., 3., 4., 4.]),
        quad(Some(material(&world, child)), None, [0., 0., 8., 8.]),
        quad(Some(material(&world, inner_pop)), None, [3., 3., 4., 4.]),
        quad(Some(material(&world, outer_child)), None, [0., 0., 5., 8.]),
        quad(Some(material(&world, pop)), None, [1., 1., 6., 6.]),
    ]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 4, 4),
        BLUE,
        "outer child draws after inner pop"
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 2, 2),
        BLUE,
        "outer child draws outside inner mask"
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 6, 4),
        GREEN,
        "outer child does not cover this pixel"
    );
    assert_eq!(
        screen_pixel(&atlas, layers.runs[0].atlas, layers.runs[0].bounds, 0, 0),
        [0, 0, 0, 0],
        "outside both masks"
    );
}

#[test]
fn a_mask_and_child_in_different_runs_still_clip() {
    let mut world = world();
    let mask = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let pop = pop_material(&mut world, [1., 1., 1., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, mask)), None, [2., 2., 4., 4.]),
        quad(None, None, [0., 0., 1., 1.]),
        quad(Some(material(&world, child)), None, [0., 0., 8., 8.]),
        quad(Some(material(&world, pop)), None, [2., 2., 4., 4.]),
    ]);
    assert!(
        layers.runs.len() >= 2,
        "mask and child are in different runs"
    );
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    let mask_run = layers
        .runs
        .iter()
        .find(|run| run.draws.contains(&0))
        .unwrap();
    let child_run = layers
        .runs
        .iter()
        .find(|run| run.draws.contains(&2))
        .unwrap();
    let overlap_x = mask_run.bounds[0].max(child_run.bounds[0]);
    let overlap_y = mask_run.bounds[1].max(child_run.bounds[1]);
    assert!(overlap_x < mask_run.bounds[0] + mask_run.bounds[2]);
    assert!(overlap_x < child_run.bounds[0] + child_run.bounds[2]);
    assert!(overlap_y < mask_run.bounds[1] + mask_run.bounds[3]);
    assert!(overlap_y < child_run.bounds[1] + child_run.bounds[3]);
    assert_eq!(
        screen_pixel(&atlas, child_run.atlas, child_run.bounds, 3, 3),
        GREEN,
        "child inside the mask is drawn across runs"
    );
    assert_eq!(
        screen_pixel(&atlas, child_run.atlas, child_run.bounds, 0, 0),
        [0, 0, 0, 0],
        "child outside the mask is clipped across runs"
    );
}

#[test]
fn stencil_does_not_carry_into_the_next_frame() {
    let mut world = world();
    let mask = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let (first_plan, first_layers) = plan(vec![quad(
        Some(material(&world, mask)),
        None,
        [2., 2., 4., 4.],
    )]);
    let (second_plan, second_layers) = plan(vec![quad(
        Some(material(&world, child)),
        None,
        [0., 0., 8., 8.],
    )]);
    let (first, first_snapshot, _) = frame_snapshot(&mut world, &first_plan, &first_layers);
    let (second, second_snapshot, _) = frame_snapshot(&mut world, &second_plan, &second_layers);
    let directory = tempfile::tempdir().unwrap();
    let mut host = super::host(super::PlayerKernels::new(directory.path()));
    let meshes = stored([]);
    let first_outcome = host
        .flush_work(
            FrameWork {
                snapshot: &first_snapshot,
                ui: Some(&first),
                batch: crate::offscreen::UiBatch::Whole,
            },
            &first.assets(&meshes),
        )
        .unwrap();
    assert!(
        first_outcome.report.failures.is_empty(),
        "{:?}",
        first_outcome.report.failures
    );
    let second_outcome = host
        .flush_work(
            FrameWork {
                snapshot: &second_snapshot,
                ui: Some(&second),
                batch: crate::offscreen::UiBatch::Whole,
            },
            &second.assets(&meshes),
        )
        .unwrap();
    let texels = super::read_atlas(&mut host, &second, second_snapshot, &meshes);
    let atlas = super::Atlas {
        texels,
        width: second.atlas_size()[0],
        outcome: second_outcome,
    };
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(
        screen_pixel(
            &atlas,
            second_layers.runs[0].atlas,
            second_layers.runs[0].bounds,
            3,
            3
        ),
        super::ZERO,
        "a new frame clears the prior mask stencil"
    );
}

#[test]
fn a_depth_tested_material_draws_every_pixel_in_two_consecutive_frames() {
    let mut world = world();
    let directory = tempfile::tempdir().unwrap();
    let mut host = super::host(super::PlayerKernels::new(directory.path()));
    let meshes = stored([]);
    for (tint, expected) in [([1., 0., 0., 1.], RED), ([0., 1., 0., 1.], GREEN)] {
        let properties = [("_ColorMask", 15.), ("_StencilComp", 8.)];
        let tested = stencil_material(&mut world, "ui_depth_tested", tint, &properties);
        let (plan, layers) = plan(vec![quad(
            Some(material(&world, tested)),
            None,
            [0., 0., 8., 8.],
        )]);
        let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
        let outcome = host
            .flush_work(
                FrameWork {
                    snapshot: &snapshot,
                    ui: Some(&frame),
                    batch: crate::offscreen::UiBatch::Whole,
                },
                &frame.assets(&meshes),
            )
            .unwrap();
        assert!(
            outcome.report.failures.is_empty(),
            "{:?}",
            outcome.report.failures
        );
        let atlas = super::Atlas {
            texels: super::read_atlas(&mut host, &frame, snapshot, &meshes),
            width: frame.atlas_size()[0],
            outcome,
        };
        let [x, y, ..] = layers.runs[0].atlas;
        assert!(
            atlas.is([x, y, 8, 8], expected),
            "every pixel is {expected:?}"
        );
    }
}

#[test]
fn unmasked_ui_draws_the_same_pixels_as_before() {
    let mut world = world();
    let red = flat(&mut world, [1., 0., 0., 1.]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, red)),
        None,
        [2., 2., 4., 4.],
    )]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert!(atlas.is([0, 0, 4, 4], RED));
    assert_eq!(atlas.at(4, 0), [0, 0, 0, 0]);
}


fn camera_list_in_queue(
    world: &mut World,
    camera: worldrunner_world_simulation::ComponentHandle,
    cull_id: u64,
    queue_min: i32,
    queue_max: i32,
) {
    world
        .record_offscreen(
            worldrunner_world_simulation::graphics::OffscreenWork::Cull {
                id: cull_id,
                camera,
                culling_mask: u32::MAX,
                planes: Vec::new(),
                options: 0,
            },
        )
        .unwrap();
    let list = world
        .create_renderer_list(
            worldrunner_world_simulation::graphics::RendererListDesc::Draw {
                cull: cull_id,
                pass_tags: vec!["Alpha".into()],
                queue_min,
                queue_max,
                layer_mask: u32::MAX,
                rendering_layer_mask: u32::MAX,
                sorting: 0,
                per_object: 0,
                override_material: None,
                override_pass: 0,
            },
        )
        .unwrap();
    world
        .record_offscreen(
            worldrunner_world_simulation::graphics::OffscreenWork::DrawRendererList { list },
        )
        .unwrap();
}

#[test]
fn scratch_clear_runs_once_when_camera_ui_is_appended_at_two_work_positions() {
    let mut world = world();
    let camera_object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let first = flat(&mut world, [1., 0., 0., 1.]);
    let second = flat(&mut world, [0., 1., 0., 1.]);
    world
        .edit_material(first, MaterialEdit::RenderQueue(2000))
        .unwrap();
    world
        .edit_material(second, MaterialEdit::RenderQueue(3000))
        .unwrap();
    camera_list_in_queue(&mut world, camera, 1, 0, 2500);
    camera_list_in_queue(&mut world, camera, 2, 2501, 5000);
    let owner = Some(CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 1.,
    });
    let mut first_draw = quad(Some(material(&world, first)), None, [0., 0., 4., 4.]);
    first_draw.canvas_camera = owner;
    let mut second_draw = quad(Some(material(&world, second)), None, [4., 0., 4., 4.]);
    second_draw.canvas_camera = owner;
    let (plan, layers) = plan(vec![first_draw, second_draw]);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let mut ready = available(&snapshot, 1, &[]);
    for mesh in frame.meshes() {
        ready.meshes.insert(mesh);
        ready.sub_meshes.insert(mesh, vec![6]);
    }
    let adapted = adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: Some(&frame),
            batch: crate::offscreen::UiBatch::Whole,
        },
        &ready,
        &Settings::default(),
        false,
        None,
    );
    assert!(adapted.ui_error.is_none(), "{:?}", adapted.ui_error);
    let scratch_target = ids::render_texture(scratch_id());
    let scratch_draws = adapted
        .frame
        .records
        .iter()
        .filter(|record| {
            matches!(record, Record::Draws(_)) && record.target() == Some(scratch_target)
        })
        .count();
    assert!(
        scratch_draws >= 2,
        "UI reached multiple work positions: {scratch_draws}"
    );
    let clears = adapted.frame.records.iter().filter(|record| {
        matches!(record, Record::Clear { target, clear } if target.colors[0].texture == scratch_target && clear.depth.is_some() && clear.stencil == Some(0))
    }).count();
    assert_eq!(clears, 1, "one combined depth/stencil clear for the frame");
}

#[test]
fn camera_canvas_mask_child_and_pop_keep_canvas_order_in_one_list() {
    let mut world = world();
    let camera_object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let push = flat(&mut world, [1., 0., 0., 1.]);
    let child = flat(&mut world, [0., 1., 0., 1.]);
    let pop = flat(&mut world, [0., 0., 1., 1.]);
    for id in [push, child, pop] {
        world
            .edit_material(id, MaterialEdit::RenderQueue(3000))
            .unwrap();
    }
    camera_list_in_queue(&mut world, camera, 1, 2501, 5000);
    let owner = Some(CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 1.,
    });
    let mut draws = [push, child, pop]
        .into_iter()
        .enumerate()
        .map(|(order, id)| {
            let mut draw = quad(Some(material(&world, id)), None, [0., 0., 4., 4.]);
            draw.canvas_camera = owner;
            draw.hierarchy_order = order;
            draw
        })
        .collect::<Vec<_>>();
    draws[2].pop_of = Some(0);
    let (plan, layers) = plan(draws);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let mut ready = available(&snapshot, 1, &[]);
    for mesh in frame.meshes() {
        ready.meshes.insert(mesh);
        ready.sub_meshes.insert(mesh, vec![6]);
    }
    let adapted = adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: Some(&frame),
            batch: crate::offscreen::UiBatch::Whole,
        },
        &ready,
        &Settings::default(),
        false,
        None,
    );
    assert!(adapted.ui_error.is_none(), "{:?}", adapted.ui_error);
    let scratch_target = ids::render_texture(scratch_id());
    let actual: Vec<_> = adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) if list.target.colors[0].texture == scratch_target => Some(
                list.draws
                    .iter()
                    .filter_map(|draw| draw.material)
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        actual,
        [
            ids::material(push),
            ids::material(child),
            ids::material(pop)
        ]
    );
}

#[test]
fn scratch_target_has_stencil_and_the_frame_clears_it_once() {
    let mut world = world();
    let red = flat(&mut world, [1., 0., 0., 1.]);
    let green = flat(&mut world, [0., 1., 0., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, red)), None, [2., 2., 4., 4.]),
        quad(None, None, [0., 0., 1., 1.]),
        quad(Some(material(&world, green)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, red)), None, [2., 2., 4., 4.]),
    ]);
    assert!(
        layers.runs.len() >= 2,
        "overlapping runs split across scratch batches"
    );
    let (mut frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let [atlas, scratch] = frame.render_textures_mut();
    assert_eq!(atlas.depth_bits, 0, "atlas needs no stencil");
    assert_eq!(scratch.depth_bits, 24, "scratch carries the stencil");
    let mut available = available(&snapshot, 1, &[]);
    for mesh in frame.meshes() {
        available.meshes.insert(mesh);
        available.sub_meshes.insert(mesh, vec![6]);
    }
    let adapted = adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: Some(&frame),
            batch: crate::offscreen::UiBatch::Whole,
        },
        &available,
        &Settings::default(),
        false,
        None,
    );
    assert!(adapted.ui_error.is_none(), "{:?}", adapted.ui_error);
    let clears: Vec<_> = adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Clear { target, clear } => Some((target.colors[0].texture, clear.clone())),
            _ => None,
        })
        .collect();
    let scratch_target = ids::render_texture(scratch_id());
    assert_eq!(
        clears
            .iter()
            .filter(|(target, clear)| *target == scratch_target && clear.stencil.is_some())
            .count(),
        1,
        "stencil is cleared once per frame across multiple batches"
    );
    let scratch_clear = clears
        .iter()
        .find(|(target, clear)| *target == scratch_target && clear.stencil == Some(0))
        .expect("the scratch clear zeroes stencil");
    assert_eq!(scratch_clear.1.depth, Some(1.));
    assert!(
        scratch_clear.1.color.is_none(),
        "stencil clear preserves scratch colour"
    );
}
