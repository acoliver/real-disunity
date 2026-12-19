//! A new overlay keeps the previous overlay's GPU texture for an image that did not change, and
//! finds that out without reading the texels when both overlays hold the same allocation.
use crate::{
    device::GpuContext,
    draw::SceneGpu,
    dynamic::{
        count_payload_comparisons, count_quad_packs,
        gpu_work::{GpuWork, measure},
    },
    offscreen::OffscreenTarget,
    renderer::{ScenePipelineOptions, ScenePipelines},
    simulation::UiOverlay,
};
use std::{collections::BTreeMap, sync::Arc};
use worldrunner_render_plan::{SceneTexture, TexelFormat, TextureColorSpace};
use worldrunner_world_simulation::ui::UiTexture;
use worldrunner_world_simulation::ui::presentation::{
    UiDraw, UiDrawKind, UiLayers, UiPresentation,
};

const IMAGE: u64 = 7;

fn texture(value: u8) -> Arc<SceneTexture> {
    Arc::new(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 2,
        height: 2,
        mips: 1,
        bytes: vec![value; 16].into(),
    })
}

fn draw() -> UiDraw {
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [[0., 0., 0.], [4., 0., 0.], [4., 4., 0.], [0., 4., 0.]],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.0,
        corner_colors: None,
        extra_uv: Default::default(),
        distance_field: None,
        texture: Some(UiTexture::Image(IMAGE)),
        material: None,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        clip_rect: [0, 0, 4, 4],
    }
}

fn overlay(textures: &BTreeMap<u64, Arc<SceneTexture>>) -> Arc<UiOverlay> {
    let presentation = UiPresentation {
        draws: vec![draw()],
        ..UiPresentation::default()
    };
    Arc::new(UiOverlay::from_presentation(&presentation, textures, &UiLayers::default()).unwrap())
}

/// Installs `first`, then `second`, and reports the work the second installation does.
fn second_installation(first: &Arc<UiOverlay>, second: &Arc<UiOverlay>) -> Installation {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut scene = SceneGpu::empty(context.device(), context.submission(), &pipelines).unwrap();
    scene
        .set_ui_overlay(context.device(), context.submission(), first, &[])
        .unwrap();
    let mut work = GpuWork::default();
    let mut payload_comparisons = 0;
    let quad_packs = count_quad_packs(|| {
        payload_comparisons = count_payload_comparisons(|| {
            work = measure(|| {
                scene
                    .set_ui_overlay(context.device(), context.submission(), second, &[])
                    .unwrap();
            });
        });
    });
    Installation {
        texture_uploads: work.texture_uploads,
        payload_comparisons,
        quad_packs,
    }
}

struct Installation {
    texture_uploads: usize,
    payload_comparisons: usize,
    quad_packs: usize,
}

#[test]
fn an_unchanged_shared_texture_stays_resident_without_comparing_texels() {
    let textures = BTreeMap::from([(IMAGE, texture(10))]);
    let work = second_installation(&overlay(&textures), &overlay(&textures));
    assert_eq!(work.texture_uploads, 0);
    assert_eq!(work.payload_comparisons, 0);
}

#[test]
fn a_replaced_texture_uploads_again() {
    let mut textures = BTreeMap::from([(IMAGE, texture(10))]);
    let first = overlay(&textures);
    textures.insert(IMAGE, texture(11));
    let work = second_installation(&first, &overlay(&textures));
    assert_eq!(work.texture_uploads, 1);
}

#[test]
fn an_equal_texture_in_a_new_allocation_is_still_found_resident() {
    let mut textures = BTreeMap::from([(IMAGE, texture(10))]);
    let first = overlay(&textures);
    textures.insert(IMAGE, texture(10));
    let work = second_installation(&first, &overlay(&textures));
    assert_eq!(work.texture_uploads, 0);
    assert_eq!(work.payload_comparisons, 1);
}

#[test]
fn a_group_drawn_unchanged_by_the_previous_overlay_is_not_packed_again() {
    let textures = BTreeMap::from([(IMAGE, texture(10))]);
    let work = second_installation(&overlay(&textures), &overlay(&textures));
    assert_eq!(work.quad_packs, 0);
}

#[test]
fn an_equal_texture_in_a_new_allocation_keeps_its_group_unpacked() {
    let mut textures = BTreeMap::from([(IMAGE, texture(10))]);
    let first = overlay(&textures);
    textures.insert(IMAGE, texture(10));
    let work = second_installation(&first, &overlay(&textures));
    assert_eq!(work.quad_packs, 0);
}

#[test]
fn a_replaced_texture_packs_its_group_again() {
    let mut textures = BTreeMap::from([(IMAGE, texture(10))]);
    let first = overlay(&textures);
    textures.insert(IMAGE, texture(11));
    let work = second_installation(&first, &overlay(&textures));
    assert_eq!(work.quad_packs, 1);
}
