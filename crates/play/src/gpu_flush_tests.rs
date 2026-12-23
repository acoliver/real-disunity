//! Synchronous flush and managed readback tests without a GPU device.
//!
//! The portable compute fixture stores one texture (2 pixels wide, sampled with anisotropy 4)
//! and one mesh (4 vertices, 10 indices) and triggers a flush when the slice runs. The handler
//! below never sees a frame, so whatever it reads comes from the flush itself.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use worldrunner_disunity_runtime::{DisunityHost, GpuFlush};
use worldrunner_world_simulation::graphics::{ComputeBindings, OffscreenWork};

use crate::offscreen::{Assets, BufferWrite, FlushOutcome};
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};

const TEXTURES: u64 = 1 << 40;
const MESHES: u64 = 1 << 41;

/// What one flush read: the texture's width and sampler anisotropy, the mesh's vertex and index
/// counts, and whether a read at the generation just seen came back empty.
type Seen = (u32, u32, u32, usize, bool);

fn read(flush: &mut GpuFlush<'_>) -> Result<Seen, String> {
    let assets: &dyn Assets = &*flush;
    let (texture_id, texture) = (TEXTURES..TEXTURES + 64)
        .find_map(|id| {
            assets
                .texture(id, 0)
                .map_err(|error| error.to_string())
                .transpose()
                .map(|read| read.map(|texture| (id, texture)))
        })
        .transpose()?
        .ok_or("no texture in the flush")?;
    let sampler = assets
        .sampler(texture_id)
        .map_err(|error| error.to_string())?
        .ok_or("no sampler in the flush")?;
    let (mesh_id, mesh) = (MESHES..MESHES + 64)
        .find_map(|id| {
            assets
                .mesh(id, 0)
                .map_err(|error| error.to_string())
                .transpose()
                .map(|read| read.map(|mesh| (id, mesh)))
        })
        .transpose()?
        .ok_or("no mesh in the flush")?;
    let unchanged = assets
        .mesh(mesh_id, mesh.generation)
        .map_err(|error| error.to_string())?
        .is_none()
        && assets
            .texture(texture_id, texture.generation)
            .map_err(|error| error.to_string())?
            .is_none();
    state_thread_group_sizes(flush)?;
    Ok((
        texture.width,
        sampler.aniso_level,
        mesh.vertex_count,
        mesh.indices.len(),
        unchanged,
    ))
}

/// The fixture asks the thread group size of a kernel the data states none for, which a flush
/// answers before the slice goes on.
fn state_thread_group_sizes(flush: &mut GpuFlush<'_>) -> Result<(), String> {
    let snapshot = flush.snapshot().map_err(|error| error.to_string())?;
    for item in &snapshot.work {
        let OffscreenWork::Dispatch { shader, kernel, .. } = item else {
            continue;
        };
        let held = snapshot
            .compute_shaders
            .get(shader)
            .ok_or("a dispatch without its compute shader")?;
        if held.kernels[*kernel as usize].thread_group_size.is_none() {
            flush
                .set_kernel_thread_group_size(shader.to_bits(), *kernel, [4, 2, 1])
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

#[test]
fn a_flush_reads_the_mesh_texture_and_sampler_no_frame_asked_for() {
    let _turn = fixture_turn();
    let mut host = booted_fixture_host();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&seen);
    host.set_gpu_flush(Box::new(move |flush| {
        log.borrow_mut().push(read(flush)?);
        Ok(())
    }))
    .unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    host.run_slice(&root.join("csharp/PortableFixture/compute.fixture"))
        .unwrap();
    assert!(!seen.borrow().is_empty(), "the fixture triggers a flush");
    for flush in seen.borrow().iter() {
        assert_eq!(
            *flush,
            (2, 4, 4, 10, true),
            "texture 2 wide with anisotropy 4, mesh of 4 vertices and 10 indices, and a read at \
             the generation just seen is empty"
        );
    }
}

const RECOVERY_GROUPS: [u32; 6] = [11, 13, 17, 19, 23, 29];
const CPU_SEED: [u8; 4] = [0x12, 0x34, 0x56, 0x78];
const RECOVERY_REPLIES: [[[u8; 4]; 2]; 2] = [
    [[0x91, 0x82, 0x73, 0x64], [0x5a, 0x4b, 0x3c, 0x2d]],
    [[0xb1, 0xc2, 0xd3, 0xe4], [0x6a, 0x7b, 0x8c, 0x9d]],
];

#[test]
fn managed_get_data_recovers_from_failed_flushes_in_each_world() {
    let _turn = fixture_turn();
    let mut host = booted_fixture_host();
    let visits = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&visits);
    let mut replies = RECOVERY_REPLIES.into_iter().flatten();
    host.set_gpu_flush(Box::new(move |flush| {
        let mut visits = recorded.borrow_mut();
        let step = visits.len();
        let snapshot = flush.snapshot().map_err(|error| error.to_string())?;
        visits.push((flush.world(), snapshot.work.to_vec()));
        match step {
            0 | 1 | 4 => return Err("portable flush cause A".into()),
            2 => return Err("portable flush cause B".into()),
            3 | 5 => {}
            _ => return Err("unexpected recovery flush".into()),
        }
        let [OffscreenWork::Dispatch { bindings, .. }] = snapshot.work.as_slice() else {
            return Err("expected one recovery dispatch".into());
        };
        let [(_, id)] = bindings.buffers.as_slice() else {
            return Err("expected one recovery buffer binding".into());
        };
        let bytes = replies.next().ok_or("no recovery reply left")?.to_vec();
        let outcome = FlushOutcome {
            writes: vec![BufferWrite { id: *id, bytes }],
            ..FlushOutcome::default()
        };
        outcome.apply(flush)
    }))
    .expect("install the handler for both worlds");

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixture = root.join("csharp/PortableFixture/flush-recovery.fixture");
    let mut previous = None;
    for (index, replies) in RECOVERY_REPLIES.into_iter().enumerate() {
        let label = format!("world {}", index + 1);
        host.run_slice(&fixture)
            .unwrap_or_else(|error| panic!("{label}: load fixture: {error}"));
        let world = host
            .world_handle()
            .unwrap_or_else(|| panic!("{label}: missing world handle"));
        assert_ne!(Some(world), previous, "{label}: fresh world handle");
        previous = Some(world);
        assert_recovery_work(&label, world, &visits.take());
        let pending = worldrunner_disunity_ffi::with_native_world(world, |world| {
            world.offscreen_work().to_vec()
        })
        .unwrap_or_else(|error| panic!("{label}: inspect pending work: {error:?}"));
        assert!(pending.is_empty(), "{label}: undrained work: {pending:?}");
        assert_managed_readback(&host, &label, replies);
        host.unload_slice()
            .unwrap_or_else(|error| panic!("{label}: unload fixture: {error}"));
    }
}

fn assert_recovery_work(label: &str, world: u64, visits: &[(u64, Vec<OffscreenWork>)]) {
    assert_eq!(visits.len(), RECOVERY_GROUPS.len(), "{label}: flush count");
    let [
        OffscreenWork::Dispatch {
            shader, bindings, ..
        },
    ] = visits[0].1.as_slice()
    else {
        panic!("{label}: expected one initial dispatch: {:?}", visits[0].1);
    };
    let [(_, buffer)] = bindings.buffers.as_slice() else {
        panic!("{label}: expected one initial buffer binding: {bindings:?}");
    };
    for ((seen_world, work), x) in visits.iter().zip(RECOVERY_GROUPS) {
        assert_eq!(*seen_world, world, "{label}: dispatch {x} world handle");
        assert_eq!(
            work.as_slice(),
            [OffscreenWork::Dispatch {
                shader: *shader,
                kernel: 0,
                groups: [x, 2, 1],
                bindings: ComputeBindings {
                    buffers: vec![("_Output".into(), *buffer)],
                    ..ComputeBindings::default()
                },
            }],
            "{label}: dispatch {x} must take only the newly queued work"
        );
    }
}

fn assert_managed_readback(host: &DisunityHost, label: &str, [first, second]: [[u8; 4]; 2]) {
    let mut reports: Vec<_> = host
        .export_objects()
        .unwrap_or_else(|error| panic!("{label}: export managed observations: {error}"))
        .into_iter()
        .filter(|object| object.z >= 100.)
        .collect();
    reports.sort_by(|a, b| a.z.total_cmp(&b.z));
    assert_eq!(reports.len(), 8, "{label}: managed observation count");
    let expected = [CPU_SEED, CPU_SEED, CPU_SEED, first, first, second];
    for (index, ((report, bytes), tag)) in reports.iter().zip(expected).zip(100_u16..).enumerate() {
        let [a, b, c, d] = bytes;
        assert_eq!(
            [report.x, report.y, report.z].map(f32::to_bits),
            [
                f32::from(u16::from_le_bytes([a, b])),
                f32::from(u16::from_le_bytes([c, d])),
                f32::from(tag),
            ]
            .map(f32::to_bits),
            "{label}: ComputeBuffer.GetData after dispatch {}",
            RECOVERY_GROUPS[index],
        );
    }
    assert_eq!(
        [reports[6].x, reports[6].y, reports[6].z].map(f32::to_bits),
        [1., 1., 106.].map(f32::to_bits),
        "{label}: Application.logMessageReceived warning counts for causes A and B"
    );
    assert_eq!(
        [reports[7].x, reports[7].z].map(f32::to_bits),
        [2., 107.].map(f32::to_bits),
        "{label}: total flush warning count"
    );
}
