//! Draw-time material and global keyword state in authored batch draws.

use worldrunner_render_program::unity::synthetic::dots::keywords::{self, COLOUR, QUALITY};
use worldrunner_world_simulation::graphics::MaterialEdit;

use super::super::{BLUE, MeshChannel, RED};
use super::{COLUMNS, GREEN, MESH, MaterialId, SyntheticShader, World};
use super::{draw_batch, flush, identity_view, instances, scene, shader, stored, tagged, whole};

const WHITE: [u8; 4] = [255; 4];

pub(in crate::offscreen::tests::draw_mesh) fn passes() -> SyntheticShader {
    keywords::passes(COLUMNS)
}

fn colour(world: &mut World, material: MaterialId, enabled: bool) {
    world
        .edit_material(
            material,
            MaterialEdit::Keyword {
                name: COLOUR.into(),
                enabled,
            },
        )
        .unwrap();
}

#[test]
fn a_batch_selects_the_colour_stream_by_the_material_keyword_at_each_draw() {
    let (mut world, target) = scene();
    identity_view(&mut world);
    let shader = shader(&mut world, "dots_keywords");
    let material = world.create_material(shader).unwrap();
    for (column, enabled) in [(0, true), (1, false)] {
        let data = instances(&mut world, &[column], 0);
        colour(&mut world, material, enabled);
        draw_batch(&mut world, material, tagged(data, &["Alpha"]));
    }
    let mut mesh = whole();
    mesh.channels.push(MeshChannel {
        number: 3,
        dimension: 4,
        data: [1.0, 0.0, 0.0, 1.0].repeat(4),
    });
    let run = flush(&mut world, target, &stored([(MESH, mesh)]));
    assert_eq!(run.columns(), [RED, WHITE, GREEN, GREEN]);
}

#[test]
fn a_batch_selects_the_quality_variant_by_the_global_keyword_at_each_draw() {
    let (mut world, target) = scene();
    identity_view(&mut world);
    let shader = shader(&mut world, "dots_keywords");
    let material = world.create_material(shader).unwrap();
    for (column, enabled) in [(0, true), (1, false)] {
        let data = instances(&mut world, &[column], 0);
        world.set_global_keyword(QUALITY, enabled).unwrap();
        draw_batch(&mut world, material, tagged(data, &["Alpha"]));
    }
    let run = flush(&mut world, target, &stored([(MESH, whole())]));
    assert_eq!(run.columns(), [BLUE, WHITE, GREEN, GREEN]);
}

#[test]
fn a_batch_does_not_report_defaulting_a_colour_input_the_variant_omits() {
    let (mut world, target) = scene();
    identity_view(&mut world);
    let shader = shader(&mut world, "dots_keywords");
    let material = world.create_material(shader).unwrap();
    let data = instances(&mut world, &[0, 1], 0);
    draw_batch(&mut world, material, tagged(data, &["Alpha"]));
    colour(&mut world, material, true);
    let mut active = tagged(data, &["Alpha"]);
    active.visible = vec![1];
    draw_batch(&mut world, material, active);
    let run = flush(&mut world, target, &stored([(MESH, whole())]));
    assert_eq!(run.columns(), [WHITE, WHITE, GREEN, GREEN]);
    let defaults = &run.outcome.report.defaulted_channels;
    assert_eq!(defaults.values().sum::<usize>(), 1, "{defaults:?}");
}
