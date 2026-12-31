//! Mesh levels share buffers: where they sit when an arena has chunks of a given size, what they
//! cost in the memory census, and that a scene whose levels roll over into several chunks draws
//! the pixels of the scene whose levels share one.
use super::append::mesh_replacement;
use super::compaction::{Rig, cards, pose_at, unlit};
use super::skinning::{ribbon, shifted, skeleton};
use super::*;
use crate::draw::mesh_arena::{MAX_CHUNK_BYTES, MeshArena};
use crate::draw::{DrawError, PreparedAppend};
use crate::test_support::upload_scene;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_plan::{
    SceneAffineMatrix, SceneAppend, SceneCard, SceneSkinPose, SkinPoseHandle,
};

/// The ribbon without influences, as a rigid mesh.
fn rigid_ribbon() -> SceneMesh {
    let source = ribbon();
    let lod = &source.lods()[0];
    SceneMesh::new(vec![
        SceneMeshLod::new(0, lod.vertices().to_vec(), lod.indices().to_vec(), None).unwrap(),
    ])
    .unwrap()
}

/// A card with a second level that has a card mask, so the second level has a complement.
fn far_card() -> SceneMesh {
    let near = card(None).lods()[0].clone();
    let far = SceneMeshLod::new(
        1,
        near.vertices().to_vec(),
        near.indices().to_vec(),
        Some(BillboardPolicy::YawLocked),
    )
    .unwrap()
    .with_card(SceneCard::new(BillboardPolicy::YawLocked, [2000, 2000], 500_000).unwrap())
    .unwrap();
    SceneMesh::with_distances(vec![near, far], vec![20_000, 200_000]).unwrap()
}

fn placed(mesh: u32, y: i64) -> SceneObject {
    let object = SceneObject::new(
        SceneTransform {
            position_millimeters: [0, y, 0],
            ..identity()
        },
        MeshHandle::from_raw(mesh),
        MaterialHandle::from_raw(0),
    );
    if mesh == 1 {
        object.with_skin_pose(SkinPoseHandle::from_raw(0))
    } else {
        object
    }
}

/// `rigid` (mesh 0) and the skinned ribbon (mesh 1) with two placements each, and a card with a
/// complement (mesh 2) that nothing places.
fn mixed(rigid: SceneMesh) -> RenderScene {
    let palette = vec![SceneAffineMatrix::IDENTITY, shifted(300)];
    RenderScene::new(SceneParts {
        resources: SceneResources::new(
            vec![white_texture()],
            vec![material(SceneAlphaMode::Opaque, false)],
        )
        .expect("the fixture resources validate"),
        geometry: SceneGeometry::new_with_skinning_resources(
            vec![rigid, ribbon(), far_card()],
            vec![
                placed(0, -1_200),
                placed(0, -1_300),
                placed(1, 1_200),
                placed(1, 1_300),
            ],
            vec![skeleton(2)],
            vec![SceneSkinPose::new(palette.clone(), palette).expect("two joints")],
        )
        .expect("the fixture geometry validates"),
        terrain: None,
        effects: Some(effects()),
    })
    .expect("the fixture scene validates")
}

fn upload(context: &GpuContext, scene: &RenderScene) -> SceneGpu {
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    upload_scene(context.device(), context.submission(), scene, &pipelines).unwrap()
}

/// The bytes the upload of `mesh` packs: vertices, indices and complements.
fn packed_bytes(mesh: &SceneMesh) -> u64 {
    let prepared = super::super::prepared::prepare_mesh(0, mesh, &[]).unwrap();
    prepared
        .lods
        .iter()
        .map(|lod| {
            lod.vertices.len() + lod.indices.len() + lod.transition.as_ref().map_or(0, Vec::len)
        })
        .sum::<usize>() as u64
}

/// `rig`'s meshes uploaded again by an arena of `chunk_bytes`, before anything draws.
fn rechunk(rig: &mut Rig, scene: &RenderScene, chunk_bytes: u64) {
    let prepared = super::super::PreparedScene::new(scene).unwrap();
    rig.gpu.arena = MeshArena::new(chunk_bytes);
    rig.gpu.meshes = rig
        .gpu
        .arena
        .upload(
            rig.context.device(),
            rig.context.submission().census(),
            &prepared.meshes,
            |_, _| None,
        )
        .unwrap();
    rig.gpu.retained.lent_meshes.get_mut().take();
}

fn mesh_census(context: &GpuContext) -> u64 {
    context
        .submission()
        .census()
        .snapshot()
        .get(ResourceClass::Mesh)
}

#[test]
fn the_census_counts_the_chunks_and_a_replacement_leaves_only_the_bytes_it_replaced() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed(rigid_ribbon());
    let before = mesh_census(&context);
    let mut gpu = upload(&context, &scene);
    let resident: u64 = scene.geometry().meshes().iter().map(packed_bytes).sum();
    assert_eq!(
        mesh_census(&context) - before,
        resident,
        "the chunks hold exactly the bytes the levels packed to"
    );
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let replace = |gpu: &mut SceneGpu, mesh: &SceneMesh| {
        let replacement = mesh_replacement(&scene, 0, mesh);
        gpu.replace_resources_prepared(
            context.device(),
            context.submission(),
            &pipelines,
            &replacement,
        )
        .unwrap();
    };
    // The replaced level stays in the chunk its neighbours share, and the new one has a chunk.
    replace(&mut gpu, &quad());
    assert_eq!(
        mesh_census(&context) - before,
        resident + packed_bytes(&quad()),
        "after one replacement"
    );
    // The first replacement was alone in its chunk, which stays counted until it is collected.
    replace(&mut gpu, &rigid_ribbon());
    assert_eq!(
        mesh_census(&context) - before,
        resident + packed_bytes(&quad()) + packed_bytes(&rigid_ribbon()),
        "after two replacements, before the first is collected"
    );
    let submission = context.submission();
    let serial = submission.submitted_serial();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    submission
        .await_completion_record(context.device(), serial, deadline)
        .unwrap();
    gpu.collect_completed_resources(submission.completed_serial());
    assert_eq!(
        mesh_census(&context) - before,
        resident + packed_bytes(&rigid_ribbon()),
        "after the first replacement is collected"
    );
    drop(gpu);
    assert_eq!(
        mesh_census(&context),
        before,
        "dropping the scene frees every chunk"
    );
}

#[test]
fn a_replaced_mesh_draws_as_a_scene_made_with_it_and_leaves_the_others_alone() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for (ranged_only, chunk_bytes) in [(true, MAX_CHUNK_BYTES), (false, 1)] {
        let frame = unlit(pose());
        let mut rig = Rig::over(&mixed(rigid_ribbon()), ranged_only);
        rig.gpu.arena = MeshArena::new(chunk_bytes);
        let original = rig.render(&frame).pixels;
        let scene = mixed(rigid_ribbon());
        let replacement = mesh_replacement(&scene, 0, &quad());
        rig.gpu
            .replace_resources_prepared(
                rig.context.device(),
                rig.context.submission(),
                &rig.pipelines,
                &replacement,
            )
            .unwrap();
        let replaced = rig.render(&frame).pixels;
        let made = Rig::over(&mixed(quad()), ranged_only).render(&frame).pixels;
        assert_ne!(replaced, original, "chunks of {chunk_bytes} bytes");
        assert_eq!(replaced, made, "chunks of {chunk_bytes} bytes");
    }
}

/// The colour attachment of `scene` from each of `poses`, on the route `ranged_only` picks, with
/// the meshes in chunks of `chunk_bytes`.
fn frames(
    scene: &RenderScene,
    ranged_only: bool,
    chunk_bytes: u64,
    poses: &[CameraPose],
) -> Vec<Vec<u8>> {
    let mut rig = Rig::over(scene, ranged_only);
    rechunk(&mut rig, scene, chunk_bytes);
    poses
        .iter()
        .map(|pose| rig.render(&unlit(*pose)).pixels)
        .collect()
}

#[test]
fn meshes_split_across_chunks_write_the_pixels_of_meshes_in_one_chunk_as_the_camera_moves() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let overhead = |x| CameraPose {
        eye_millimeters: [x, -2_000, 2_000],
        target_millimeters: [0, 0, 0],
    };
    let cases = [
        // Rigid and skinned levels, one scene of each pass.
        (
            mixed(rigid_ribbon()),
            [overhead(-1_500), overhead(0), overhead(1_500)],
        ),
        // Cards that change level with distance and draw a complement.
        (cards(), [pose_at(-3_000), pose_at(0), pose_at(3_000)]),
    ];
    for (index, (scene, poses)) in cases.iter().enumerate() {
        for ranged_only in [true, false] {
            let whole = frames(scene, ranged_only, MAX_CHUNK_BYTES, poses);
            // One level to a chunk, then chunks that hold a few levels each.
            for chunk_bytes in [1, 300, 1_000] {
                let split = frames(scene, ranged_only, chunk_bytes, poses);
                for (pose, (a, b)) in whole.iter().zip(&split).enumerate() {
                    assert!(lit_pixels(a) > 0, "scene {index} pose {pose} drew nothing");
                    assert_eq!(
                        a, b,
                        "scene {index} pose {pose} ranged_only {ranged_only} chunks of {chunk_bytes}"
                    );
                }
            }
            assert!(
                whole.windows(2).any(|pair| pair[0] != pair[1]),
                "scene {index}: the camera moved and the frames did not change"
            );
        }
    }
}

#[test]
fn the_census_counts_chunks_of_every_size_by_the_bytes_the_levels_pack_to() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed(rigid_ribbon());
    let prepared = super::super::PreparedScene::new(&scene).unwrap();
    let resident: u64 = scene.geometry().meshes().iter().map(packed_bytes).sum();
    for chunk_bytes in [1, 300, 1_000, MAX_CHUNK_BYTES] {
        let before = mesh_census(&context);
        let meshes = MeshArena::new(chunk_bytes)
            .upload(
                context.device(),
                context.submission().census(),
                &prepared.meshes,
                |_, _| None,
            )
            .unwrap();
        assert_eq!(
            mesh_census(&context) - before,
            resident,
            "chunks of {chunk_bytes} bytes"
        );
        drop(meshes);
        assert_eq!(mesh_census(&context), before, "dropping frees every chunk");
    }
}

/// A device that cannot make a buffer of more than `max_buffer_size` bytes, as one that is out of
/// memory cannot make a chunk.
fn small_buffer_device(max_buffer_size: u64) -> wgpu::Device {
    let instance = worldrunner_render_gpu::test_support::test_instance();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .unwrap();
    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits {
            max_buffer_size,
            ..Default::default()
        },
        ..Default::default()
    }))
    .unwrap();
    device
}

#[test]
fn a_chunk_the_device_refuses_is_a_typed_error_that_names_the_pool_and_size() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let device = small_buffer_device(8);
    let census = worldrunner_render_gpu::census::MemoryCensus::new();
    let scene = mixed(rigid_ribbon());
    let prepared = super::super::PreparedScene::new(&scene).unwrap();
    let refused =
        MeshArena::new(MAX_CHUNK_BYTES).upload(&device, &census, &prepared.meshes, |_, _| None);
    let Err(DrawError::DeviceAllocation {
        label,
        bytes,
        reason,
    }) = refused
    else {
        panic!("the device refused a chunk, which is a DeviceAllocation error");
    };
    assert_eq!(label, "mesh arena vertices");
    assert!(
        bytes > 8,
        "the refused chunk is larger than the device's buffer limit: {bytes}"
    );
    assert!(!reason.is_empty(), "the driver's reason is reported");
    assert_eq!(
        census.snapshot().get(ResourceClass::Mesh),
        0,
        "chunks made before the refusal are released"
    );
}

#[test]
fn an_upload_over_the_adapters_device_local_memory_is_refused_before_anything_is_created() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let scene = mixed(rigid_ribbon());
    let census = context.submission().census();
    census.set_device_local(256);
    let refused = upload_scene(context.device(), context.submission(), &scene, &pipelines);
    let Err(DrawError::Memory(refusal)) = refused else {
        panic!("the scene cannot fit 256 bytes of device memory");
    };
    assert_eq!(refusal.owner, "scene upload");
    assert!(refusal.bytes > 256);
    assert_eq!(refusal.free, 0);
    assert_eq!(
        census.snapshot().total(),
        0,
        "no buffer or texture was made"
    );
}

#[test]
fn an_upload_that_fits_the_adapters_memory_or_one_of_unknown_size_is_admitted() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed(rigid_ribbon());
    let census = context.submission().census();
    assert_eq!(census.device_local(), None, "the test device declares none");
    let unknown = upload(&context, &scene);
    drop(unknown);
    census.set_device_local(8 << 30);
    drop(upload(&context, &scene));
    assert_eq!(census.snapshot().get(ResourceClass::Mesh), 0);
}

#[test]
fn an_append_over_the_adapters_memory_is_refused_and_changes_nothing() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let scene = mixed(rigid_ribbon());
    let mut gpu = upload(&context, &scene);
    let census = context.submission().census();
    let resident = census.snapshot().total();
    census.set_device_local(u64::try_from(resident).unwrap());
    let append = SceneAppend {
        meshes: vec![rigid_ribbon()],
        ..SceneAppend::default()
    };
    let base = gpu.resource_base();
    let prepared = PreparedAppend::new(base, &append).unwrap();
    let refused = gpu.append_prepared(
        context.device(),
        context.submission(),
        &pipelines,
        prepared,
        &append,
    );
    assert!(matches!(refused, Err(DrawError::Memory(_))));
    assert_eq!(gpu.resource_base(), base);
    assert_eq!(census.snapshot().total(), resident);
}
