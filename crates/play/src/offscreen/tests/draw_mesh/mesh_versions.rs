//! Pixel regressions for mesh versions captured by individual draw records.

use glam::Mat4;
use worldrunner_disunity_ffi::{
    abi::{disunity_world_create, disunity_world_destroy},
    compute::{
        DisunityComputeBufferDesc, disunity_compute_buffer_create, disunity_compute_buffer_write,
    },
    graphics::{
        DisunityRenderTexture, disunity_material_create, disunity_render_texture_create,
        disunity_shader_create, disunity_shader_source_write,
    },
    graphics_batch::{DisunityDrawBatch, disunity_offscreen_draw_mesh_batch},
    graphics_commands::{
        DisunityTargetRef, disunity_offscreen_clear_render_target,
        disunity_offscreen_set_render_target,
    },
    graphics_context::{disunity_offscreen_draw_mesh, disunity_offscreen_set_view_projection},
    graphics_properties::disunity_shader_vector_write,
    graphics_readback::disunity_render_texture_read_pixels,
    mesh_channels::{
        DisunityMeshChannel, DisunityMeshChannelsInfo, DisunityMeshRange,
        disunity_mesh_channels_read, disunity_mesh_channels_store,
    },
    meshes::{DisunityMeshInfo, DisunityMeshSubMesh, DisunityMeshVertex, disunity_mesh_store},
};
use worldrunner_disunity_runtime::{
    MeshChannel, MeshChannels, MeshRange, PlayerTexture, TextureSampler,
};
use worldrunner_render_program::unity::synthetic::dots::{HEADER, METADATA, matrix, word};
use worldrunner_world_simulation::graphics::OffscreenWork;

use super::{PlayerKernels, SIDE, host};
use crate::offscreen::assets::{AssetError, Assets};

const MESH: u64 = (1 << 42) + 21;
const GREEN: [u8; 4] = [0, 255, 0, 255];

struct WorldHandle(u64);

impl Drop for WorldHandle {
    fn drop(&mut self) {
        // SAFETY: The handle was created by this test and is destroyed once by this guard.
        unsafe { assert_eq!(disunity_world_destroy(self.0).code, 0) };
    }
}

fn world() -> WorldHandle {
    let mut handle = 0;
    // SAFETY: `handle` is a writable output record for the new world handle.
    unsafe { assert_eq!(disunity_world_create(&mut handle).code, 0) };
    WorldHandle(handle)
}

fn check(code: i32) {
    assert_eq!(code, 0);
}

fn shader_and_material(world: u64, source: &[u8]) -> u64 {
    let (mut shader, mut material) = (0, 0);
    let name = b"Versions";
    // SAFETY: The name, source and output records remain live for each ABI call.
    unsafe {
        check(disunity_shader_create(world, name.as_ptr(), name.len() as u32, &mut shader).code);
        check(
            disunity_shader_source_write(world, shader, source.as_ptr(), source.len() as u32, 0)
                .code,
        );
        check(disunity_material_create(world, shader, &mut material).code);
    }
    set_tint(world, material, [0.0, 0.0, 0.0, 1.0]);
    material
}

fn set_tint(world: u64, material: u64, tint: [f32; 4]) {
    let name = b"_Tint";
    // SAFETY: The property name and four tint values are readable for this call.
    unsafe {
        check(
            disunity_shader_vector_write(
                world,
                0,
                material,
                name.as_ptr(),
                name.len() as u32,
                tint.as_ptr(),
            )
            .code,
        );
    }
}

fn target(world: u64) -> u64 {
    let desc = DisunityRenderTexture {
        width: SIDE,
        height: SIDE,
        format: 8,
        mip_count: 1,
        dimension: 2,
        volume_depth: 1,
        ..Default::default()
    };
    let mut id = 0;
    // SAFETY: `desc` is readable and `id` writable for this call.
    unsafe { check(disunity_render_texture_create(world, &desc, &mut id).code) };
    let target = DisunityTargetRef {
        kind: 0,
        render: id,
        ..Default::default()
    };
    // SAFETY: `target` is a readable target record and the clear color is four readable floats.
    unsafe {
        check(
            disunity_offscreen_set_render_target(world, &target, 1, std::ptr::null(), 0, -1, -1)
                .code,
        );
        check(
            disunity_offscreen_clear_render_target(
                world,
                1,
                GREEN.map(|byte| f32::from(byte) / 255.0).as_ptr(),
                1.0,
                0,
            )
            .code,
        );
    }
    id
}

fn identity_view(world: u64) {
    let identity = Mat4::IDENTITY.to_cols_array();
    // SAFETY: Both matrix slices hold the 16 readable floats each required by the ABI.
    unsafe {
        check(
            disunity_offscreen_set_view_projection(world, identity.as_ptr(), identity.as_ptr())
                .code,
        )
    };
}

fn rectangle(x0: f32, x1: f32, uv: [f32; 3]) -> MeshChannels {
    MeshChannels {
        generation: 1,
        vertex_count: 4,
        channels: vec![
            MeshChannel {
                number: 0,
                dimension: 3,
                data: vec![x0, -1.0, 0.0, x1, -1.0, 0.0, x0, 1.0, 0.0, x1, 1.0, 0.0],
            },
            MeshChannel {
                number: 4,
                dimension: 4,
                data: (0..4).flat_map(|_| [uv[0], uv[1], 0.0, 1.0]).collect(),
            },
            MeshChannel {
                number: 5,
                dimension: 4,
                data: (0..4).flat_map(|_| [uv[2], 0.0, 0.0, 1.0]).collect(),
            },
        ],
        indices: vec![0, 1, 2, 2, 1, 3],
        ranges: vec![MeshRange {
            start: 0,
            count: 6,
            base_vertex: 0,
            topology: 0,
        }],
    }
}

fn store(world: u64, mesh: &MeshChannels) {
    store_fixed_mesh(world, mesh);
    store_mesh_channels(world, mesh);
}

fn store_fixed_mesh(world: u64, mesh: &MeshChannels) {
    let positions = &mesh.channels[0].data;
    let vertices: Vec<_> = positions
        .chunks_exact(3)
        .map(|position| DisunityMeshVertex {
            x: position[0],
            y: position[1],
            z: position[2],
            ..Default::default()
        })
        .collect();
    let info = DisunityMeshInfo {
        identity: MESH,
        vertex_count: 4,
        index_count: 6,
        submesh_count: 1,
        ..Default::default()
    };
    let submesh = [DisunityMeshSubMesh {
        slot: 0,
        first_index: 0,
        index_count: 6,
    }];
    // SAFETY: Every input points to live arrays with counts matching the info record.
    unsafe {
        check(
            disunity_mesh_store(
                world,
                MESH,
                &info,
                vertices.as_ptr(),
                mesh.indices.as_ptr(),
                submesh.as_ptr(),
            )
            .code,
        );
    }
}

fn store_mesh_channels(world: u64, mesh: &MeshChannels) {
    let channels: Vec<_> = mesh
        .channels
        .iter()
        .scan(0_u32, |offset, channel| {
            let current = *offset;
            *offset += u32::try_from(channel.data.len()).unwrap();
            Some(DisunityMeshChannel {
                number: channel.number,
                dimension: channel.dimension,
                offset: current,
            })
        })
        .collect();
    let data: Vec<_> = mesh
        .channels
        .iter()
        .flat_map(|channel| channel.data.iter().copied())
        .collect();
    let info = DisunityMeshChannelsInfo {
        identity: MESH,
        vertex_count: 4,
        channel_count: channels.len() as u32,
        float_count: data.len() as u32,
        index_count: 6,
        range_count: 1,
        ..Default::default()
    };
    let ranges = [DisunityMeshRange {
        start: 0,
        count: 6,
        base_vertex: 0,
        topology: 0,
    }];
    // SAFETY: Each input points to a live array with the capacities declared by `info`.
    unsafe {
        check(
            disunity_mesh_channels_store(
                world,
                &info,
                channels.as_ptr(),
                data.as_ptr(),
                mesh.indices.as_ptr(),
                ranges.as_ptr(),
            )
            .code,
        );
    }
}

fn read_channels(world: u64, mut info: DisunityMeshChannelsInfo) -> MeshChannels {
    let mut channels = vec![DisunityMeshChannel::default(); info.channel_count as usize];
    let mut data = vec![0.0; info.float_count as usize];
    let mut indices = vec![0; info.index_count as usize];
    let mut ranges = vec![DisunityMeshRange::default(); info.range_count as usize];
    // SAFETY: Every output buffer is writable with the exact capacity requested in `info`.
    check(unsafe {
        disunity_mesh_channels_read(
            world,
            &mut info,
            channels.as_mut_ptr(),
            data.as_mut_ptr(),
            indices.as_mut_ptr(),
            ranges.as_mut_ptr(),
        )
        .code
    });
    let channels = channels
        .into_iter()
        .map(|channel| {
            let start = channel.offset as usize;
            let end = start + channel.dimension as usize * info.vertex_count as usize;
            MeshChannel {
                number: channel.number,
                dimension: channel.dimension,
                data: data[start..end].to_vec(),
            }
        })
        .collect();
    let ranges = ranges
        .into_iter()
        .map(|range| MeshRange {
            start: range.start,
            count: range.count,
            base_vertex: range.base_vertex,
            topology: range.topology,
        })
        .collect();
    MeshChannels {
        generation: info.generation,
        vertex_count: info.vertex_count,
        channels,
        indices,
        ranges,
    }
}

struct EngineAssets(u64);

impl Assets for EngineAssets {
    fn mesh(&self, identity: u64, known: u64) -> Result<Option<MeshChannels>, AssetError> {
        let mut info = DisunityMeshChannelsInfo {
            identity,
            generation: known,
            ..Default::default()
        };
        // SAFETY: The info record is writable and zero-capacity buffers are null.
        check(unsafe {
            disunity_mesh_channels_read(
                self.0,
                &mut info,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
            .code
        });
        if info.present == 0 || info.changed == 0 {
            return Ok(None);
        }
        info.generation = known;
        Ok(Some(read_channels(self.0, info)))
    }

    fn texture(&self, _: u64, _: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok(None)
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

fn draw(world: u64, material: u64) {
    let matrix = Mat4::IDENTITY.to_cols_array();
    // SAFETY: `matrix` holds the 16 readable values required by the draw call.
    unsafe {
        check(disunity_offscreen_draw_mesh(world, MESH, matrix.as_ptr(), material, 0, -1).code)
    };
}

fn request_pixels(world: u64, target: u64) -> u64 {
    let mut request = 0;
    // SAFETY: `request` is a writable output record.
    unsafe {
        check(
            disunity_render_texture_read_pixels(world, target, 0, 0, SIDE, SIDE, &mut request).code,
        )
    };
    request
}

fn assert_mesh_versions_draw_to_their_own_halves() {
    let world = world();
    let material = shader_and_material(world.0, b"texcoords_first");
    let target = target(world.0);
    identity_view(world.0);
    store(world.0, &rectangle(-1.0, 0.0, [1.0, 0.0, 0.0]));
    draw(world.0, material);
    store(world.0, &rectangle(0.0, 1.0, [0.0, 0.0, 1.0]));
    draw(world.0, material);
    let request = request_pixels(world.0, target);
    let snapshot =
        worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot(world.0).unwrap();
    let identities: Vec<_> = snapshot
        .work
        .iter()
        .filter_map(|work| match work {
            OffscreenWork::DrawMesh { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(identities.len(), 2);
    assert_ne!(identities[0], identities[1]);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let outcome = host.flush(&snapshot, &EngineAssets(world.0)).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    let answer = outcome
        .pixels
        .iter()
        .find(|answer| answer.request == request)
        .unwrap();
    let bytes: Vec<_> = answer
        .rgba
        .chunks_exact(4)
        .map(|rgba| std::array::from_fn(|channel| (rgba[channel] * 255.0).round() as u8))
        .collect();
    assert_eq!(bytes.len(), (SIDE * SIDE) as usize);
    for row in 0..SIDE as usize {
        let row_pixels = &bytes[row * SIDE as usize..(row + 1) * SIDE as usize];
        assert_eq!(&row_pixels[..2], &[[255, 255, 0, 255]; 2]);
        assert_eq!(&row_pixels[2..], &[[0, 255, 255, 255]; 2]);
    }
}

#[test]
fn draw_mesh_records_keep_the_positions_and_uvs_seen_by_each_draw() {
    assert_mesh_versions_draw_to_their_own_halves();
}

fn batch_buffer(world: u64) -> (u64, u32) {
    let mut bytes = vec![0; HEADER];
    bytes.extend(matrix(0, 1).iter().flat_map(|value| value.to_le_bytes()));
    let desc = DisunityComputeBufferDesc {
        count: u32::try_from(bytes.len() / 4).unwrap(),
        stride: 4,
        kind: 0,
    };
    let mut buffer = 0;
    // SAFETY: `desc` is readable and `buffer` writable for this call.
    unsafe { check(disunity_compute_buffer_create(world, &desc, &mut buffer).code) };
    // SAFETY: `bytes` remains readable for the number of bytes declared by its length.
    unsafe {
        check(
            disunity_compute_buffer_write(
                world,
                buffer,
                0,
                bytes.as_ptr(),
                u32::try_from(bytes.len()).unwrap(),
            )
            .code,
        );
    }
    (buffer, u32::try_from(bytes.len()).unwrap())
}

fn draw_batch(world: u64, material: u64, buffer: u64, size: u32) {
    let names = METADATA.as_bytes();
    let words = [word()];
    let visible = [0];
    let record = DisunityDrawBatch {
        mesh: MESH,
        material,
        buffer,
        size: u64::from(size),
        pass: -1,
        metadata_count: 1,
        names_len: u32::try_from(names.len()).unwrap(),
        visible_count: 1,
        split_visibility_mask: 1,
        ..Default::default()
    };
    // SAFETY: All pointers reference live inputs with lengths matching the batch record.
    unsafe {
        check(
            disunity_offscreen_draw_mesh_batch(
                world,
                &record,
                names.as_ptr(),
                words.as_ptr(),
                visible.as_ptr(),
                std::ptr::null(),
            )
            .code,
        );
    }
}

fn assert_batch_versions_draw_to_their_own_halves() {
    let world = world();
    let material = shader_and_material(world.0, b"dots");
    let target = target(world.0);
    identity_view(world.0);
    let (buffer, size) = batch_buffer(world.0);
    store(world.0, &rectangle(-1.0, 0.0, [1.0, 0.0, 0.0]));
    draw_batch(world.0, material, buffer, size);
    store(world.0, &rectangle(0.0, 1.0, [0.0, 0.0, 1.0]));
    draw_batch(world.0, material, buffer, size);
    let request = request_pixels(world.0, target);
    let snapshot =
        worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot(world.0).unwrap();
    let identities: Vec<_> = snapshot
        .work
        .iter()
        .filter_map(|work| match work {
            OffscreenWork::DrawMeshBatch { mesh, .. } => Some(*mesh),
            _ => None,
        })
        .collect();
    assert_eq!(identities.len(), 2);
    assert_ne!(identities[0], identities[1]);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let outcome = host.flush(&snapshot, &EngineAssets(world.0)).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    let answer = outcome
        .pixels
        .iter()
        .find(|answer| answer.request == request)
        .unwrap();
    let bytes: Vec<_> = answer
        .rgba
        .chunks_exact(4)
        .map(|rgba| std::array::from_fn(|channel| (rgba[channel] * 255.0).round() as u8))
        .collect();
    assert_eq!(bytes.len(), (SIDE * SIDE) as usize);
    for row in 0..SIDE as usize {
        let row_pixels = &bytes[row * SIDE as usize..(row + 1) * SIDE as usize];
        assert_eq!(&row_pixels[..2], &[[0, 102, 153, 255]; 2]);
        assert_eq!(&row_pixels[2..], &[[0, 102, 153, 255]; 2]);
    }
}

#[test]
fn batch_draw_records_keep_the_positions_seen_by_each_draw() {
    assert_batch_versions_draw_to_their_own_halves();
}
