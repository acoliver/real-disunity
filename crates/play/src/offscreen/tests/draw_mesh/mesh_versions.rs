//! Pixel regressions for mesh versions captured by individual draw records.

use glam::Mat4;
use worldrunner_disunity_ffi::{
    graphics_batch::DisunityDrawBatch,
    mesh_channels::{DisunityMeshChannel, DisunityMeshChannelsInfo, DisunityMeshRange},
    meshes::{DisunityMeshInfo, DisunityMeshSubMesh, DisunityMeshVertex},
    test_support::TestWorld,
};
use worldrunner_disunity_runtime::{
    MeshChannel, MeshChannels, MeshRange, PlayerTexture, TextureSampler,
};
use worldrunner_render_program::unity::synthetic::dots::{HEADER, METADATA, matrix, word};
use worldrunner_world_simulation::graphics::OffscreenWork;

use super::{PlayerKernels, SIDE, host};
use crate::offscreen::assets::{AssetError, Assets};

const MESH: u64 = (1 << 42) + 21;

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

fn store(world: &TestWorld, mesh: &MeshChannels) {
    let positions = &mesh.channels[0].data;
    let vertices: Vec<DisunityMeshVertex> = positions
        .chunks_exact(3)
        .map(|position| DisunityMeshVertex {
            x: position[0],
            y: position[1],
            z: position[2],
            ..Default::default()
        })
        .collect();
    let submeshes = [DisunityMeshSubMesh {
        slot: 0,
        first_index: 0,
        index_count: 6,
    }];
    let info = DisunityMeshInfo {
        identity: MESH,
        vertex_count: u32::try_from(vertices.len()).unwrap(),
        index_count: u32::try_from(mesh.indices.len()).unwrap(),
        submesh_count: u32::try_from(submeshes.len()).unwrap(),
        ..Default::default()
    };
    world.store_mesh(MESH, &info, &vertices, &mesh.indices, &submeshes);
    store_channels(world, mesh);
}

fn store_channels(world: &TestWorld, mesh: &MeshChannels) {
    let channels: Vec<DisunityMeshChannel> = mesh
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
    let data: Vec<f32> = mesh
        .channels
        .iter()
        .flat_map(|channel| channel.data.iter().copied())
        .collect();
    let ranges: Vec<DisunityMeshRange> = mesh
        .ranges
        .iter()
        .map(|range| DisunityMeshRange {
            start: range.start,
            count: range.count,
            base_vertex: range.base_vertex,
            topology: range.topology,
        })
        .collect();
    let info = DisunityMeshChannelsInfo {
        identity: MESH,
        vertex_count: mesh.vertex_count,
        channel_count: u32::try_from(channels.len()).unwrap(),
        float_count: u32::try_from(data.len()).unwrap(),
        index_count: u32::try_from(mesh.indices.len()).unwrap(),
        range_count: u32::try_from(ranges.len()).unwrap(),
        ..Default::default()
    };
    world.store_channels(&info, &channels, &data, &mesh.indices, &ranges);
}

fn read_channels(world: &TestWorld, identity: u64, known: u64) -> Option<MeshChannels> {
    let (info, channels, data, indices, ranges) = world.read_channels(identity, known);
    if info.present == 0 || info.changed == 0 {
        return None;
    }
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
    Some(MeshChannels {
        generation: info.generation,
        vertex_count: info.vertex_count,
        channels,
        indices,
        ranges,
    })
}

struct EngineAssets<'a>(&'a TestWorld);

impl Assets for EngineAssets<'_> {
    fn mesh(&self, identity: u64, known: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(read_channels(self.0, identity, known))
    }

    fn texture(&self, _: u64, _: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok(None)
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

fn draw(world: &TestWorld, material: u64) {
    let matrix = Mat4::IDENTITY.to_cols_array();
    world.draw_mesh(MESH, &matrix, material);
}

fn assert_mesh_versions_draw_to_their_own_halves() {
    let world = TestWorld::new();
    let material = world.shader_and_material(b"texcoords_first");
    let target = world.target(SIDE, SIDE);
    world.identity_view(&Mat4::IDENTITY.to_cols_array());
    store(&world, &rectangle(-1.0, 0.0, [1.0, 0.0, 0.0]));
    draw(&world, material);
    store(&world, &rectangle(0.0, 1.0, [0.0, 0.0, 1.0]));
    draw(&world, material);
    let request = world.request_pixels(target, SIDE, SIDE);
    let snapshot =
        worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot(world.id()).unwrap();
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
    let outcome = host.flush(&snapshot, &EngineAssets(&world)).unwrap();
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
    let bytes: Vec<[u8; 4]> = answer
        .rgba
        .chunks_exact(4)
        .map(|rgba| std::array::from_fn(|channel| byte(rgba[channel])))
        .collect();
    assert_eq!(bytes.len(), (SIDE * SIDE) as usize);
    for row in 0..SIDE as usize {
        let row_pixels = &bytes[row * SIDE as usize..(row + 1) * SIDE as usize];
        assert_eq!(&row_pixels[..2], &[[255, 255, 0, 255]; 2]);
        assert_eq!(&row_pixels[2..], &[[0, 255, 255, 255]; 2]);
    }
}

/// The 8-bit value the target held for a channel that came back as a float.
fn byte(channel: f32) -> u8 {
    let rounded = (channel * 255.0).round();
    (0..=u8::MAX)
        .find(|value| f32::from(*value).to_bits() == rounded.to_bits())
        .expect("readback channel must represent an RGBA8 value")
}

#[test]
fn draw_mesh_records_keep_the_positions_and_uvs_seen_by_each_draw() {
    assert_mesh_versions_draw_to_their_own_halves();
}

fn batch_buffer(world: &TestWorld) -> (u64, u32) {
    let mut bytes = vec![0; HEADER];
    bytes.extend(matrix(0, 1).iter().flat_map(|value| value.to_le_bytes()));
    world.compute_buffer(&bytes)
}

fn draw_batch(world: &TestWorld, material: u64, buffer: u64, size: u32) {
    let names = METADATA.as_bytes();
    let words = [word()];
    let visible = [0];
    let record = DisunityDrawBatch {
        mesh: MESH,
        material,
        buffer,
        size: u64::from(size),
        pass: -1,
        metadata_count: u32::try_from(words.len()).unwrap(),
        names_len: u32::try_from(names.len()).unwrap(),
        visible_count: u32::try_from(visible.len()).unwrap(),
        split_visibility_mask: 1,
        ..Default::default()
    };
    world.draw_batch(&record, names, &words, &visible, &[]);
}

fn assert_batch_versions_draw_to_their_own_halves() {
    let world = TestWorld::new();
    let material = world.shader_and_material(b"dots");
    let target = world.target(SIDE, SIDE);
    world.identity_view(&Mat4::IDENTITY.to_cols_array());
    let (buffer, size) = batch_buffer(&world);
    store(&world, &rectangle(-1.0, 0.0, [1.0, 0.0, 0.0]));
    draw_batch(&world, material, buffer, size);
    store(&world, &rectangle(0.0, 1.0, [0.0, 0.0, 1.0]));
    draw_batch(&world, material, buffer, size);
    let request = world.request_pixels(target, SIDE, SIDE);
    let snapshot =
        worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot(world.id()).unwrap();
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
    let outcome = host.flush(&snapshot, &EngineAssets(&world)).unwrap();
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
    let bytes: Vec<[u8; 4]> = answer
        .rgba
        .chunks_exact(4)
        .map(|rgba| std::array::from_fn(|channel| byte(rgba[channel])))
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
