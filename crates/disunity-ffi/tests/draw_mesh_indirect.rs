//! A command buffer's indirect mesh draw through the ABI: the call forwards the stored mesh's
//! identity, matrix, material, sub-mesh, pass, the staged draw block and where the draw args are,
//! as one record. A null matrix, an identity nothing stored, a dead buffer, an offset that is not a
//! multiple of 4 and an offset that leaves fewer than 20 bytes are refused, record nothing and
//! consume the staged block.
#[path = "common/frame.rs"]
mod frame;

use frame::snapshot;
use worldrunner_disunity_ffi::graphics_properties::*;
use worldrunner_disunity_ffi::{abi::*, compute::*, graphics::*, graphics_context::*, meshes::*};
use worldrunner_world_simulation::graphics::{ComputeBufferId, MaterialId, OffscreenWork};

const SCOPE_DRAW: u32 = 3;

fn new_world() -> u64 {
    let mut world = 0;
    unsafe { assert_eq!(disunity_world_create(&mut world).code, 0) };
    world
}

fn material(world: u64) -> u64 {
    let (mut shader, mut material) = (0, 0);
    unsafe {
        assert_eq!(
            disunity_shader_create(world, b"Trees".as_ptr(), 5, &mut shader).code,
            0
        );
        assert_eq!(
            disunity_material_create(world, shader, &mut material).code,
            0
        );
    }
    material
}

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
    // SAFETY: input pointers refer to live records and arrays with the declared counts.
    unsafe {
        let stored = disunity_mesh_store(
            world,
            identity,
            &info,
            vertices.as_ptr(),
            indices.as_ptr(),
            submeshes.as_ptr(),
        );
        assert_eq!(stored.code, 0);
    }
}

fn read_mesh_x(world: u64, identity: u64) -> f32 {
    let mut info = DisunityMeshInfo {
        vertex_count: 3,
        index_count: 3,
        submesh_count: 1,
        ..Default::default()
    };
    let mut vertices = [DisunityMeshVertex::default(); 3];
    let mut indices = [0; 3];
    let mut submeshes = [DisunityMeshSubMesh::default(); 1];
    // SAFETY: output buffers match the one-triangle mesh stored by this test.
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
    vertices[0].x
}

/// A buffer of 64 bytes.
fn buffer(world: u64) -> u64 {
    let desc = DisunityComputeBufferDesc {
        count: 16,
        stride: 4,
        kind: 0,
    };
    let mut id = 0;
    unsafe {
        assert_eq!(
            disunity_compute_buffer_create(world, &desc, &mut id).code,
            0
        )
    };
    id
}

fn draw_indirect(world: u64, material: u64, args: u64, offset: u64) -> i32 {
    let matrix = [0.0_f32; 16];
    unsafe {
        disunity_offscreen_draw_mesh_indirect(
            world,
            FIRST_PLAYER_MESH,
            matrix.as_ptr(),
            material,
            0,
            0,
            args,
            offset,
        )
    }
    .code
}

fn stage_float(world: u64, name: &str, value: f32) -> i32 {
    let length = u32::try_from(name.len()).unwrap();
    unsafe { disunity_shader_float_write(world, SCOPE_DRAW, 0, name.as_ptr(), length, value) }.code
}

#[test]
fn every_field_reaches_the_frame_as_one_indirect_draw() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH + 3);
    let args = buffer(world);
    let matrix: [f32; 16] = std::array::from_fn(|i| 1.0 + i as f32);
    let code = unsafe {
        disunity_offscreen_draw_mesh_indirect(
            world,
            FIRST_PLAYER_MESH + 3,
            matrix.as_ptr(),
            material,
            4,
            -1,
            args,
            44,
        )
    }
    .code;
    assert_eq!(code, 0);
    let taken = snapshot(world).work;
    assert_eq!(taken.len(), 1);
    assert_eq!(
        taken[0],
        OffscreenWork::DrawMeshIndirect {
            mesh: FIRST_PLAYER_MESH + 3,
            matrix,
            material: MaterialId::from_bits(material),
            submesh: 4,
            pass: -1,
            block: None,
            args: ComputeBufferId::from_bits(args),
            offset: 44,
        }
    );
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn the_first_and_the_last_word_position_of_the_buffer_are_accepted() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    let args = buffer(world);
    assert_eq!(draw_indirect(world, material, args, 0), 0);
    assert_eq!(draw_indirect(world, material, args, 44), 0);
    assert_eq!(snapshot(world).work.len(), 2);
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn a_draw_the_world_or_the_store_refuses_records_nothing() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    let args = buffer(world);
    let dead = buffer(world);
    assert_eq!(disunity_compute_buffer_destroy(world, dead).code, 0);
    let good = [0.0_f32; 16];
    let mesh = FIRST_PLAYER_MESH;
    unsafe {
        let call = |mesh: u64, matrix: *const f32, args: u64, offset: u64| {
            disunity_offscreen_draw_mesh_indirect(world, mesh, matrix, material, 0, 0, args, offset)
        };
        let refused = [
            call(mesh, std::ptr::null(), args, 0),
            call(mesh + 1, good.as_ptr(), args, 0),
            call(mesh, good.as_ptr(), dead, 0),
            call(mesh, good.as_ptr(), args + 1_000, 0),
            call(mesh, good.as_ptr(), args, 2),
            call(mesh, good.as_ptr(), args, 48),
            call(mesh, good.as_ptr(), args, 64),
            call(mesh, good.as_ptr(), args, u64::MAX - 3),
        ];
        for (index, result) in refused.iter().enumerate() {
            assert_ne!(result.code, 0, "case {index}");
        }
        let bad_material = disunity_offscreen_draw_mesh_indirect(
            world,
            mesh,
            good.as_ptr(),
            material + 1_000,
            0,
            0,
            args,
            0,
        );
        assert_ne!(bad_material.code, 0);
    }
    assert!(snapshot(world).work.is_empty());
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn a_refused_indirect_draw_consumes_the_staged_block_and_a_good_one_carries_it() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    let args = buffer(world);
    assert_eq!(stage_float(world, "_Fade", 0.5), 0);
    assert_ne!(draw_indirect(world, material, args, 2), 0);
    assert_eq!(draw_indirect(world, material, args, 0), 0);
    assert_eq!(stage_float(world, "_Fade", 0.75), 0);
    assert_eq!(draw_indirect(world, material, args, 0), 0);
    let taken = snapshot(world).work;
    assert_eq!(taken.len(), 2);
    let blocks: Vec<bool> = taken
        .iter()
        .map(|record| match record {
            OffscreenWork::DrawMeshIndirect { block, .. } => block.is_some(),
            other => panic!("expected an indirect draw, got {other:?}"),
        })
        .collect();
    assert_eq!(
        blocks,
        vec![false, true],
        "the refused draw took the first block"
    );
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}

#[test]
fn indirect_draws_redirect_to_the_contents_seen_before_store() {
    let world = new_world();
    let material = material(world);
    store_mesh(world, FIRST_PLAYER_MESH);
    let args = buffer(world);
    assert_eq!(draw_indirect(world, material, args, 0), 0);
    store_mesh_x(world, FIRST_PLAYER_MESH, 8.0);
    assert_eq!(draw_indirect(world, material, args, 0), 0);
    let ids: Vec<_> = snapshot(world)
        .work
        .iter()
        .filter_map(|work| match work {
            OffscreenWork::DrawMeshIndirect { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(read_mesh_x(world, ids[0]), 0.0);
    assert_eq!(read_mesh_x(world, ids[1]), 8.0);
    // SAFETY: `world` was created by this test and is destroyed once.
    unsafe { assert_eq!(disunity_world_destroy(world).code, 0) };
}
