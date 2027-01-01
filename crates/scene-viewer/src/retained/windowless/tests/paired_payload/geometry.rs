use std::{collections::BTreeMap, sync::Arc};
use worldrunner_render_scene::simulation::UiOverlay;
use worldrunner_world_simulation::graphics::MaterialId;
use worldrunner_world_simulation::ui::presentation::{
    UiDraw, UiDrawKind, UiLayers, UiMaterial, UiPresentation,
};

fn draw(rect: [u32; 4], order: i32, color: [f32; 4]) -> UiDraw {
    let [x, y, w, h] =
        rect.map(|value| f32::from(u16::try_from(value).expect("fixture coordinates fit in u16")));
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [
            [x, y, 0.],
            [x + w, y, 0.],
            [x + w, y + h, 0.],
            [x, y + h, 0.],
        ],
        uv_rect: [0., 0., 1., 1.],
        color,
        desaturation: 0.,
        gamma: 1.0,
        distance_field: None,
        corner_colors: None,
        extra_uv: Default::default(),
        texture: None,
        material: None,
        sorting_layer: 0,
        sorting_order: order,
        hierarchy_order: 0,
        pop_of: None,
        clip_rect: [0, 0, 64, 64],
    }
}

fn opaque_fixture() -> (UiPresentation, UiLayers) {
    let mut layer = draw([20, 20, 8, 8], 1, [1.; 4]);
    layer.material = Some(UiMaterial {
        id: MaterialId::from_bits(1),
        generation: 1,
    });
    let plan = UiPresentation {
        draws: vec![
            draw([16, 16, 32, 32], 0, [1., 0., 0., 1.]),
            layer,
            draw([26, 26, 8, 8], 2, [1., 1., 0., 1.]),
        ],
        ..UiPresentation::default()
    };
    let layers = plan.layers([64, 64], 8);
    (plan, layers)
}

pub(crate) fn opaque_overlay() -> Arc<UiOverlay> {
    let (plan, layers) = opaque_fixture();
    Arc::new(UiOverlay::from_presentation(&plan, &BTreeMap::new(), &layers).unwrap())
}

#[test]
fn opaque_plan_packs_the_run_into_the_physical_atlas() {
    let (plan, layers) = opaque_fixture();
    assert_eq!(
        layers.atlas_size,
        [8, 8],
        "UV normalization must use the physical atlas extent"
    );
    assert!(layers.too_large.is_empty());
    let [run] = layers.runs.as_slice() else {
        panic!("expected one packed run")
    };
    assert_eq!(run.draws, 1..2);
    assert_eq!(run.clip, [0, 0, 64, 64]);
    assert_eq!(run.bounds, [20, 20, 8, 8]);
    assert_eq!(run.atlas, [0, 0, 8, 8]);
    let [span] = run.spans.as_slice() else {
        panic!("expected one material span")
    };
    assert_eq!(span.draws, 1..2);
    assert_eq!(Some(span.material), plan.draws[1].material);
    assert_eq!(span.texture, None);
}

#[test]
fn opaque_overlay_retains_a_layer_between_two_non_depth_quads() {
    let (plan, _) = opaque_fixture();
    assert_eq!(plan.draws.len(), 3);
    assert!(plan.draws[0].material.is_none());
    assert!(plan.draws[1].material.is_some());
    assert!(plan.draws[2].material.is_none());
    assert_eq!(
        plan.draws
            .iter()
            .map(|draw| draw.sorting_order)
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    let overlay = opaque_overlay();
    assert!(overlay.shows_layers());
    assert_eq!(overlay.quad_count(), 3);
    assert!(!overlay.needs_depth());
    assert!(overlay.targets().is_empty());
}
