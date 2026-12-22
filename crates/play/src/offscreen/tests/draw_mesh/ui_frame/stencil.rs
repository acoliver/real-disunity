//! Stencil masks: a mask's stencil write clips its children, a pop draw ends the mask, and
//! stencil does not carry into the next frame.

use worldrunner_render_program::unity::synthetic::shaders::POSITION_AND_UV;
use worldrunner_world_simulation::graphics::{MaterialEdit, PropertyValue};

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

fn write_material(world: &mut World, tint: [f32; 4]) -> super::MaterialId {
    stencil_material(
        world,
        "ui_stencil_mask",
        tint,
        &[
            ("_ColorMask", 0.),
            ("_Stencil", 1.),
            ("_StencilOp", 2.),
            ("_StencilComp", 8.),
            ("_StencilReadMask", 255.),
            ("_StencilWriteMask", 255.),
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
            ("_StencilReadMask", 255.),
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
            ("_StencilWriteMask", 255.),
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
            ("_StencilReadMask", 255.),
            ("_StencilWriteMask", 0.),
        ],
    )
}

#[test]
fn a_mask_writes_stencil_and_clips_a_larger_child_to_the_mask() {
    let mut world = world();
    let mask = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, mask)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, child)), None, [0., 0., 8., 8.]),
    ]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(atlas.at(3, 3), GREEN, "child inside the mask is drawn");
    assert_eq!(
        atlas.at(0, 0),
        [0, 0, 0, 0],
        "child outside the mask is clipped"
    );
    assert_eq!(
        atlas.at(7, 7),
        [0, 0, 0, 0],
        "child outside the mask is clipped"
    );
}

#[test]
fn a_mask_with_color_mask_zero_clips_its_child_and_leaves_no_colour() {
    let mut world = world();
    let mask = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, mask)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, child)), None, [0., 0., 8., 8.]),
    ]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(atlas.at(3, 3), GREEN, "child inside the mask is drawn");
    assert_eq!(
        atlas.at(0, 0),
        [0, 0, 0, 0],
        "mask writes no colour of its own"
    );
}

#[test]
fn a_sibling_after_the_mask_children_is_not_clipped_by_the_pop() {
    let mut world = world();
    let mask = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let pop = pop_material(&mut world, [1., 1., 1., 1.]);
    let sibling = plain_material(&mut world, [0., 0., 1., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, mask)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, child)), None, [0., 0., 8., 8.]),
        quad(Some(material(&world, pop)), None, [2., 2., 4., 4.]),
        quad(Some(material(&world, sibling)), None, [0., 0., 8., 8.]),
    ]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(atlas.at(0, 0), BLUE, "sibling after the pop is not clipped");
    assert_eq!(atlas.at(3, 3), BLUE, "sibling draws over the child");
}

#[test]
fn nested_masks_clip_to_the_intersection() {
    let mut world = world();
    let outer = write_material(&mut world, [1., 0., 0., 1.]);
    let inner = write_material(&mut world, [1., 0., 0., 1.]);
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let pop = pop_material(&mut world, [1., 1., 1., 1.]);
    let (plan, layers) = plan(vec![
        quad(Some(material(&world, outer)), None, [1., 1., 6., 6.]),
        quad(Some(material(&world, inner)), None, [3., 3., 4., 4.]),
        quad(Some(material(&world, child)), None, [0., 0., 8., 8.]),
        quad(Some(material(&world, pop)), None, [3., 3., 4., 4.]),
        quad(Some(material(&world, pop)), None, [1., 1., 6., 6.]),
    ]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(atlas.at(4, 4), GREEN, "inside both masks");
    assert_eq!(
        atlas.at(2, 2),
        [0, 0, 0, 0],
        "inside outer only is clipped by the inner mask"
    );
    assert_eq!(atlas.at(0, 0), [0, 0, 0, 0], "outside both masks");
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
    assert_eq!(
        atlas.at(3, 3),
        GREEN,
        "child inside the mask is drawn across runs"
    );
    assert_eq!(
        atlas.at(0, 0),
        [0, 0, 0, 0],
        "child outside the mask is clipped across runs"
    );
}

#[test]
fn stencil_does_not_carry_into_the_next_frame() {
    let mut world = world();
    let child = child_material(&mut world, [0., 1., 0., 1.]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, child)),
        None,
        [0., 0., 8., 8.],
    )]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    assert_eq!(
        atlas.at(3, 3),
        [0, 0, 0, 0],
        "a fresh frame starts with stencil cleared"
    );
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
    assert_eq!(atlas.at(3, 3), RED);
    assert_eq!(atlas.at(0, 0), [0, 0, 0, 0]);
}

#[test]
fn scratch_target_has_stencil_and_the_frame_clears_it_once() {
    let mut world = world();
    let red = flat(&mut world, [1., 0., 0., 1.]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, red)),
        None,
        [2., 2., 4., 4.],
    )]);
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
            .filter(|(target, _)| *target == scratch_target)
            .count(),
        1,
        "stencil is cleared once per frame"
    );
    assert!(
        clears
            .iter()
            .any(|(target, clear)| *target == scratch_target && clear.stencil == Some(0)),
        "the scratch clear zeroes stencil: {clears:?}"
    );
}
