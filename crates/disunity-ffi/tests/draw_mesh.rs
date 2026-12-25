//! A command buffer's mesh draw through the ABI: the call forwards the stored mesh's identity,
//! matrix, material, sub-mesh and pass as one record, and the frame's work holds it as one mesh
//! draw. Property values written to the draw scope (3) before the call travel with that draw only.
//! An identity nothing stored, a missing or non-finite matrix, a dead material and a pass below -1
//! are refused and record nothing.
#[path = "common/frame.rs"]
mod frame;

use frame::snapshot;
use worldrunner_disunity_ffi::graphics_properties::*;
use worldrunner_disunity_ffi::{
    abi::*, graphics::*, graphics_context::*, mesh_channels::*, meshes::*,
};
use worldrunner_world_simulation::graphics::{
    MaterialId, OffscreenWork, PropertyValue, ShaderProperties,
};

fn new_world() -> u64 {
    let mut world = 0;
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    world
}

fn material(world: u64) -> u64 {
    let (mut shader, mut material) = (0, 0);
    unsafe {
        assert_eq!(
            disunity_shader_create(world, b"Portrait".as_ptr(), 8, &mut shader).code,
            0
        );
        assert_eq!(
            disunity_material_create(world, shader, &mut material).code,
            0
        );
    }
    material
}

/// Stores a one-triangle mesh under `identity`.
fn store_mesh(world: u64, identity: u64) {
    store_mesh_x(world, identity, 0.0);
}

fn store_mesh_x(world: u64, identity: u64, x: f32) {
    let info = DisunityMeshInfo {
        identity,
        vertex_count: 3,
        index_count: 3,
        submesh_count: 1,
        ..Default::default()
    };
    let vertices = [DisunityMeshVertex {
        x,
        ..Default::default()
    }; 3];
    let indices = [0_u32, 1, 2];
    let submeshes = [DisunityMeshSubMesh {
        slot: 0,
        first_index: 0,
        index_count: 3,
    }];
    unsafe {
        assert_eq!(
            disunity_mesh_store(
                world,
                identity,
                &info,
                vertices.as_ptr(),
                indices.as_ptr(),
                submeshes.as_ptr()
            )
            .code,
            0
        );
    }
}

fn store_channels(world: u64, identity: u64, x: f32) -> i32 {
    let channels = [DisunityMeshChannel {
        number: 0,
        dimension: 1,
        offset: 0,
    }];
    let data = [x; 3];
    let info = DisunityMeshChannelsInfo {
        identity,
        vertex_count: 3,
        channel_count: 1,
        float_count: 3,
        ..Default::default()
    };
    unsafe {
        disunity_mesh_channels_store(
            world,
            &info,
            channels.as_ptr(),
            data.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
        )
    }
    .code
}

fn mesh_present(world: u64, identity: u64) -> u32 {
    let mut info = DisunityMeshInfo {
        identity,
        ..Default::default()
    };
    unsafe {
        // SAFETY: the record is writable and all zero-capacity buffers are null.
        assert_eq!(
            disunity_mesh_read(
                world,
                identity,
                &mut info,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            )
            .code,
            0
        );
    }
    info.present
}

fn read_channels(world: u64, identity: u64) -> (DisunityMeshChannelsInfo, [f32; 3]) {
    let mut info = DisunityMeshChannelsInfo {
        identity,
        channel_count: 1,
        float_count: 3,
        ..Default::default()
    };
    let mut channels = [DisunityMeshChannel::default(); 1];
    let mut data = [0.0; 3];
    let code = unsafe {
        disunity_mesh_channels_read(
            world,
            &mut info,
            channels.as_mut_ptr(),
            data.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
    .code;
    assert_eq!(code, 0);
    (info, data)
}
#[test]
fn every_field_reaches_the_frame_as_one_mesh_draw() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH + 3);
    let matrix: [f32; 16] = std::array::from_fn(|i| 1.0 + i as f32);
    let code = unsafe {
        disunity_offscreen_draw_mesh(
            world,
            FIRST_PLAYER_MESH + 3,
            matrix.as_ptr(),
            material,
            4,
            -1,
        )
    }
    .code;
    assert_eq!(code, 0);
    let taken = snapshot(world).work;
    assert_eq!(taken.len(), 1);
    assert_eq!(
        taken[0],
        OffscreenWork::DrawMesh {
            mesh: FIRST_PLAYER_MESH + 3,
            matrix,
            material: MaterialId::from_bits(material),
            submesh: 4,
            pass: -1,
            block: None,
            instances: 1,
        }
    );
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn a_draw_the_world_or_the_store_refuses_records_nothing() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    let good = [0.0_f32; 16];
    let mut nan = good;
    nan[5] = f32::NAN;
    let mesh = FIRST_PLAYER_MESH;
    unsafe {
        let refused = [
            disunity_offscreen_draw_mesh(world, mesh, std::ptr::null(), material, 0, 0),
            disunity_offscreen_draw_mesh(world, mesh, nan.as_ptr(), material, 0, 0),
            disunity_offscreen_draw_mesh(world, mesh + 1, good.as_ptr(), material, 0, 0),
            disunity_offscreen_draw_mesh(world, 0, good.as_ptr(), material, 0, 0),
            disunity_offscreen_draw_mesh(world, mesh, good.as_ptr(), material + 1_000, 0, 0),
            disunity_offscreen_draw_mesh(world, mesh, good.as_ptr(), material, 0, -2),
            disunity_offscreen_draw_mesh(world + 999, mesh, good.as_ptr(), material, 0, 0),
        ];
        for (index, result) in refused.iter().enumerate() {
            assert_ne!(result.code, 0, "case {index}");
        }
    }
    assert!(snapshot(world).work.is_empty());
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

const SCOPE_DRAW: u32 = 3;

fn stage_float(world: u64, name: &str, value: f32) -> i32 {
    let length = u32::try_from(name.len()).unwrap();
    unsafe { disunity_shader_float_write(world, SCOPE_DRAW, 0, name.as_ptr(), length, value) }.code
}

fn draw(world: u64, material: u64, pass: i32) -> i32 {
    let matrix = [0.0_f32; 16];
    unsafe {
        disunity_offscreen_draw_mesh(world, FIRST_PLAYER_MESH, matrix.as_ptr(), material, 0, pass)
    }
    .code
}

fn block_of(record: &OffscreenWork) -> Option<ShaderProperties> {
    match record {
        OffscreenWork::DrawMesh { block, .. } => block.as_deref().cloned(),
        other => panic!("expected a mesh draw, got {other:?}"),
    }
}

fn floats(values: &[(&str, f32)]) -> ShaderProperties {
    let mut block = ShaderProperties::default();
    for (name, value) in values {
        block
            .set(PropertyValue::Float((*name).into(), *value))
            .unwrap();
    }
    block
}

#[test]
fn values_staged_in_the_draw_scope_travel_with_the_next_draw_only() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(stage_float(world, "_Fade", 0.5), 0);
    assert_eq!(stage_float(world, "_Gain", 2.0), 0);
    assert_eq!(stage_float(world, "_Fade", 0.75), 0);
    assert_eq!(draw(world, material, 0), 0);
    assert_eq!(draw(world, material, 0), 0);
    let taken = snapshot(world).work;
    assert_eq!(taken.len(), 2);
    assert_eq!(
        block_of(&taken[0]),
        Some(floats(&[("_Fade", 0.75), ("_Gain", 2.0)]))
    );
    assert_eq!(block_of(&taken[1]), None, "the second draw staged nothing");
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn a_cleared_or_refused_draw_leaves_nothing_staged() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(stage_float(world, "_Fade", 0.5), 0);
    assert_eq!(
        disunity_shader_properties_clear(world, SCOPE_DRAW, 0).code,
        0
    );
    assert_eq!(draw(world, material, 0), 0);
    assert_eq!(stage_float(world, "_Fade", 0.5), 0);
    assert_ne!(draw(world, material, -2), 0, "a pass below -1 is refused");
    assert_eq!(draw(world, material, 0), 0);
    assert_eq!(stage_float(world, "_Gain", 0.5), 0);
    let missing = unsafe {
        disunity_offscreen_draw_mesh(world, FIRST_PLAYER_MESH, std::ptr::null(), material, 0, 0)
    };
    assert_ne!(missing.code, 0, "a draw without a matrix is refused");
    assert_eq!(draw(world, material, 0), 0);
    let taken = snapshot(world).work;
    assert_eq!(taken.len(), 3);
    assert_eq!(block_of(&taken[0]), None, "the cleared block is empty");
    assert_eq!(
        block_of(&taken[1]),
        None,
        "a refused draw consumes what was staged"
    );
    assert_eq!(
        block_of(&taken[2]),
        None,
        "a draw refused for its matrix consumes it too"
    );
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

fn draw_instanced(world: u64, material: u64, instances: u32) -> i32 {
    let matrix = [0.0_f32; 16];
    unsafe {
        disunity_offscreen_draw_mesh_instanced(
            world,
            FIRST_PLAYER_MESH,
            matrix.as_ptr(),
            material,
            0,
            0,
            instances,
        )
    }
    .code
}

fn instances_of(record: &OffscreenWork) -> u32 {
    match record {
        OffscreenWork::DrawMesh { instances, .. } => *instances,
        other => panic!("expected a mesh draw, got {other:?}"),
    }
}

#[test]
fn an_instanced_draw_carries_its_count_and_a_zero_count_keeps_its_place() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(draw_instanced(world, material, 7), 0);
    assert_eq!(draw_instanced(world, material, 0), 0);
    assert_eq!(draw(world, material, 0), 0);
    let taken = snapshot(world).work;
    let counts: Vec<u32> = taken.iter().map(instances_of).collect();
    assert_eq!(counts, vec![7, 0, 1], "a plain draw makes one instance");
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn an_instanced_draw_the_world_refuses_records_nothing_and_takes_the_staged_block() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(stage_float(world, "_Fade", 0.5), 0);
    assert_ne!(draw_instanced(world, material + 1_000, 3), 0);
    assert_eq!(draw_instanced(world, material, 3), 0);
    let taken = snapshot(world).work;
    assert_eq!(taken.len(), 1);
    assert_eq!(block_of(&taken[0]), None, "the refused draw took the block");
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn a_mesh_edit_between_draws_preserves_the_first_draw_contents() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    let matrix = [0.0_f32; 16];
    unsafe {
        assert_eq!(
            disunity_offscreen_draw_mesh(world, FIRST_PLAYER_MESH, matrix.as_ptr(), material, 0, 0)
                .code,
            0
        );
        store_mesh_x(world, FIRST_PLAYER_MESH, 9.0);
        assert_eq!(
            disunity_offscreen_draw_mesh(world, FIRST_PLAYER_MESH, matrix.as_ptr(), material, 0, 0)
                .code,
            0
        );
    }
    let records = snapshot(world).work;
    let identities: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(identities.len(), 2);
    assert_ne!(identities[0], identities[1]);
    let mut old_info = DisunityMeshInfo {
        vertex_count: 3,
        index_count: 3,
        submesh_count: 1,
        ..Default::default()
    };
    let mut old_vertices = [DisunityMeshVertex::default(); 3];
    let mut old_indices = [0; 3];
    let mut old_submeshes = [DisunityMeshSubMesh::default(); 1];
    old_info.identity = identities[0];
    unsafe {
        assert_eq!(
            disunity_mesh_read(
                world,
                identities[0],
                &mut old_info,
                old_vertices.as_mut_ptr(),
                old_indices.as_mut_ptr(),
                old_submeshes.as_mut_ptr(),
            )
            .code,
            0
        );
    }
    assert!(old_vertices.iter().all(|vertex| vertex.x == 0.0));
    let mut latest = DisunityMeshInfo {
        vertex_count: 3,
        index_count: 3,
        submesh_count: 1,
        ..Default::default()
    };
    let mut latest_vertices = [DisunityMeshVertex::default(); 3];
    let mut latest_indices = [0; 3];
    let mut latest_submeshes = [DisunityMeshSubMesh::default(); 1];
    unsafe {
        assert_eq!(
            disunity_mesh_read(
                world,
                identities[1],
                &mut latest,
                latest_vertices.as_mut_ptr(),
                latest_indices.as_mut_ptr(),
                latest_submeshes.as_mut_ptr(),
            )
            .code,
            0
        );
    }
    assert!(latest_vertices.iter().all(|vertex| vertex.x == 9.0));
    let version = identities[0];
    let mut retained = DisunityMeshInfo {
        identity: version,
        ..Default::default()
    };
    unsafe {
        // SAFETY: the record is writable and all zero-capacity buffers are null.
        assert_eq!(
            disunity_mesh_read(
                world,
                version,
                &mut retained,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
            .code,
            0
        );
    }
    assert_eq!(
        retained.present, 1,
        "a new version survives the take naming it"
    );
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn several_mesh_stores_between_draws_keep_one_version() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh(world, FIRST_PLAYER_MESH);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(draw(world, material, 0), 0);
    let records = snapshot(world).work;
    let ids: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!((mesh_present(world, 1), mesh_present(world, 2)), (1, 0));
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn storing_without_a_new_draw_does_not_create_another_version() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh(world, FIRST_PLAYER_MESH);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(draw(world, material, 0), 0);
    let records = snapshot(world).work;
    let ids: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!((mesh_present(world, 1), mesh_present(world, 2)), (1, 0));
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn channels_only_edit_keeps_old_channels_for_the_first_draw() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(store_channels(world, FIRST_PLAYER_MESH, 1.0), 0);
    assert_eq!(draw(world, material, 0), 0);
    assert_eq!(store_channels(world, FIRST_PLAYER_MESH, 9.0), 0);
    assert_eq!(draw(world, material, 0), 0);
    let ids: Vec<_> = snapshot(world)
        .work
        .iter()
        .filter_map(|w| match w {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_channels(world, ids[0]).1, [1.0; 3]);
    assert_eq!(read_channels(world, ids[1]).1, [9.0; 3]);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn fixed_and_channel_stores_share_one_old_mesh_version() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(store_channels(world, FIRST_PLAYER_MESH, 2.0), 0);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 8.0);
    assert_eq!(store_channels(world, FIRST_PLAYER_MESH, 8.0), 0);
    assert_eq!(draw(world, material, 0), 0);
    let ids: Vec<_> = snapshot(world)
        .work
        .iter()
        .filter_map(|w| match w {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_channels(world, ids[0]).1, [2.0; 3]);
    assert_eq!(read_channels(world, ids[1]).1, [8.0; 3]);
    let mut old_info = DisunityMeshInfo {
        identity: ids[0],
        vertex_count: 3,
        index_count: 3,
        submesh_count: 1,
        ..Default::default()
    };
    let mut old_vertices = [DisunityMeshVertex::default(); 3];
    let mut old_indices = [0; 3];
    let mut old_submeshes = [DisunityMeshSubMesh::default(); 1];
    unsafe {
        // SAFETY: output buffers have the stored mesh's three vertices, indices and one submesh.
        assert_eq!(
            disunity_mesh_read(
                world,
                ids[0],
                &mut old_info,
                old_vertices.as_mut_ptr(),
                old_indices.as_mut_ptr(),
                old_submeshes.as_mut_ptr()
            )
            .code,
            0
        );
    }
    assert!(old_vertices.iter().all(|vertex| vertex.x == 0.0));
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn an_unstored_mesh_draw_is_refused_until_its_first_store() {
    let world = new_world();
    let material = material(world);
    assert_ne!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 6.0);
    assert_eq!(draw(world, material, 0), 0);
    let ids: Vec<_> = snapshot(world)
        .work
        .iter()
        .filter_map(|w| match w {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(ids, [FIRST_PLAYER_MESH]);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn stores_without_a_draw_use_no_version_identity() {
    let world = new_world();
    store_mesh_x(world, FIRST_PLAYER_MESH, 1.0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 2.0);
    let material = material(world);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 3.0);
    assert_eq!(draw(world, material, 0), 0);
    let ids: Vec<_> = snapshot(world)
        .work
        .iter()
        .filter_map(|work| match work {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(ids, [1, FIRST_PLAYER_MESH]);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn rejected_fixed_and_channel_stores_do_not_redirect_or_change_contents() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(store_channels(world, FIRST_PLAYER_MESH, 3.0), 0);
    assert_eq!(draw(world, material, 0), 0);
    let bad = DisunityMeshInfo {
        identity: FIRST_PLAYER_MESH,
        vertex_count: 3,
        index_count: 2,
        submesh_count: 1,
        ..Default::default()
    };
    let vertices = [DisunityMeshVertex::default(); 3];
    let indices = [0, 1];
    let submeshes = [DisunityMeshSubMesh::default(); 1];
    assert_ne!(
        unsafe {
            disunity_mesh_store(
                world,
                FIRST_PLAYER_MESH,
                &bad,
                vertices.as_ptr(),
                indices.as_ptr(),
                submeshes.as_ptr(),
            )
        }
        .code,
        0
    );
    let bad_channels = [DisunityMeshChannel {
        number: 0,
        dimension: 1,
        offset: 0,
    }];
    let bad_info = DisunityMeshChannelsInfo {
        identity: FIRST_PLAYER_MESH,
        vertex_count: 3,
        channel_count: 1,
        float_count: 3,
        ..Default::default()
    };
    let invalid_data = [f32::NAN; 3];
    assert_ne!(
        unsafe {
            disunity_mesh_channels_store(
                world,
                &bad_info,
                bad_channels.as_ptr(),
                invalid_data.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
            )
        }
        .code,
        0
    );
    assert_eq!(draw(world, material, 0), 0);
    let ids: Vec<_> = snapshot(world)
        .work
        .iter()
        .filter_map(|w| match w {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(ids, [FIRST_PLAYER_MESH, FIRST_PLAYER_MESH]);
    assert_eq!(read_channels(world, FIRST_PLAYER_MESH).1, [3.0; 3]);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn both_stores_reject_reserved_version_identities_without_mutation() {
    let world = new_world();
    let identity = 1;
    let info = DisunityMeshInfo {
        identity,
        vertex_count: 3,
        index_count: 3,
        submesh_count: 1,
        ..Default::default()
    };
    let vertices = [DisunityMeshVertex::default(); 3];
    let indices = [0, 1, 2];
    let submeshes = [DisunityMeshSubMesh {
        slot: 0,
        first_index: 0,
        index_count: 3,
    }];
    assert_ne!(
        unsafe {
            disunity_mesh_store(
                world,
                identity,
                &info,
                vertices.as_ptr(),
                indices.as_ptr(),
                submeshes.as_ptr(),
            )
        }
        .code,
        0
    );
    let channel_info = DisunityMeshChannelsInfo {
        identity,
        vertex_count: 3,
        channel_count: 1,
        float_count: 3,
        ..Default::default()
    };
    let channels = [DisunityMeshChannel {
        number: 0,
        dimension: 1,
        offset: 0,
    }];
    let data = [4.0; 3];
    assert_ne!(
        unsafe {
            disunity_mesh_channels_store(
                world,
                &channel_info,
                channels.as_ptr(),
                data.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
            )
        }
        .code,
        0
    );
    assert_eq!(read_channels(world, identity).0.present, 0);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}
