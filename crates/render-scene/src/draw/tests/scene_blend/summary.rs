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
