//! Two placed declared meshes with equal streams draw what they draw when each has its own copy,
//! and replacing one leaves the other's texels alone.
use super::*;
use crate::draw::PreparedReplacements;
use worldrunner_render_plan::SceneReplacements;

/// Bytes of the vertex that keeps the second mesh's stream from being equal to the first's.
const VERTEX: u64 = 12;

/// A square reaching `half` before unpacking. `spare` adds a vertex no index names.
fn square(half: f32, unpack: f32, spare: bool) -> SceneMesh {
    let mut corners = vec![[-half, -half], [half, -half], [half, half], [-half, half]];
    if spare {
        corners.push([0.0, 0.0]);
    }
    let bytes: Vec<u8> = corners
        .into_iter()
        .flat_map(|[x, y]| [x, y, 0.0])
        .flat_map(f32::to_le_bytes)
        .collect();
    SceneMesh::new(vec![SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: Some([unpack, unpack, unpack, 1.0]),
        },
        vec![0, 1, 2, 0, 2, 3].into(),
        ([-300, -300, 0], [300, 300, 0]),
    )])
    .unwrap()
}

/// The declared scene with its square on one side, and on the other a mesh with the same
/// vertices and half the unpack scale.
fn twins(spare: bool) -> RenderScene {
    let source = declared_scene();
    let mut meshes = source.geometry().meshes()[..1].to_vec();
    meshes.push(square(0.3, 1.0, false));
    meshes.push(square(0.3, 0.5, spare));
    let geometry = SceneGeometry::new(
        meshes,
        vec![
            super::super::fixture::object([0, 0, 0], 0, 0),
            super::super::fixture::object([-450, 0, 1_000], 1, 1),
            super::super::fixture::object([450, 0, 1_000], 2, 1),
        ],
    )
    .and_then(|geometry| {
        geometry.with_declared_formats(vec![super::super::declared_casters::position_format()])
    })
    .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

fn renderer(context: &GpuContext, scene: &RenderScene) -> ShadowedScene {
    let mut renderer = shadowed(context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    renderer
}

/// The first G-buffer target of one frame, split into its left and right halves.
fn halves(renderer: &mut ShadowedScene, context: &GpuContext) -> [Vec<[u8; 4]>; 2] {
    frame(renderer, context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let width = texture.width() as usize;
    let mut halves = [Vec::new(), Vec::new()];
    for row in read_rgba8(context, &texture).chunks_exact(width) {
        let (left, right) = row.split_at(width / 2);
        halves[0].extend_from_slice(left);
        halves[1].extend_from_slice(right);
    }
    halves
}

fn covered(texels: &[[u8; 4]]) -> usize {
    texels.iter().filter(|&&texel| texel != [0; 4]).count()
}

#[test]
fn meshes_that_share_streams_draw_with_their_own_unpack_values() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for indirect in [false, true] {
        let [mut shared, mut apart] = [false, true].map(|spare| {
            let mut renderer = renderer(&context, &twins(spare));
            renderer.scene_mut().set_indirect_draws_for_test(indirect);
            renderer
        });
        let drawn = halves(&mut shared, &context);
        let [large, small] = [covered(&drawn[0]), covered(&drawn[1])];
        assert!(
            small > 0 && large > 2 * small,
            "the squares cover {large} and {small} texels, indirect: {indirect}"
        );
        assert_eq!(drawn, halves(&mut apart, &context), "indirect: {indirect}");
        let [shared, apart] = [&mut shared, &mut apart].map(|renderer| {
            renderer
                .scene_mut()
                .statistics()
                .mesh_buffers
                .resident_bytes
        });
        assert_eq!(
            apart - shared,
            5 * VERTEX,
            "only the mesh with the spare vertex has vertices of its own"
        );
    }
}

#[test]
fn replacing_one_of_two_equal_meshes_leaves_the_other_picture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = twins(false);
    for (replaced, kept, unpack) in [(0, 1, 1.0), (1, 0, 0.5)] {
        let mut renderer = renderer(&context, &source);
        let before = halves(&mut renderer, &context);
        let handle = MeshHandle::from_raw(u32::try_from(replaced + 1).unwrap());
        let replacement = PreparedReplacements::new(
            &source,
            &SceneReplacements {
                meshes: vec![(handle, square(0.15, unpack, false))],
                ..SceneReplacements::default()
            },
        )
        .unwrap();
        let (scene, pipelines) = renderer.scene_and_pipelines_mut();
        scene
            .replace_resources_prepared(
                context.device(),
                context.submission(),
                pipelines,
                &replacement,
            )
            .unwrap();
        let after = halves(&mut renderer, &context);
        assert_eq!(after[kept], before[kept], "mesh {} is unchanged", kept + 1);
        let [was, is] = [covered(&before[replaced]), covered(&after[replaced])];
        assert!(is > 0 && is < was, "the new square covers {is} of {was}");
    }
}
