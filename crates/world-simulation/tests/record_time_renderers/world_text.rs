use super::*;

#[test]
fn an_updated_world_text_mesh_is_selected_under_an_empty_world_canvas_leaf() {
    use worldrunner_world_simulation::ui::{Canvas, CanvasMode, CanvasRenderer, RectTransform};

    let mut scene = scene();
    let canvas = scene.world.create_object(ObjectDesc::default()).unwrap();
    for desc in [
        ComponentDesc::RectTransform(RectTransform::default()),
        ComponentDesc::Canvas(Canvas {
            mode: CanvasMode::WorldSpace,
            ..Canvas::default()
        }),
    ] {
        scene.world.add_component(canvas, desc).unwrap();
    }
    let raycast_leaf = scene.world.create_object(ObjectDesc::default()).unwrap();
    scene
        .world
        .set_parent(raycast_leaf, Some(canvas), ParentSpace::KeepLocal)
        .unwrap();
    for desc in [
        ComponentDesc::RectTransform(RectTransform::default()),
        ComponentDesc::CanvasRenderer(CanvasRenderer::default()),
    ] {
        scene.world.add_component(raycast_leaf, desc).unwrap();
    }
    let glyph = scene.world.create_object(ObjectDesc::default()).unwrap();
    scene
        .world
        .set_parent(glyph, Some(raycast_leaf), ParentSpace::KeepLocal)
        .unwrap();
    let filter = scene
        .world
        .add_component(
            glyph,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 0xA71A5,
                drawn_mesh: 0,
            }),
        )
        .unwrap();
    scene
        .world
        .add_component(glyph, ComponentDesc::MeshRenderer(MeshRenderer::default()))
        .unwrap();
    scene.render();
    let empty = snapshot(&mut scene.world);
    assert_eq!(drawn_by(&empty, 0), Some(Vec::new()));

    scene
        .world
        .set_component(
            filter,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 0xA71A5,
                drawn_mesh: MESH,
            }),
        )
        .unwrap();
    scene.render();
    let updated = snapshot(&mut scene.world);
    assert_eq!(drawn_by(&updated, 0), Some(vec![MESH]));
}
