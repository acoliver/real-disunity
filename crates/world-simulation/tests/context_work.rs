//! The work a scriptable render context records: culling results, validation, call order and the
//! bytes that carry it.
use worldrunner_world_simulation::graphics::snapshot_wire::{
    WIRE_VERSION, WireError, decode, decode_work, encode, encode_work,
};
use worldrunner_world_simulation::graphics::{
    GraphicsError, GraphicsSnapshot, MAX_CULL_PLANES, OffscreenWork, RenderTextureId, TargetRef,
    WorldRenderTexture, WorldSampler,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, ObjectDesc, World, WorldError, WorldSettings,
};

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

fn camera(world: &mut World) -> ComponentHandle {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap()
}

fn texture(world: &mut World) -> RenderTextureId {
    world
        .create_render_texture(WorldRenderTexture {
            width: 64,
            height: 32,
            format: 8,
            depth_bits: 24,
            depth_stencil_format: 0,
            mip_count: 1,
            srgb: false,
            dimension: 2,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap()
}

fn matrix(seed: f32) -> [f32; 16] {
    std::array::from_fn(|index| seed + 0.25 * f32::from(u8::try_from(index).unwrap()))
}

fn setup(camera: ComponentHandle, target: TargetRef) -> OffscreenWork {
    OffscreenWork::SetupCamera {
        camera,
        view: matrix(-1.0),
        projection: matrix(0.5),
        target,
        buffers: None,
        bind_targets: true,
    }
}

fn graphics_error(result: Result<(), WorldError>) -> GraphicsError {
    match result {
        Err(WorldError::Graphics(error)) => error,
        other => panic!("expected a graphics error, got {other:?}"),
    }
}

fn planes(count: usize) -> Vec<[f32; 4]> {
    (0..count)
        .map(|index| {
            let step = f32::from(u8::try_from(index).unwrap());
            [step, -1.0, 0.25 * step, 1.0e-3 - step]
        })
        .collect()
}

fn cull(id: u64, camera: ComponentHandle, planes: Vec<[f32; 4]>) -> OffscreenWork {
    OffscreenWork::Cull {
        id,
        camera,
        culling_mask: 0x8000_0101,
        planes,
        options: 5,
    }
}

/// One record of each context kind for a world that holds a camera and a render texture.
fn every_context_record(camera: ComponentHandle, id: RenderTextureId) -> Vec<OffscreenWork> {
    vec![
        setup(camera, TargetRef::CameraTarget),
        setup(camera, TargetRef::Render(id)),
        cull(1, camera, planes(6)),
        cull(2, camera, Vec::new()),
        OffscreenWork::SetViewport {
            rect: [-1.5, 2.0, 640.0, 0.25],
        },
        OffscreenWork::EnableScissor {
            rect: [4.0, 4.0, 56.0, 56.0],
        },
        OffscreenWork::DisableScissor,
        OffscreenWork::SetDepthBias {
            bias: 1.0,
            slope_bias: 2.5,
        },
    ]
}

#[test]
fn a_culling_result_is_recorded_and_taken_in_call_order() {
    let mut world = world();
    let camera = camera(&mut world);
    let id = texture(&mut world);
    let records = every_context_record(camera, id);
    for record in records.clone() {
        world.record_offscreen(record).unwrap();
    }
    assert_eq!(world.offscreen_work(), records.as_slice());
    assert_eq!(world.take_offscreen().0, records);
    assert!(world.take_offscreen().0.is_empty());
}

#[test]
fn a_culling_result_needs_a_live_camera() {
    let mut world = world();
    let live = camera(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let not_camera = world
        .add_component(object, ComponentDesc::AudioListener { enabled: true })
        .unwrap();
    assert_eq!(
        graphics_error(world.record_offscreen(cull(1, not_camera, planes(6)))),
        GraphicsError::NotCamera
    );
    world.remove_component(live).unwrap();
    let stale = world.record_offscreen(cull(2, live, planes(6)));
    assert!(matches!(stale, Err(WorldError::StaleComponent(_))));
    assert!(world.offscreen_work().is_empty());
}

#[test]
fn a_culling_result_holds_at_most_ten_finite_planes() {
    let mut world = world();
    let camera = camera(&mut world);
    assert_eq!(MAX_CULL_PLANES, 10);
    world
        .record_offscreen(cull(1, camera, planes(MAX_CULL_PLANES)))
        .unwrap();
    assert_eq!(
        graphics_error(world.record_offscreen(cull(2, camera, planes(MAX_CULL_PLANES + 1)))),
        GraphicsError::InvalidOffscreen
    );
    let mut bad = planes(2);
    bad[1][2] = f32::NAN;
    assert_eq!(
        graphics_error(world.record_offscreen(cull(3, camera, bad))),
        GraphicsError::NotFinite
    );
    let mut infinite = planes(1);
    infinite[0][3] = f32::INFINITY;
    assert_eq!(
        graphics_error(world.record_offscreen(cull(4, camera, infinite))),
        GraphicsError::NotFinite
    );
    assert_eq!(world.offscreen_work().len(), 1);
}

#[test]
fn a_handle_is_nonzero_and_issued_once_a_frame() {
    let mut world = world();
    let camera = camera(&mut world);
    assert_eq!(
        graphics_error(world.record_offscreen(cull(0, camera, planes(6)))),
        GraphicsError::InvalidOffscreen
    );
    world.record_offscreen(cull(7, camera, planes(6))).unwrap();
    assert_eq!(
        graphics_error(world.record_offscreen(cull(7, camera, planes(6)))),
        GraphicsError::InvalidOffscreen
    );
    world.take_offscreen();
    world
        .record_offscreen(cull(7, camera, planes(6)))
        .expect("a taken frame forgets its handles");
}

fn snapshot_of(records: &[OffscreenWork], world: &mut World) -> GraphicsSnapshot {
    for record in records {
        world.record_offscreen(record.clone()).unwrap();
    }
    GraphicsSnapshot::take(world).unwrap()
}

#[test]
fn the_wire_version_is_thirty_one_and_every_context_record_round_trips() {
    assert_eq!(WIRE_VERSION, 31);
    let mut world = world();
    let camera = camera(&mut world);
    let id = texture(&mut world);
    let records = every_context_record(camera, id);
    let snapshot = snapshot_of(&records, &mut world);
    assert_eq!(snapshot.work, records);
    let back = decode(&encode(&snapshot).unwrap()).unwrap();
    assert_eq!(back, snapshot);
}

#[test]
fn a_culling_result_keeps_the_bits_of_its_planes() {
    let mut world = world();
    let camera = camera(&mut world);
    let odd = vec![[-0.0, 1.0e-38, 0.1, 123_456.79]];
    let record = cull(u64::MAX, camera, odd.clone());
    let bytes = encode_work(&record).unwrap();
    let OffscreenWork::Cull {
        id,
        planes,
        culling_mask,
        options,
        ..
    } = decode_work(&bytes).unwrap()
    else {
        panic!("expected a culling result");
    };
    assert_eq!((id, culling_mask, options), (u64::MAX, 0x8000_0101, 5));
    assert_eq!(planes[0].map(f32::to_bits), odd[0].map(f32::to_bits));
}

#[test]
fn one_context_record_round_trips_without_a_snapshot_around_it() {
    let mut world = world();
    let camera = camera(&mut world);
    let id = texture(&mut world);
    for record in every_context_record(camera, id) {
        let bytes = encode_work(&record).unwrap();
        assert_eq!(decode_work(&bytes).unwrap(), record);
        assert_eq!(
            decode_work(&bytes[..bytes.len() - 1]),
            Err(WireError::Truncated)
        );
        let mut longer = bytes;
        longer.push(0);
        assert_eq!(decode_work(&longer), Err(WireError::TrailingBytes));
    }
}

#[test]
fn a_plane_count_over_the_limit_is_refused_when_decoding() {
    let mut world = world();
    let camera = camera(&mut world);
    let bytes = encode_work(&cull(1, camera, planes(1))).unwrap();
    // The count of planes is the u32 that precedes the plane floats and the options.
    let count_at = bytes.len() - 4 - 16 - 4;
    let mut huge = bytes;
    huge[count_at..count_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode_work(&huge), Err(WireError::TooLong));
}

#[test]
fn context_records_share_the_frame_with_other_work() {
    let mut world = world();
    let camera = camera(&mut world);
    world
        .record_offscreen(OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::CameraTarget],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        })
        .unwrap();
    world.record_offscreen(cull(1, camera, planes(6))).unwrap();
    world
        .record_offscreen(OffscreenWork::ReleaseTemporary { name_id: 3 })
        .unwrap();
    let work = world.take_offscreen().0;
    assert!(matches!(work[0], OffscreenWork::SetRenderTarget { .. }));
    assert!(matches!(work[1], OffscreenWork::Cull { id: 1, .. }));
    assert!(matches!(work[2], OffscreenWork::ReleaseTemporary { .. }));
}

#[test]
fn camera_setup_needs_a_live_camera_finite_matrices_and_a_live_target() {
    let mut world = world();
    let camera = camera(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let listener = world
        .add_component(object, ComponentDesc::AudioListener { enabled: true })
        .unwrap();
    assert_eq!(
        graphics_error(world.record_offscreen(setup(listener, TargetRef::CameraTarget))),
        GraphicsError::NotCamera
    );
    let mut bad_view = setup(camera, TargetRef::None);
    let OffscreenWork::SetupCamera { view, .. } = &mut bad_view else {
        unreachable!()
    };
    view[5] = f32::NAN;
    assert_eq!(
        graphics_error(world.record_offscreen(bad_view)),
        GraphicsError::NotFinite
    );
    let mut bad_projection = setup(camera, TargetRef::None);
    let OffscreenWork::SetupCamera { projection, .. } = &mut bad_projection else {
        unreachable!()
    };
    projection[15] = f32::INFINITY;
    assert_eq!(
        graphics_error(world.record_offscreen(bad_projection)),
        GraphicsError::NotFinite
    );
    let dead = texture(&mut world);
    world.destroy_render_texture(dead).unwrap();
    let stale = world.record_offscreen(setup(camera, TargetRef::Render(dead)));
    assert!(matches!(
        stale,
        Err(WorldError::Graphics(GraphicsError::StaleRenderTexture))
    ));
    world
        .record_offscreen(setup(camera, TargetRef::Temporary(-3)))
        .unwrap();
    assert_eq!(world.offscreen_work().len(), 1);
}

#[test]
fn camera_setup_keeps_the_bits_of_its_matrices() {
    let mut world = world();
    let camera = camera(&mut world);
    let mut next = 0x3f80_0001_u32;
    let odd: [f32; 16] = std::array::from_fn(|_| {
        next += 1;
        f32::from_bits(next)
    });
    let record = OffscreenWork::SetupCamera {
        camera,
        view: odd,
        projection: odd.map(|v| -v),
        target: TargetRef::CameraTarget,
        buffers: None,
        bind_targets: true,
    };
    let back = decode_work(&encode_work(&record).unwrap()).unwrap();
    let OffscreenWork::SetupCamera {
        view, projection, ..
    } = back
    else {
        panic!("expected a camera setup");
    };
    assert_eq!(view.map(f32::to_bits), odd.map(f32::to_bits));
    assert_eq!(projection.map(|v| (-v).to_bits()), odd.map(f32::to_bits));
}
