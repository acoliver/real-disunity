use super::{CoverageCache, UiOverlay};
use std::collections::BTreeMap;
use std::sync::Arc;
use worldrunner_render_plan::SceneTexture;
use worldrunner_world_simulation::presentation::CoverageTexture;
use worldrunner_world_simulation::ui::UiTexture;
use worldrunner_world_simulation::ui::presentation::{
    UiDraw, UiDrawKind, UiLayers, UiPresentation,
};

fn text_draw(coverage: u64) -> UiDraw {
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Text,
        depth_test: false,
        triangle_uv: None,
        corners: [[0., 0., 0.], [8., 0., 0.], [8., 8., 0.], [0., 8., 0.]],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.0,
        corner_colors: None,
        extra_uv: Default::default(),
        distance_field: None,
        texture: Some(UiTexture::Coverage(coverage)),
        material: None,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        pop_of: None,
        clip_rect: [0, 0, 8, 8],
    }
}

fn atlas(width: u32, height: u32, fill: u8) -> CoverageTexture {
    let bytes: Arc<[u8]> = vec![fill; (width * height) as usize].into();
    CoverageTexture {
        width,
        height,
        bytes,
    }
}

fn presentation(atlases: &[(u64, CoverageTexture)]) -> UiPresentation {
    UiPresentation {
        draws: atlases.iter().map(|(id, _)| text_draw(*id)).collect(),
        coverage: atlases.iter().cloned().collect(),
        ..UiPresentation::default()
    }
}

fn rebuild(plan: &UiPresentation, cache: &mut CoverageCache) -> UiOverlay {
    UiOverlay::from_presentation_cached(plan, &BTreeMap::new(), &UiLayers::default(), cache)
        .unwrap()
}

fn rgba(texture: &SceneTexture) -> &[u8] {
    match texture {
        SceneTexture::Sampled { texture, .. } => rgba(texture),
        SceneTexture::Texels { bytes, .. } => bytes,
        other => panic!("expected texels, got {other:?}"),
    }
}

#[test]
fn an_unchanged_atlas_gives_the_same_texture_on_every_rebuild() {
    let plan = presentation(&[(1, atlas(2, 2, 9))]);
    let mut cache = CoverageCache::default();
    let first = rebuild(&plan, &mut cache);
    let second = rebuild(&plan.clone(), &mut cache);
    assert!(Arc::ptr_eq(&first.textures[0], &second.textures[0]));
    assert_eq!(rgba(&first.textures[0]), [255, 255, 255, 9].repeat(4));
}

#[test]
fn a_changed_atlas_is_expanded_once_into_a_new_texture() {
    let mut cache = CoverageCache::default();
    let first = rebuild(&presentation(&[(1, atlas(2, 1, 9))]), &mut cache);
    let changed = presentation(&[(1, atlas(2, 1, 40))]);
    let second = rebuild(&changed, &mut cache);
    let third = rebuild(&changed, &mut cache);
    assert!(!Arc::ptr_eq(&first.textures[0], &second.textures[0]));
    assert_eq!(rgba(&second.textures[0]), [255, 255, 255, 40].repeat(2));
    assert!(Arc::ptr_eq(&second.textures[0], &third.textures[0]));
}

#[test]
fn two_ids_over_one_allocation_share_one_texture() {
    let shared = atlas(2, 2, 3);
    let plan = presentation(&[(1, shared.clone()), (2, shared)]);
    let shown = rebuild(&plan, &mut CoverageCache::default());
    assert!(Arc::ptr_eq(&shown.textures[0], &shown.textures[1]));
}

#[test]
fn an_atlas_the_next_rebuild_does_not_use_is_dropped() {
    let (kept, left) = (atlas(2, 2, 1), atlas(1, 1, 2));
    let mut cache = CoverageCache::default();
    rebuild(
        &presentation(&[(1, kept.clone()), (2, left.clone())]),
        &mut cache,
    );
    assert_eq!(cache.len(), 2);
    let both = rebuild(&presentation(&[(1, kept.clone())]), &mut cache);
    assert_eq!(cache.len(), 1);
    let again = rebuild(&presentation(&[(1, kept), (2, left)]), &mut cache);
    assert_eq!(cache.len(), 2);
    assert!(Arc::ptr_eq(&both.textures[0], &again.textures[0]));
}

#[test]
fn an_equal_atlas_in_a_new_allocation_is_expanded_again() {
    let mut cache = CoverageCache::default();
    let first = rebuild(&presentation(&[(1, atlas(2, 2, 5))]), &mut cache);
    let second = rebuild(&presentation(&[(1, atlas(2, 2, 5))]), &mut cache);
    assert!(!Arc::ptr_eq(&first.textures[0], &second.textures[0]));
    assert_eq!(first.textures[0], second.textures[0]);
}

#[test]
fn a_failed_rebuild_keeps_the_cache_for_the_next_one() {
    let plan = presentation(&[(1, atlas(2, 2, 5))]);
    let mut cache = CoverageCache::default();
    let first = rebuild(&plan, &mut cache);
    let mut broken = presentation(&[(1, atlas(2, 2, 5))]);
    broken.draws.push(text_draw(77));
    UiOverlay::from_presentation_cached(
        &broken,
        &BTreeMap::new(),
        &UiLayers::default(),
        &mut cache,
    )
    .unwrap_err();
    let after = rebuild(&plan, &mut cache);
    assert!(Arc::ptr_eq(&first.textures[0], &after.textures[0]));
}
