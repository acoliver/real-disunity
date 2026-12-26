//! Mesh versioning through the draw and read ABI, including fixed mesh and channel contents.
#[path = "common/frame.rs"]
mod frame;

use frame::snapshot;
use worldrunner_disunity_ffi::{
    abi::*, graphics::*, graphics_context::*, mesh_channels::*, meshes::*,
};
use worldrunner_world_simulation::graphics::OffscreenWork;

fn new_world() -> u64 {
    let mut world = 0;
    // SAFETY: `world` is a writable output record.
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    world
}

fn material(world: u64) -> u64 {
    let (mut shader, mut material) = (0, 0);
    // SAFETY: names and output records remain valid for each call.
    unsafe {
        assert_eq!(
            disunity_shader_create(world, b"Versions".as_ptr(), 8, &mut shader).code,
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
    assert_eq!(try_store_mesh(world, identity, x, &[0, 1, 2]), 0);
}

/// Stores three vertices with one sub-mesh over `indices`, returning the result code.
fn try_store_mesh(world: u64, identity: u64, x: f32, indices: &[u32]) -> i32 {
    let index_count = u32::try_from(indices.len()).unwrap();
    let info = DisunityMeshInfo {
        identity,
        vertex_count: 3,
        index_count,
        submesh_count: 1,
        ..Default::default()
    };
    let vertices = [DisunityMeshVertex {
        x,
        ..Default::default()
    }; 3];
    let submeshes = [DisunityMeshSubMesh {
        slot: 0,
        first_index: 0,
        index_count,
    }];
    // SAFETY: all input pointers refer to live records or arrays with the declared counts.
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
    .code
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
    // SAFETY: input pointers refer to live channel and data arrays with the declared counts.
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
    // SAFETY: the record is writable and all zero-capacity buffers are null.
    unsafe {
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

/// Reads in two steps as the runtime does: the second read asks for the identity the first one reported.
fn read_channels(world: u64, identity: u64) -> (DisunityMeshChannelsInfo, [f32; 3]) {
    let mut info = DisunityMeshChannelsInfo {
        identity,
        ..Default::default()
    };
    // SAFETY: `info` is writable and every buffer with a capacity of zero is null.
    let sizes = unsafe {
        disunity_mesh_channels_read(
            world,
            &mut info,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(sizes.code, 0);
    assert_eq!(info.identity, identity);
    info.generation = 0;
    let mut channels = [DisunityMeshChannel::default(); 1];
    let mut data = [0.0; 3];
    info.channel_count = 1;
    info.float_count = 3;
    // SAFETY: `info` and the output buffers are writable with capacities matching its requested counts.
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

fn draw(world: u64, material: u64, pass: i32) -> i32 {
    let matrix = [0.0_f32; 16];
    // SAFETY: `matrix` contains all 16 elements required by the draw call.
    unsafe {
        disunity_offscreen_draw_mesh(world, FIRST_PLAYER_MESH, matrix.as_ptr(), material, 0, pass)
    }
    .code
}

fn mesh_identities(world: u64) -> Vec<u64> {
    snapshot(world)
        .work
        .iter()
        .filter_map(|record| match record {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect()
}

fn read_mesh_x(world: u64, identity: u64) -> f32 {
    let mut info = DisunityMeshInfo {
        identity,
        vertex_count: 3,
        index_count: 3,
        submesh_count: 1,
        ..Default::default()
    };
    let mut vertices = [DisunityMeshVertex::default(); 3];
    let mut indices = [0; 3];
    let mut submeshes = [DisunityMeshSubMesh::default(); 1];
    // SAFETY: the record is writable and the output arrays have the declared capacities.
    unsafe {
        assert_eq!(
            disunity_mesh_read(
                world,
                identity,
                &mut info,
                vertices.as_mut_ptr(),
                indices.as_mut_ptr(),
                submeshes.as_mut_ptr()
            )
            .code,
            0
        );
    }
    assert_eq!(info.identity, identity);
    assert!(vertices.iter().all(|vertex| vertex.x == vertices[0].x));
    vertices[0].x
}

#[test]
fn a_mesh_edit_between_draws_preserves_the_first_draw_contents() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 9.0);
    assert_eq!(draw(world, material, 0), 0);
    let ids = mesh_identities(world);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_mesh_x(world, ids[0]), 0.0);
    assert_eq!(read_mesh_x(world, ids[1]), 9.0);
    assert_eq!(
        mesh_present(world, ids[0]),
        1,
        "a new version survives the take naming it"
    );
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn several_mesh_stores_between_draws_keep_one_version() {
    let world = new_world();
    let material = material(world);
    store_mesh_x(world, FIRST_PLAYER_MESH, 1.0);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 4.0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 7.0);
    assert_eq!(draw(world, material, 0), 0);
    let ids = mesh_identities(world);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_mesh_x(world, ids[0]), 1.0);
    assert_eq!((mesh_present(world, 1), mesh_present(world, 2)), (1, 0));
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn storing_without_a_new_draw_does_not_create_another_version() {
    let world = new_world();
    let material = material(world);
    store_mesh_x(world, FIRST_PLAYER_MESH, 1.0);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 2.0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 3.0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 4.0);
    assert_eq!((mesh_present(world, 1), mesh_present(world, 2)), (1, 0));
    assert_eq!(mesh_identities(world), [1]);
    assert_eq!(read_mesh_x(world, 1), 1.0);
    assert_eq!(read_mesh_x(world, FIRST_PLAYER_MESH), 4.0);
    // SAFETY: `world` was created by this test and is destroyed once.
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
    let ids = mesh_identities(world);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_channels(world, ids[0]).1, [1.0; 3]);
    assert_eq!(read_channels(world, ids[1]).1, [9.0; 3]);
    // SAFETY: `world` was created by this test and is destroyed once.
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
    let ids = mesh_identities(world);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_channels(world, ids[0]).1, [2.0; 3]);
    assert_eq!(read_channels(world, ids[1]).1, [8.0; 3]);
    assert_eq!(read_mesh_x(world, ids[0]), 0.0);
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn an_unstored_mesh_draw_is_refused_until_its_first_store() {
    let world = new_world();
    let material = material(world);
    assert_ne!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 6.0);
    assert_eq!(draw(world, material, 0), 0);
    let ids = mesh_identities(world);
    assert_eq!(ids, [FIRST_PLAYER_MESH]);
    // SAFETY: `world` was created by this test and is destroyed once.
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
    let ids = mesh_identities(world);
    assert_eq!(ids, [1, FIRST_PLAYER_MESH]);
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn rejected_fixed_and_channel_stores_do_not_redirect_or_change_contents() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    assert_eq!(store_channels(world, FIRST_PLAYER_MESH, 3.0), 0);
    assert_eq!(draw(world, material, 0), 0);
    assert_ne!(try_store_mesh(world, FIRST_PLAYER_MESH, 5.0, &[0, 1]), 0);
    assert_ne!(store_channels(world, FIRST_PLAYER_MESH, f32::NAN), 0);
    assert_eq!(draw(world, material, 0), 0);
    assert_eq!(
        mesh_identities(world),
        [FIRST_PLAYER_MESH, FIRST_PLAYER_MESH]
    );
    assert_eq!(read_channels(world, FIRST_PLAYER_MESH).1, [3.0; 3]);
    assert_eq!(read_mesh_x(world, FIRST_PLAYER_MESH), 0.0);
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn both_stores_reject_reserved_version_identities_without_mutation() {
    let world = new_world();
    assert_ne!(try_store_mesh(world, 1, 0.0, &[0, 1, 2]), 0);
    assert_ne!(store_channels(world, 1, 4.0), 0);
    assert_eq!(mesh_present(world, 1), 0);
    assert_eq!(read_channels(world, 1).0.present, 0);
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn reading_a_mesh_version_reports_its_own_identity() {
    let world = new_world();
    let material = material(world);
    store_mesh_x(world, FIRST_PLAYER_MESH, 1.0);
    assert_eq!(draw(world, material, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 9.0);
    assert_eq!(draw(world, material, 0), 0);
    let ids = mesh_identities(world);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_mesh_x(world, ids[0]), 1.0);
    let mut info = DisunityMeshInfo {
        identity: ids[0],
        ..Default::default()
    };
    // SAFETY: the record is writable and all zero-capacity buffers are null.
    unsafe {
        assert_eq!(
            disunity_mesh_read(
                world,
                ids[0],
                &mut info,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            )
            .code,
            0
        );
    }
    assert_eq!(info.identity, ids[0]);
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}
