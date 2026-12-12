use super::*;
use worldrunner_render_plan::SceneLodMaterialSlot;

#[test]
fn opaque_non_caster_lod_edit_refreshes_global_cascades() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = fixture(&[opaque(BLUE, 0)], false);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let handle = gpu.instance_handles().next().unwrap();
    let object = gpu.instance(handle).unwrap().0.with_casts_shadow(false);
    gpu.set_instance_object(handle, object).unwrap();
    let (generation, sequence) = (gpu.caster_generation(), gpu.caster_sequence());
    gpu.set_instance_object(
        handle,
        object.with_lod_distance_scale_millionths(500_000).unwrap(),
    )
    .unwrap();
    assert_eq!(gpu.caster_generation(), generation + 1);
    assert_eq!(gpu.caster_sequence(), sequence);
}

#[test]
fn opaque_caster_edit_keeps_unused_base_material_relief() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let relief = crate::draw::tests::impostor::relief_scene();
    let base = relief.resources().materials()[0];
    let mesh = SceneMesh::new(vec![
        relief.geometry().meshes()[0].lods()[0]
            .clone()
            .with_material_slots(vec![
                SceneLodMaterialSlot::new(MaterialHandle::from_raw(1), 0..6).unwrap(),
            ])
            .unwrap(),
    ])
    .unwrap();
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(
            relief.resources().textures().to_vec(),
            vec![
                base,
                material(
                    SceneAlphaMode::Mask {
                        cutoff_micro: 500_000,
                    },
                    true,
                ),
            ],
        )
        .unwrap(),
        geometry: SceneGeometry::new(vec![mesh], relief.geometry().objects().to_vec()).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let handle = gpu.instance_handles().next().unwrap();
    assert!(gpu.caster_bounds(handle).unwrap().relief > 0.0);
}
