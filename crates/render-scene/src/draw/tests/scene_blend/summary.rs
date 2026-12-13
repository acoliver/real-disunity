use super::*;
use crate::test_support::{SceneTestSession, upload_scene};
use worldrunner_render_plan::{SceneAppend, SceneLodMaterialSlot};

#[test]
fn scene_blend_opaque_preparation_skips_pair_discovery() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let source = fixture(&[opaque(WHITE, 0)], false);
    let gpu = upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    assert!(gpu.drawn_pair_memo_is_cold());
    assert!(!gpu.uses_stock_mesh_alpha());
    assert_eq!(gpu.blend_depth_write(), None);
    gpu.prepare_blends(&pipelines, &frame_from(pose())).unwrap();
    assert!(
        gpu.drawn_pair_memo_is_cold(),
        "opaque blend preparation discovered draw pairs"
    );
}

#[test]
fn scene_blend_summary_follows_resident_edits_and_ignores_unused_materials() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let pipelines =
        ScenePipelines::new(device, ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let opaque = fixture(&[opaque(WHITE, 0)], false);
    let mut surface = blend(RED, 0, SceneBlendKind::Straight);
    surface.mode = SceneAlphaMode::Blend(SceneBlend {
        depth_write: true,
        ..SceneBlend::new(SceneBlendKind::Straight)
    });
    let blended = fixture(&[surface], false);
    let mut gpu = upload_scene(device, context.submission(), &opaque, &pipelines).unwrap();
    let blend_material = MaterialHandle::from_raw(1);
    let with_slot = |material| {
        SceneMesh::new(vec![
            quad().lods()[0]
                .clone()
                .with_material_slots(vec![SceneLodMaterialSlot::new(material, 0..6).unwrap()])
                .unwrap(),
        ])
        .unwrap()
    };
    let append = SceneAppend {
        materials: blended.resources().materials().to_vec(),
        meshes: vec![with_slot(blend_material)],
        ..SceneAppend::default()
    };
    let prepared = crate::draw::PreparedAppend::new(gpu.resource_base(), &append).unwrap();
    gpu.append_prepared(device, context.submission(), &pipelines, prepared, &append)
        .unwrap();
    let check = |gpu: &SceneGpu, expected: Option<bool>| {
        assert_eq!(gpu.uses_stock_mesh_alpha(), expected.is_some());
        assert_eq!(gpu.blend_depth_write(), expected);
    };
    check(&gpu, None);
    let mut source = opaque;
    source.append_resources(append).unwrap();
    let original = gpu.instance_handles().next().unwrap();
    let mesh = MeshHandle::from_raw(3);
    let placement = SceneObject::new(identity(), mesh, MaterialHandle::from_raw(0));
    let handle = gpu.add_instance(placement, true).unwrap();
    check(&gpu, Some(true));
    gpu.set_instance_object(handle, placement.with_casts_shadow(false))
        .unwrap();
    check(&gpu, Some(true));
    let opaque_slot = with_slot(MaterialHandle::from_raw(0));
    let replace = |gpu: &mut SceneGpu, slots| {
        let replacement = crate::draw::PreparedMeshReplacement::new(&source, mesh, slots).unwrap();
        gpu.replace_mesh_prepared(device, replacement).unwrap();
    };
    replace(&mut gpu, &opaque_slot);
    check(&gpu, None);
    let unused_base = gpu
        .add_instance(SceneObject::new(identity(), mesh, blend_material), true)
        .unwrap();
    check(&gpu, None);
    gpu.remove_instance(unused_base).unwrap();
    replace(&mut gpu, &with_slot(blend_material));
    check(&gpu, Some(true));
    gpu.remove_instance(handle).unwrap();
    check(&gpu, None);
    gpu.remove_instance(original).unwrap();
    check(&gpu, None);
}

#[test]
fn scene_blend_opaque_cpu_preparation_measurement() {
    let _session = SceneTestSession::acquire();
    let context = context();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let source = fixture(&[opaque(WHITE, 0); 128], false);
    let mut gpu =
        upload_scene(context.device(), context.submission(), &source, &pipelines).unwrap();
    for handle in gpu.instance_handles().collect::<Vec<_>>() {
        let (object, visible) = gpu.instance(handle).unwrap();
        for _ in 0..63 {
            gpu.add_instance(object, visible).unwrap();
        }
    }
    let frame = frame_from(pose());
    let prepare = || {
        std::hint::black_box(gpu.uses_stock_mesh_alpha());
        std::hint::black_box(gpu.blend_depth_write());
        gpu.prepare_objects(&pipelines, &frame).unwrap();
        gpu.prepare_blends(&pipelines, &frame).unwrap();
    };
    prepare();
    let count = 50_000;
    let start = std::time::Instant::now();
    for _ in 0..count {
        prepare();
    }
    println!(
        "{count} opaque CPU preparations for 8192 objects: {:?}",
        start.elapsed()
    );
}

#[test]
fn scene_blend_invalid_replacement_lod_material_preserves_resident_mesh() {
    use std::error::Error;
    use std::sync::Arc;
    use worldrunner_render_plan::SceneValidationError;

    let _session = SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let pipelines =
        ScenePipelines::new(device, ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let mut surface = blend(RED, 0, SceneBlendKind::Straight);
    surface.mode = SceneAlphaMode::Blend(SceneBlend {
        depth_write: true,
        ..SceneBlend::new(SceneBlendKind::Straight)
    });
    let source = fixture(&[surface], false);
    let mut gpu = upload_scene(device, context.submission(), &source, &pipelines).unwrap();
    let mesh = MeshHandle::from_raw(0);
    let near = quad().lods()[0].clone();
    let far = SceneMeshLod::new(1, near.vertices().to_vec(), near.indices().to_vec(), None)
        .unwrap()
        .with_material_slots(vec![
            SceneLodMaterialSlot::new(MaterialHandle::from_raw(1), 0..6).unwrap(),
        ])
        .unwrap();
    let malformed = SceneMesh::with_distances(vec![near, far], vec![1000, 2000]).unwrap();
    let expected = source
        .clone()
        .replace_mesh(mesh, malformed.clone())
        .unwrap_err();
    assert!(matches!(
        expected,
        SceneValidationError::HandleOutOfRange {
            part: "LOD material slot",
            handle: 1,
            limit: 1,
            ..
        }
    ));
    let replacement = crate::draw::PreparedMeshReplacement::new(&source, mesh, &malformed).unwrap();

    let meshes = gpu.lent_meshes();
    let slots = gpu.mesh_selection[0].material_slots.clone();
    let generation = gpu.caster_generation();
    let depth_write = gpu.blend_depth_write();
    let filters_casters = gpu.blend_summary.filters_casters();
    assert_eq!(depth_write, Some(true));
    let result = gpu.replace_mesh_prepared(device, replacement);
    let error = result.expect_err("an out-of-range slot in any LOD must fail before installation");
    assert_eq!(
        error
            .source()
            .and_then(<dyn Error>::downcast_ref::<SceneValidationError>),
        Some(&expected)
    );
    assert!(Arc::ptr_eq(&meshes, &gpu.lent_meshes()));
    assert_eq!(gpu.meshes[0].lods.len(), 1);
    assert_eq!(gpu.mesh_selection[0].material_slots, slots);
    assert_eq!(gpu.caster_generation(), generation);
    assert_eq!(gpu.blend_depth_write(), depth_write);
    assert_eq!(gpu.blend_summary.filters_casters(), filters_casters);
}
