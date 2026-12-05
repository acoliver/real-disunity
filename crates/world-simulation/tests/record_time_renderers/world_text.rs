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

#[test]
fn world_mesh_children_follow_distinct_cell_anchors_in_the_camera_snapshot() {
    use glam::{Mat4, Vec2};
    use worldrunner_world_simulation::ui::{Canvas, CanvasMode, RectTransform};
    let mut scene = scene();
    let canvas = scene.world.create_object(ObjectDesc::default()).unwrap();
    for desc in [
        ComponentDesc::RectTransform(RectTransform {
            size_delta: Vec2::new(12., 8.),
            ..RectTransform::default()
        }),
        ComponentDesc::Canvas(Canvas {
            mode: CanvasMode::WorldSpace,
            ..Canvas::default()
        }),
    ] {
        scene.world.add_component(canvas, desc).unwrap();
    }
    for (i, anchor_x) in [(0, 0.25), (1, 0.75)] {
        let cell = scene.world.create_object(ObjectDesc::default()).unwrap();
        let anchor = Vec2::new(anchor_x, 0.5);
        scene
            .world
            .add_component(
                cell,
                ComponentDesc::RectTransform(RectTransform {
                    anchor_min: anchor,
                    anchor_max: anchor,
                    anchored_position: Vec2::new(0., -2.),
                    ..RectTransform::default()
                }),
            )
            .unwrap();
        scene
            .world
            .set_parent(cell, Some(canvas), ParentSpace::KeepLocal)
            .unwrap();
        let glyph = renderer(&mut scene.world, 0, MESH + i, vec![]);
        scene
            .world
            .set_parent(glyph, Some(cell), ParentSpace::KeepLocal)
            .unwrap();
    }
    cull(&mut scene, 1, 1);
    let frame = snapshot(&mut scene.world);
    assert_eq!(drawn_by(&frame, 0), Some(vec![MESH, MESH + 1]));
    for (mesh, x) in [(MESH, -3.), (MESH + 1, 3.)] {
        let view = frame
            .renderers
            .iter()
            .find(|view| view.mesh == RendererMesh::Asset(mesh))
            .unwrap();
        let expected = Mat4::from_translation(Vec3::new(x, -2., 0.));
        assert_eq!(
            Mat4::from_cols_array(&view.local_to_world),
            expected,
            "mesh {mesh} must draw at its cell's anchor"
        );
    }
}
