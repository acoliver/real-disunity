//! A canvas renderer replaced whole in one call draws with everything the new one holds.
use super::*;

#[test]
fn a_canvas_renderer_replaced_in_one_call_draws_with_the_new_settings() {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let object = element(&mut world, canvas);
    let material = material_named(&mut world, "Game/Silhouette", true);
    let component = world
        .add_component(
            object,
            ComponentDesc::CanvasRenderer(CanvasRenderer::default()),
        )
        .unwrap();
    assert!(graphics(&world).is_empty(), "no mesh yet");
    let mut full = CanvasRenderer {
        color: [1., 0.5, 0.25, 0.8],
        alpha: 0.5,
        clip_rect: Some([-10., -20., 30., 40.]),
        material_count: 1,
        world_material: Some(material),
        ..renderer(unit_quad())
    };
    world
        .set_component(component, ComponentDesc::CanvasRenderer(full.clone()))
        .unwrap();

    let found = graphics(&world);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].texture, Some(UiTexture::Image(1 << 40)));
    assert_eq!(
        found[0].material,
        Some(UiMaterial {
            id: material,
            generation: world.material(material).unwrap().generation,
        })
    );
    let quad = found[0].quads[0];
    let clipped = [[390., 280.], [420., 280.], [420., 320.], [390., 320.]];
    for (corner, [x, y]) in quad.corners.iter().zip(clipped) {
        near(corner, &[x, y, 0.]);
    }
    for color in quad.colors {
        near(&color, &[1., 0.5, 0.25, 0.4]);
    }

    full.flags.cull = true;
    world
        .set_component(component, ComponentDesc::CanvasRenderer(full))
        .unwrap();
    assert!(graphics(&world).is_empty(), "culled");
}
