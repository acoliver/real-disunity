use worldrunner_render_plan::{SceneMeshLod, SceneVertex};

fn triangle() -> SceneMeshLod {
    SceneMeshLod::new(
        0,
        vec![
            SceneVertex {
                tangent_micro: None,
                position_millimeters: [0; 3],
                normal_micro: [0, 0, 1_000_000],
                texcoord_micro: [0; 2],
            };
            3
        ],
        vec![0, 1, 2],
        None,
    )
    .unwrap()
}

#[test]
fn vertex_occlusion_validates_cardinality_and_endpoints() {
    assert!(triangle().vertex_occlusion_micro().is_none());
    assert!(
        triangle()
            .with_vertex_occlusion(vec![0, 1_000_000])
            .is_err()
    );
    assert!(
        triangle()
            .with_vertex_occlusion(vec![0, 500_000, 1_000_001])
            .is_err()
    );
    let lod = triangle()
        .with_vertex_occlusion(vec![0, 500_000, 1_000_000])
        .unwrap();
    assert_eq!(
        lod.vertex_occlusion_micro(),
        Some([0, 500_000, 1_000_000].as_slice())
    );
    lod.validate().unwrap();
}

#[test]
fn authored_rg_round_trips_in_vertex_order_without_changing_occlusion() {
    let colors = [[3, 251], [255, 17], [0, 129]];
    let occlusion = [1_000_000, 42, 0];
    let lod = triangle()
        .with_vertex_occlusion(occlusion.to_vec())
        .unwrap()
        .with_vertex_colors_rg(colors.to_vec())
        .unwrap();
    assert_eq!(lod.vertex_colors_rg(), Some(colors.as_slice()));
    assert_eq!(lod.vertex_occlusion_micro(), Some(occlusion.as_slice()));
    lod.validate().unwrap();
}

#[test]
fn authored_rg_requires_exactly_one_pair_per_vertex() {
    for count in [0, 2, 4] {
        assert!(
            triangle()
                .with_vertex_colors_rg(vec![[1, 2]; count])
                .is_err()
        );
    }
}

#[test]
fn authored_rg_is_absent_by_default_even_with_baked_occlusion() {
    assert_eq!(triangle().vertex_colors_rg(), None);
    let lod = triangle().with_vertex_occlusion(vec![0; 3]).unwrap();
    assert_eq!(lod.vertex_colors_rg(), None);
    assert_eq!(lod.vertex_occlusion_micro(), Some([0; 3].as_slice()));
}
