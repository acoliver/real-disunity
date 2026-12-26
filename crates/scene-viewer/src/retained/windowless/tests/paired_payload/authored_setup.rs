use crate::RetainedUpdate;
use std::{collections::BTreeMap, sync::Arc};
use worldrunner_render_plan::{RenderScene, SceneGeometry, SceneParts, SceneResources};
use worldrunner_render_scene::simulation::{UiOverlay, WorldSceneContribution};
use worldrunner_world_simulation::{
    ObjectDesc, World, WorldSettings,
    presentation::{Camera, Projection, extraction::extract_world},
    ui::presentation::{UiDraw, UiDrawKind, UiMaterial, UiPresentation},
};

const EXTENT: [u32; 2] = [64, 64];
const PACKING_BUDGET: u32 = 8;
fn material() -> UiMaterial {
    UiMaterial {
        id: worldrunner_world_simulation::graphics::MaterialId::from_bits(1),
        generation: 1,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AuthoredSetupError {
    pub actual_limit: u32,
}

#[derive(Debug)]
pub(super) struct AuthoredSetup {
    pub scene: RenderScene,
    pub updates: [RetainedUpdate; 2],
}

/// Builds the original World then UI updates. The caller supplies the actual device limit after
/// its own initialization and remains responsible for publication and capture identity.
pub(super) fn authored_setup(
    actual_texture_limit: u32,
) -> Result<AuthoredSetup, AuthoredSetupError> {
    if actual_texture_limit < EXTENT[0].max(EXTENT[1]) {
        return Err(AuthoredSetupError {
            actual_limit: actual_texture_limit,
        });
    }

    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![], vec![]).unwrap(),
        geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap();

    let mut world = World::new(WorldSettings::default()).unwrap();
    let camera = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            camera,
            worldrunner_world_simulation::ComponentDesc::Camera(Camera {
                projection: Projection::Orthographic,
                background: [0., 0., 1., 1.],
                ..Camera::default()
            }),
        )
        .unwrap();
    let world =
        WorldSceneContribution::new(extract_world(&world, EXTENT).unwrap(), &BTreeMap::new())
            .unwrap();
    assert!(is_authored_world_payload(&world));

    let presentation = UiPresentation {
        draws: vec![
            draw(None, [16., 16., 32., 32.], 0, [1., 0., 0., 1.]),
            draw(Some(material()), [20., 20., 8., 8.], 1, [1.; 4]),
            draw(None, [26., 26., 8., 8.], 2, [1., 1., 0., 1.]),
        ],
        ..UiPresentation::default()
    };
    let layers = presentation.layers(EXTENT, PACKING_BUDGET);
    assert_eq!(layers.atlas_size, [8, 8]);
    assert_eq!(layers.runs.len(), 1);
    assert_eq!(layers.runs[0].draws, 1..2);
    assert_eq!(layers.runs[0].clip, [0, 0, 64, 64]);
    assert_eq!(layers.runs[0].bounds, [20, 20, 8, 8]);
    assert_eq!(layers.runs[0].atlas, [0, 0, 8, 8]);
    assert_eq!(layers.runs[0].spans.len(), 1);
    assert_eq!(layers.runs[0].spans[0].material, material());
    assert_eq!(layers.runs[0].spans[0].texture, None);
    assert_eq!(layers.runs[0].spans[0].draws, 1..2);
    assert!(layers.too_large.is_empty());

    let overlay = UiOverlay::from_presentation(&presentation, &BTreeMap::new(), &layers).unwrap();
    assert_eq!(overlay.quad_count(), 3);
    assert!(overlay.shows_layers());
    assert!(overlay.targets().is_empty());

    Ok(AuthoredSetup {
        scene,
        updates: [
            RetainedUpdate::World(Arc::new(world)),
            RetainedUpdate::Ui(Arc::new(overlay)),
        ],
    })
}

fn is_authored_world_payload(world: &WorldSceneContribution) -> bool {
    let viewport = world.view.resolved_view().viewport();
    viewport.width == EXTENT[0]
        && viewport.height == EXTENT[1]
        && world.clear.map(f64::to_bits) == [0., 0., 1., 1.].map(f64::to_bits)
        && world.textures.is_empty()
        && world.quads.is_empty()
}

fn draw(material: Option<UiMaterial>, rect: [f32; 4], order: i32, color: [f32; 4]) -> UiDraw {
    let [x, y, width, height] = rect;
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [
            [x, y, 0.],
            [x + width, y, 0.],
            [x + width, y + height, 0.],
            [x, y + height, 0.],
        ],
        uv_rect: [0., 0., 1., 1.],
        color,
        desaturation: 0.,
        gamma: 1.0,
        distance_field: None,
        corner_colors: None,
        extra_uv: Default::default(),
        texture: None,
        material,
        sorting_layer: 0,
        sorting_order: order,
        hierarchy_order: 0,
        pop_of: None,
        clip_rect: [0, 0, EXTENT[0], EXTENT[1]],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authors_empty_plain_world_then_the_three_draw_ui_overlay() {
        let setup = authored_setup(64).unwrap();
        assert!(setup.scene.resources().textures().is_empty());
        assert!(setup.scene.resources().materials().is_empty());
        assert!(setup.scene.geometry().meshes().is_empty());
        assert!(setup.scene.geometry().objects().is_empty());
        assert!(setup.scene.terrain().is_none());
        assert!(setup.scene.effects().is_none());

        let [RetainedUpdate::World(world), RetainedUpdate::Ui(overlay)] = setup.updates else {
            panic!("updates must preserve World then Ui publication order");
        };
        assert_eq!(world.view.resolved_view().viewport().width, 64);
        assert_eq!(world.view.resolved_view().viewport().height, 64);
        assert_eq!(
            world.clear.map(f64::to_bits),
            [0., 0., 1., 1.].map(f64::to_bits)
        );
        assert!(world.textures.is_empty());
        assert!(world.quads.is_empty());
        assert_eq!(overlay.quad_count(), 3);
        assert!(overlay.shows_layers());
        assert!(overlay.targets().is_empty());
    }

    #[test]
    fn a_wrong_world_clear_or_geometry_is_rejected() {
        let setup = authored_setup(64).unwrap();
        let [RetainedUpdate::World(world), _] = setup.updates else {
            panic!("the first update must be World");
        };
        assert!(is_authored_world_payload(&world));

        let mut wrong_clear = (*world).clone();
        wrong_clear.clear = [0., 1., 0., 1.];
        assert!(!is_authored_world_payload(&wrong_clear));

        let mut wrong_geometry = (*world).clone();
        wrong_geometry
            .quads
            .push(worldrunner_render_scene::dynamic::DynamicQuad::default());
        assert!(!is_authored_world_payload(&wrong_geometry));
    }

    #[test]
    fn the_actual_limit_is_checked_independently_of_the_eight_pixel_atlas_budget() {
        assert_eq!(
            authored_setup(63).unwrap_err(),
            AuthoredSetupError { actual_limit: 63 }
        );
        assert!(authored_setup(64).is_ok());
        assert!(authored_setup(4096).is_ok());
    }

    #[test]
    fn stock_packing_budget_has_the_wrong_fixture_atlas_extent() {
        let presentation = fixture_presentation();
        let stock = presentation.layers(EXTENT, 4096);
        assert_eq!(stock.runs.len(), 1);
        assert_eq!(stock.runs[0].atlas, [0, 0, 8, 8]);
        assert_ne!(stock.atlas_size, [8, 8]);
        assert_eq!(stock.atlas_size, [64, 64]);

        let authored = presentation.layers(EXTENT, PACKING_BUDGET);
        assert_eq!(authored.atlas_size, [8, 8]);
        assert_eq!(authored.runs[0].atlas, [0, 0, 8, 8]);
    }

    #[test]
    fn different_draw_shape_or_clip_refuses_to_match_authored_run_and_span() {
        let mut presentation = fixture_presentation();
        presentation.draws[1].corners[2][0] = 29.;
        let changed = presentation.layers(EXTENT, PACKING_BUDGET);
        assert!(changed.runs.is_empty());

        let mut presentation = fixture_presentation();
        presentation.draws[1].clip_rect = [0, 0, 63, 64];
        let changed = presentation.layers(EXTENT, PACKING_BUDGET);
        assert_eq!(changed.runs.len(), 1);
        assert_ne!(changed.runs[0].clip, [0, 0, 64, 64]);

        let mut presentation = fixture_presentation();
        presentation.draws[1].material = None;
        let changed = presentation.layers(EXTENT, PACKING_BUDGET);
        assert!(changed.runs.is_empty());
        assert!(changed.too_large.is_empty());
    }

    fn fixture_presentation() -> UiPresentation {
        UiPresentation {
            draws: vec![
                draw(None, [16., 16., 32., 32.], 0, [1., 0., 0., 1.]),
                draw(Some(material()), [20., 20., 8., 8.], 1, [1.; 4]),
                draw(None, [26., 26., 8., 8.], 2, [1., 1., 0., 1.]),
            ],
            ..UiPresentation::default()
        }
    }
}
