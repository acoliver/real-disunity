//! An overlay pass records a pipeline, scissor, bind group or vertex buffer only when it differs
//! from what the pass already holds, and the frame it draws is the one the repeated calls draw.
use super::overlay_stream_gpu_tests::Fixture;
use crate::{
    dynamic::{Recording, Scope, keeping_repeated_sets},
    simulation::UiOverlay,
    upload::MATERIAL_GROUP,
};
use std::{collections::BTreeMap, sync::Arc};
use worldrunner_render_plan::{SceneTexture, TexelFormat, TextureColorSpace};
use worldrunner_world_simulation::ui::{
    UiTexture,
    presentation::{UiDraw, UiDrawKind, UiLayers, UiPresentation},
};

const LEFT: [u32; 4] = [0, 0, 5, 10];
const RIGHT: [u32; 4] = [5, 0, 5, 10];

fn texels(red: u8) -> Arc<SceneTexture> {
    Arc::new(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 2,
        height: 2,
        mips: 1,
        bytes: [red, 90, 40, 255].repeat(4).into(),
    })
}

/// A quad of `size` pixels sampling `image`. Quads of different sizes are different groups.
fn quad(image: u64, size: f32, clip_rect: [u32; 4]) -> UiDraw {
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [
            [0., 0., 0.],
            [size, 0., 0.],
            [size, size, 0.],
            [0., size, 0.],
        ],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.0,
        corner_colors: None,
        extra_uv: Default::default(),
        distance_field: None,
        texture: Some(UiTexture::Image(image)),
        material: None,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        clip_rect,
    }
}

fn overlay(draws: Vec<UiDraw>) -> Arc<UiOverlay> {
    let textures = BTreeMap::from([(1, texels(200)), (2, texels(30))]);
    let presentation = UiPresentation {
        draws,
        ..UiPresentation::default()
    };
    Arc::new(UiOverlay::from_presentation(&presentation, &textures, &UiLayers::default()).unwrap())
}

/// Draws `overlay` and returns the pass's recording and the pixels.
fn drawn(overlay: &Arc<UiOverlay>) -> (Recording, Vec<u8>) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let fixture = Fixture::new();
    let mut scene = fixture.scene(None);
    fixture.install(&mut scene, overlay).unwrap();
    let scope = Scope::begin().expect("no other scope is recording");
    let pixels = fixture.pixels(&scene);
    (scope.finish_recording().expect("scope recorded"), pixels)
}

#[test]
fn groups_sharing_pipeline_scissor_and_material_record_each_once() {
    let all = overlay(vec![
        quad(1, 3., LEFT),
        quad(1, 4., LEFT),
        quad(1, 5., LEFT),
    ]);
    let (recording, _) = drawn(&all);
    assert_eq!(recording.commands.len(), 3);
    let sets = recording.sets;
    assert_eq!(sets.pipeline, 1);
    assert_eq!(sets.scissor, 1);
    assert_eq!(sets.bind_groups[MATERIAL_GROUP as usize], 1);
    // Each group has its own distance style and its own vertex streams.
    assert_eq!(sets.bind_groups[2], 3);
    assert_eq!(sets.vertex_buffers, [3, 3, 3, 3]);
}

#[test]
fn a_group_with_a_different_scissor_or_material_records_that_change() {
    let mixed = overlay(vec![
        quad(1, 3., LEFT),
        quad(1, 4., RIGHT),
        quad(2, 5., RIGHT),
        quad(2, 6., RIGHT),
    ]);
    let (recording, _) = drawn(&mixed);
    assert_eq!(recording.commands.len(), 4);
    let sets = recording.sets;
    assert_eq!(sets.pipeline, 1);
    assert_eq!(sets.scissor, 2);
    assert_eq!(sets.bind_groups[MATERIAL_GROUP as usize], 2);
    assert_eq!(sets.bind_groups[2], 4);
}

#[test]
fn the_frame_equals_the_one_every_repeated_call_draws() {
    let mixed = overlay(vec![
        quad(1, 3., LEFT),
        quad(1, 4., RIGHT),
        quad(2, 5., RIGHT),
        quad(2, 9., LEFT),
    ]);
    let (deduplicated, pixels) = drawn(&mixed);
    let (repeated, expected) = keeping_repeated_sets(|| drawn(&mixed));
    assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0));
    assert_eq!(pixels, expected);
    assert_eq!(deduplicated.commands, repeated.commands);
    assert_eq!(repeated.sets.pipeline, 4);
    assert_eq!(repeated.sets.scissor, 4);
    assert!(deduplicated.sets.pipeline < repeated.sets.pipeline);
}
