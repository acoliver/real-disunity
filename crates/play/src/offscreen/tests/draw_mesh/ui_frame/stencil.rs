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

#[path = "stencil_ui_default.rs"]
mod ui_default;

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

/// The mask shader with `ZTest LEqual`, and `ZWrite Off` unless the material sets `_ZWrite`.
pub(in super::super) fn depth_tested_shader() -> SyntheticShader {
    let mut shader = stencil_mask_shader();
    let depth = &mut shader.shader.parsed.sub_shaders[0].passes[0].state.depth;
    depth.test = fixed(4.0);
    depth.write.property = Some("_ZWrite".into());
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
            Record::Clear { target, clear } => Some((target.colors[0].texture, *clear)),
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

/// A quad that writes depth and then an overlapping quad at the same depth, either in one
/// scratch batch or, with a default draw between them, in two.
fn draw_at_equal_depth(two_batches: bool) {
    let mut world = world();
    let [writer, tested] = [(RED, 1.), (GREEN, 0.)].map(|(colour, write)| {
        let properties = [
            ("_ColorMask", 15.),
            ("_StencilComp", 8.),
            ("_ZWrite", write),
        ];
        let tint = colour.map(|channel| f32::from(channel) / 255.);
        stencil_material(&mut world, "ui_depth_tested", tint, &properties)
    });
    let mut draws = vec![quad(Some(material(&world, writer)), None, [0., 0., 6., 6.])];
    if two_batches {
        draws.push(quad(None, None, [0., 0., 1., 1.]));
    }
    let second = draws.len();
    draws.push(quad(Some(material(&world, tested)), None, [2., 2., 6., 6.]));
    let (plan, layers) = plan(draws);
    assert_eq!(layers.runs.len(), 1 + usize::from(two_batches));

    let atlas = draw(&mut world, &plan, &layers, &stored([]));

    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    let pixel = |index: usize, x, y| {
        let run = layers
            .runs
            .iter()
            .find(|run| run.draws.contains(&index))
            .unwrap();
        screen_pixel(&atlas, run.atlas, run.bounds, x, y)
    };
    assert_eq!(pixel(second, 3, 3), GREEN, "the second quad is visible");
    assert_eq!(pixel(0, 0, 3), RED, "the depth-writing quad is visible");
}

#[test]
fn a_depth_writing_material_keeps_a_later_equal_depth_draw_in_one_batch() {
    draw_at_equal_depth(false);
}

#[test]
fn a_depth_writing_material_keeps_a_later_equal_depth_draw_in_two_batches() {
    draw_at_equal_depth(true);
}
