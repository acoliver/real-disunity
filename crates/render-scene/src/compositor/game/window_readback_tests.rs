//! The clamp rule, the padding of rows, the slots of a ring and what a window readback refuses,
//! on a device that records nothing.
use super::{
    AsyncReadback, GameWindowDeclaration, GameWindowRequest, MAX_WINDOW_SLOTS, SlotState,
    WindowReadbackError, clamp_origin, padded_row, unpad_rows,
};
use crate::compositor::game::resources::SharedTextures;
use crate::compositor::game::{
    GameLevel, GameResourceError, GameResources, GameTargets, TargetDeclaration, TargetExtent,
    TargetStore,
};
use std::sync::Arc;
use std::time::Duration;
use worldrunner_render_gpu::submission::SubmissionAuthority;

fn device() -> (wgpu::Device, wgpu::Queue) {
    wgpu::Device::noop(&wgpu::DeviceDescriptor::default())
}

fn store(device: &wgpu::Device, queue: &wgpu::Queue) -> GameResources {
    GameResources::new(
        device,
        &SubmissionAuthority::new(queue.clone()),
        SharedTextures::default(),
    )
}

/// An 18 x 12 id image, of which a mip chain of two and two layers are declared, an `R32Float`
/// image, and targets a window cannot be read from.
fn targets(device: &wgpu::Device) -> GameTargets {
    let copy = wgpu::TextureUsages::COPY_SRC;
    let declarations = [
        TargetDeclaration::new(
            "probe.ids",
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Fixed([18, 12]),
        )
        .layers(2)
        .mips(2)
        .with_usage(copy),
        TargetDeclaration::new(
            "probe.depth",
            wgpu::TextureFormat::R32Float,
            TargetExtent::Fixed([18, 12]),
        )
        .with_usage(copy),
        TargetDeclaration::new(
            "probe.colour",
            wgpu::TextureFormat::Rgba16Float,
            TargetExtent::Fixed([18, 12]),
        )
        .with_usage(copy),
        TargetDeclaration::new(
            "probe.plain",
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Fixed([18, 12]),
        ),
    ];
    GameTargets::new(Arc::new(TargetStore::build(
        device,
        None,
        &declarations,
        [18, 12],
    )))
}

fn declaration(target: &'static str, extent: [u32; 2], slots: u32) -> GameWindowDeclaration {
    GameWindowDeclaration {
        target,
        max_extent: extent,
        slots,
    }
}

fn request(frame: u64, origin: [i32; 2], extent: [u32; 2]) -> GameWindowRequest {
    GameWindowRequest {
        frame,
        level: GameLevel::default(),
        origin,
        extent,
    }
}

/// The error a refused call names.
fn refused<T: std::fmt::Debug>(result: Result<T, GameResourceError>) -> WindowReadbackError {
    match result {
        Err(GameResourceError::Window { error, .. }) => error,
        other => panic!("expected a refused window readback, got {other:?}"),
    }
}

#[test]
fn a_window_origin_is_clamped_so_the_window_stays_inside_the_level() {
    let level = [18, 12];
    let extent = [9, 9];
    for (origin, expected) in [
        ([4, 1], [4, 1]),
        ([0, 0], [0, 0]),
        ([-4, -4], [0, 0]),
        ([-1000, 2], [0, 2]),
        ([9, 3], [9, 3]),
        ([10, 4], [9, 3]),
        ([17, 11], [9, 3]),
        ([i32::MAX, i32::MIN], [9, 0]),
    ] {
        assert_eq!(clamp_origin(origin, extent, level), expected, "{origin:?}");
    }
    assert_eq!(
        clamp_origin([5, 5], [18, 12], level),
        [0, 0],
        "a full window"
    );
}

#[test]
fn an_odd_window_centred_on_a_texel_clamps_the_centre_into_the_level() {
    let level = GameLevel::default();
    let at = |centre| {
        let request = GameWindowRequest::centered(0, level, centre, [9, 9]);
        let origin = clamp_origin(request.origin, request.extent, [18, 12]);
        [origin[0] + 4, origin[1] + 4]
    };
    assert_eq!(at([8, 6]), [8, 6], "inside: the centre stays");
    assert_eq!(
        at([0, 0]),
        [4, 4],
        "the corner: the centre moves in by half the window"
    );
    assert_eq!(at([17, 11]), [13, 7], "the far corner");
    assert_eq!(at([-30, 40]), [4, 7]);
}

#[test]
fn a_centred_even_window_has_half_its_texels_before_the_centre() {
    let request = GameWindowRequest::centered(3, GameLevel::default(), [10, 10], [4, 2]);
    assert_eq!(request.origin, [8, 9]);
    assert_eq!(request.frame, 3);
}

#[test]
fn rows_pad_to_the_copy_alignment() {
    assert_eq!(padded_row(9, 4), 256);
    assert_eq!(padded_row(64, 4), 256);
    assert_eq!(padded_row(65, 4), 512);
    assert_eq!(padded_row(3, 1), 256);
}

#[test]
fn padded_rows_are_unpadded_in_place() {
    let (row, padded, rows) = (36, 256, 9);
    let mut staged = vec![0xEE; padded * rows];
    let mut expected = Vec::new();
    for y in 0..rows {
        for x in 0..row {
            let byte = u8::try_from(y * 16 + x % 16).unwrap();
            staged[y * padded + x] = byte;
            expected.push(byte);
        }
    }
    unpad_rows(&mut staged, row, padded, rows);
    assert_eq!(staged, expected);
    let mut one = vec![7, 8, 9, 0xEE, 0xEE];
    unpad_rows(&mut one, 3, 5, 1);
    assert_eq!(one, [7, 8, 9], "a single row only loses its padding");
}

#[test]
fn a_ring_declares_every_staging_once_against_the_census() {
    let (device, queue) = device();
    let resources = store(&device, &queue);
    resources
        .authority
        .census()
        .set_capacity(3 * 512 * 1024 + 3 * 256 * 9 - 1);
    let targets = targets(&device);
    let before = resources
        .authority
        .census()
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::Staging);
    resources
        .declare_window_readback(&targets, &declaration("probe.ids", [9, 9], 3))
        .unwrap();
    let staging = 3 * 256 * 9;
    assert_eq!(
        resources
            .authority
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Staging)
            - before,
        staging
    );
    let too_many = declaration("probe.depth", [128, 1024], 3);
    let refused = resources
        .declare_window_readback(&targets, &too_many)
        .unwrap_err();
    assert!(
        matches!(&refused, GameResourceError::Memory(refusal)
            if refusal.owner == "probe.depth" && refusal.bytes == 3 * 512 * 1024),
        "{refused}"
    );
    assert_eq!(
        resources
            .authority
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::Staging)
            - before,
        staging,
        "a refused ring holds nothing"
    );
}

#[test]
fn a_ring_that_cannot_be_declared_is_refused_by_name() {
    let (device, queue) = device();
    let resources = store(&device, &queue);
    let targets = targets(&device);
    let declare = |target, extent, slots| {
        resources.declare_window_readback(&targets, &declaration(target, extent, slots))
    };
    assert_eq!(
        refused(declare("probe.none", [9, 9], 2)),
        WindowReadbackError::UndeclaredTarget {
            target: "probe.none"
        }
    );
    let error = refused(declare("probe.colour", [9, 9], 2));
    assert_eq!(
        error,
        WindowReadbackError::UnsupportedFormat {
            target: "probe.colour",
            format: wgpu::TextureFormat::Rgba16Float
        }
    );
    assert!(error.to_string().contains("Rgba16Float"), "{error}");
    assert_eq!(
        refused(declare("probe.plain", [9, 9], 2)),
        WindowReadbackError::NotCopySource {
            target: "probe.plain"
        }
    );
    assert_eq!(
        refused(declare("probe.ids", [0, 9], 2)),
        WindowReadbackError::ZeroWindow { extent: [0, 9] }
    );
    for slots in [0, MAX_WINDOW_SLOTS + 1] {
        assert_eq!(
            refused(declare("probe.ids", [9, 9], slots)),
            WindowReadbackError::Slots { slots }
        );
    }
    assert!(matches!(
        refused(declare("probe.depth", [1 << 14, 1 << 14], 1)),
        WindowReadbackError::BufferLimit { .. }
    ));
}

#[test]
fn a_window_that_cannot_be_asked_is_refused_by_name() {
    let (device, queue) = device();
    let resources = store(&device, &queue);
    let targets = targets(&device);
    let ring = resources
        .declare_window_readback(&targets, &declaration("probe.ids", [9, 9], 2))
        .unwrap();
    let ask = |request| resources.request_window(ring, &targets, &request);
    assert_eq!(
        refused(ask(request(0, [0, 0], [0, 4]))),
        WindowReadbackError::ZeroWindow { extent: [0, 4] }
    );
    assert_eq!(
        refused(ask(request(0, [0, 0], [10, 4]))),
        WindowReadbackError::LargerThanRing {
            extent: [10, 4],
            max: [9, 9]
        }
    );
    let level = |layer, mip| GameRequestAt { layer, mip };
    assert!(matches!(
        refused(ask(level(2, 0).at(request(0, [0, 0], [3, 3])))),
        WindowReadbackError::LevelOutside { layers: 2, .. }
    ));
    assert!(matches!(
        refused(ask(level(0, 2).at(request(0, [0, 0], [3, 3])))),
        WindowReadbackError::LevelOutside { mips: 2, .. }
    ));
    assert_eq!(
        refused(ask(level(0, 1).at(request(0, [0, 0], [9, 7])))),
        WindowReadbackError::LargerThanLevel {
            extent: [9, 7],
            level: [9, 6]
        },
        "mip 1 of the 18 x 12 target is 9 x 6"
    );
    let other = store(&device, &queue);
    assert_eq!(
        other
            .request_window(ring, &targets, &request(0, [0, 0], [3, 3]))
            .unwrap_err(),
        GameResourceError::Foreign("game window readback")
    );
    assert_eq!(
        other.take_window_read_back(ring).unwrap_err(),
        GameResourceError::Foreign("game window readback")
    );
    let missing = GameTargets::new(Arc::new(TargetStore::build(&device, None, &[], [18, 12])));
    assert_eq!(
        refused(resources.request_window(ring, &missing, &request(0, [0, 0], [3, 3]))),
        WindowReadbackError::UndeclaredTarget {
            target: "probe.ids"
        }
    );
    assert_eq!(
        resources.take_window_read_back(ring),
        Ok(None),
        "no refused request is in flight"
    );
}

/// A level to put a request at.
struct GameRequestAt {
    layer: u32,
    mip: u32,
}

impl GameRequestAt {
    fn at(self, request: GameWindowRequest) -> GameWindowRequest {
        GameWindowRequest {
            level: GameLevel {
                layer: self.layer,
                mip: self.mip,
            },
            ..request
        }
    }
}

/// Makes the copy of slot `slot` of the first ring look completed with `texels` staged in rows
/// padded to 256 bytes, as a frame that was submitted and polled leaves it.
fn complete(
    (device, queue): (&wgpu::Device, &wgpu::Queue),
    resources: &GameResources,
    slot: usize,
    texels: &[u8],
    row: usize,
) {
    let mut store = resources.store.write();
    let slot = &mut store.work.windows[0].slots[slot];
    let SlotState::Queued(request) = std::mem::replace(&mut slot.state, SlotState::Taken) else {
        panic!("the slot holds a queued window");
    };
    let padded: Vec<u8> = texels
        .chunks(row)
        .flat_map(|line| {
            line.iter()
                .copied()
                .chain(std::iter::repeat_n(0xEE, 256 - row))
        })
        .collect();
    queue.write_buffer(&slot.buffer, 0, &padded);
    queue.submit([]);
    let mapping = AsyncReadback::begin(&slot.buffer, None).unwrap();
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        })
        .unwrap();
    slot.state = SlotState::Mapping { request, mapping };
}

#[test]
fn slots_are_reused_and_answers_come_in_the_order_asked_with_their_frame() {
    let (device, queue) = device();
    let resources = store(&device, &queue);
    let targets = targets(&device);
    let ring = resources
        .declare_window_readback(&targets, &declaration("probe.ids", [4, 2], 2))
        .unwrap();
    let held = resources.runtime().live_bytes();
    let buffers = |resources: &GameResources| -> Vec<wgpu::Buffer> {
        let store = resources.store.read();
        store.work.windows[0]
            .slots
            .iter()
            .map(|slot| (*slot.buffer).clone())
            .collect()
    };
    let created = buffers(&resources);
    let texels = |seed: u8| -> Vec<u8> { (0..32).map(|byte| seed + byte).collect() };
    for round in 0..3_u64 {
        let first = 10 * round;
        resources
            .request_window(ring, &targets, &request(first, [2, 3], [4, 2]))
            .unwrap();
        resources
            .request_window(ring, &targets, &request(first + 1, [-5, 20], [4, 2]))
            .unwrap();
        assert_eq!(
            refused(resources.request_window(ring, &targets, &request(first + 2, [0, 0], [4, 2]))),
            WindowReadbackError::RingFull { slots: 2 },
            "both slots are in flight"
        );
        assert_eq!(resources.take_window_read_back(ring), Ok(None));
        let device_queue = (&device, &queue);
        complete(device_queue, &resources, 1, &texels(100), 16);
        assert_eq!(
            resources.take_window_read_back(ring),
            Ok(None),
            "the second answer waits for the first"
        );
        complete(device_queue, &resources, 0, &texels(1), 16);
        let one = resources.take_window_read_back(ring).unwrap().unwrap();
        assert_eq!((one.frame, one.origin, one.extent), (first, [2, 3], [4, 2]));
        assert_eq!(one.bytes, texels(1), "rows without their padding");
        assert_eq!(one.format, wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(one.texel(1, 1), &texels(1)[20..24]);
        let two = resources.take_window_read_back(ring).unwrap().unwrap();
        assert_eq!(
            (two.frame, two.origin),
            (first + 1, [0, 10]),
            "clamped into the 18 x 12 level"
        );
        assert_eq!(two.bytes, texels(100));
        assert_eq!(resources.take_window_read_back(ring), Ok(None));
    }
    assert_eq!(buffers(&resources), created, "the same staging every round");
    assert_eq!(
        resources.runtime().live_bytes(),
        held,
        "nothing was admitted after the declaration"
    );
}
