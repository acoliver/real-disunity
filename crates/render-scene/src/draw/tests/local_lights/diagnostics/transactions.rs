use super::super::super::decals;
use super::*;
use crate::draw::LocalLightDiagnosticsError as Error;
use worldrunner_render_gpu::submission::{RecordingRenderPass, SubmissionAuthority};

#[test]
fn gpu_local_light_diagnostics_reject_binding_index_outside_device_limit() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (device, queue) =
        pollster::block_on(context.adapter().request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::TEXTURE_COMPRESSION_BC,
            required_limits: wgpu::Limits {
                max_bindings_per_bind_group: 11,
                ..wgpu::Limits::default()
            },
            ..Default::default()
        }))
        .unwrap();
    let authority = SubmissionAuthority::new(queue);
    let pipelines = ScenePipelines::new(
        &device,
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let scene = floor(SceneAlphaMode::Opaque, light_set(lamps()));
    let mut gpu = upload_scene(&device, &authority, &scene, &pipelines).unwrap();
    let mut encoder = authority.begin(&device).unwrap();
    let before = crate::draw::local_light_diagnostics::resource_counts();
    assert!(matches!(
        gpu.begin_local_light_diagnostics(&device, context.adapter(), &mut encoder, 7),
        Err(Error::Unsupported)
    ));
    assert_eq!(
        crate::draw::local_light_diagnostics::resource_counts(),
        before
    );
    encoder.finish().submit().unwrap().index().unwrap();
}

#[test]
fn gpu_local_light_capture_is_bound_to_the_recording_transaction() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let scene = floor(SceneAlphaMode::Opaque, light_set(lamps()));
    let frame = FrameUniform::new(&view(), scene.effects()).unwrap();
    let mut fixture = Fixture::new(&context, &scene, 1);
    let stock = fixture.draw(&frame, None).0;
    let mut other = Fixture::new(&context, &scene, 1);
    let mut encoder = context.submission().begin(device).unwrap();
    let mut token = fixture
        .gpu
        .begin_local_light_diagnostics(device, context.adapter(), &mut encoder, 7)
        .unwrap();
    assert!(
        other
            .gpu
            .finish_local_light_diagnostics(device, &mut encoder, &mut token)
            .is_err()
    );
    let mut foreign = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(
        fixture
            .gpu
            .finish_local_light_diagnostics(device, &mut foreign, &mut token)
            .is_err()
    );
    fixture
        .gpu
        .cancel_local_light_diagnostics(&encoder, &mut token)
        .unwrap();
    assert!(
        fixture
            .gpu
            .finish_local_light_diagnostics(device, &mut encoder, &mut token)
            .is_err()
    );
    assert_stock_recording(&mut fixture, &frame, encoder, &stock);

    let mut encoder = context.submission().begin(device).unwrap();
    let token = fixture
        .gpu
        .begin_local_light_diagnostics(device, context.adapter(), &mut encoder, 8)
        .unwrap();
    drop(token);
    assert_stock_recording(&mut fixture, &frame, encoder, &stock);

    let mut encoder = context.submission().begin(device).unwrap();
    let mut stale = fixture
        .gpu
        .begin_local_light_diagnostics(device, context.adapter(), &mut encoder, 9)
        .unwrap();
    fixture.encode(&mut encoder, &frame);
    drop(encoder);
    let mut encoder = context.submission().begin(device).unwrap();
    assert!(
        fixture
            .gpu
            .finish_local_light_diagnostics(device, &mut encoder, &mut stale)
            .is_err()
    );
    assert_stock_recording(&mut fixture, &frame, encoder, &stock);

    let mut encoder = context.submission().begin(device).unwrap();
    let mut token = fixture
        .gpu
        .begin_local_light_diagnostics(device, context.adapter(), &mut encoder, 10)
        .unwrap();
    fixture.encode(&mut encoder, &frame);
    let mut pending = fixture
        .gpu
        .finish_local_light_diagnostics(device, &mut encoder, &mut token)
        .unwrap();
    assert!(pending.try_read(None).unwrap().is_none());
    drop(encoder.finish());
    assert!(matches!(pending.try_read(None), Err(Error::Discarded)));
    assert!(pending.try_read(None).unwrap().is_none());
    let encoder = context.submission().begin(device).unwrap();
    assert_stock_recording(&mut fixture, &frame, encoder, &stock);
}

fn assert_stock_recording(
    fixture: &mut Fixture<'_>,
    frame: &FrameUniform,
    mut encoder: worldrunner_render_gpu::submission::RecordingFrame,
    stock: &[u8],
) {
    let before = crate::draw::local_light_diagnostics::resource_counts();
    fixture.encode(&mut encoder, frame);
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(fixture.pixels(), stock);
    assert_eq!(
        crate::draw::local_light_diagnostics::resource_counts(),
        before
    );
}

#[test]
fn gpu_local_light_histogram_saturates_instead_of_wrapping() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let scene = floor(SceneAlphaMode::Opaque, light_set([]));
    let mut fixture = Fixture::new(&context, &scene, 1);
    let mut encoder = context.submission().begin(device).unwrap();
    let mut token = fixture
        .gpu
        .begin_local_light_diagnostics(device, context.adapter(), &mut encoder, 7)
        .unwrap();
    token.seed_bin(device, &mut encoder, u32::MAX - 1);
    fixture.encode(
        &mut encoder,
        &FrameUniform::new(&view(), scene.effects()).unwrap(),
    );
    let mut pending = fixture
        .gpu
        .finish_local_light_diagnostics(device, &mut encoder, &mut token)
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    fixture.pixels();
    let report = pending.try_read(None).unwrap().unwrap();
    assert_eq!(report.candidates.bins[0], u32::MAX);
    assert_eq!(report.survivors.bins[0], EDGE * EDGE);
    assert!(report.candidates.saturated);
    assert!(!report.survivors.saturated);
    assert!(report.candidates.summary().is_none());
}

#[test]
fn gpu_local_light_diagnostics_keep_pending_slots_independent() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = floor(SceneAlphaMode::Opaque, light_set(lamps()));
    let frame = FrameUniform::new(&view(), scene.effects()).unwrap();
    let mut fixture = Fixture::new(&context, &scene, 1);
    let mut stock = Fixture::new(&context, &scene, 1);
    let mut pending = Vec::new();
    for (slot, lights) in [(0, light_set(lamps())), (1, light_set([]))] {
        fixture.gpu.select_frame_slot(slot);
        fixture.target.renderer.select_frame_slot(slot);
        stock.gpu.select_frame_slot(slot);
        stock.target.renderer.select_frame_slot(slot);
        fixture.gpu.set_local_lights(&lights);
        stock.gpu.set_local_lights(&lights);
        pending.push(fixture.submit(&frame, Some(slot as u64)).unwrap());
        assert_eq!(fixture.pixels(), stock.draw(&frame, None).0);
    }
    let mut pending = pending.into_iter().rev();
    let second = pending.next().unwrap().try_read(None).unwrap().unwrap();
    let first = pending.next().unwrap().try_read(None).unwrap().unwrap();
    assert_eq!((first.frame_id, first.cpu.active_records), (0, 4));
    assert_eq!((second.frame_id, second.cpu.active_records), (1, 0));
    assert!(first.candidates.summary().unwrap().max > 0);
    assert_eq!(second.candidates.bins[0], EDGE * EDGE);
}

#[test]
fn gpu_local_light_diagnostics_bind_the_committed_raw_decal_palette() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let authority = context.submission();
    let a = decals::decal();
    let b = worldrunner_render_plan::SceneDecal {
        material: MaterialHandle::from_raw(0),
        ..a
    };
    let scene = with_fixture_lights(&decals::source(false, false).with_decals(vec![a]).unwrap());
    let mut fixture = Fixture::new(&context, &scene, 1);
    let mut frame = FrameUniform::new(&view(), scene.effects()).unwrap();
    frame.unlit = true;
    let committed_a = fixture.draw(&frame, None).0;
    fixture.gpu.select_frame_slot(1);
    fixture.target.renderer.select_frame_slot(1);
    fixture.gpu.set_decal_placements(vec![(0, b)]).unwrap();
    fixture.gpu.set_local_lights(&light_set([]));
    let mut discarded = authority.begin(device).unwrap();
    fixture.encode(&mut discarded, &frame);
    drop(discarded);
    fixture.gpu.select_frame_slot(0);
    fixture.target.renderer.select_frame_slot(0);
    let (stock, _) = raw(&mut fixture, false);
    let (instrumented, report) = raw(&mut fixture, true);
    assert_eq!(stock, committed_a);
    assert_eq!(instrumented, stock);
    let report = report.unwrap();
    assert!(report.candidates.bins[0] > 0);
    assert_eq!(report.cpu.active_records, 4);
    assert_eq!(report.cpu.bytes_uploaded, 0);
    assert_ne!(
        stock,
        fixture.draw(&frame, None).0,
        "palette B must visibly differ"
    );
}

fn raw(fixture: &mut Fixture<'_>, enabled: bool) -> (Vec<u8>, Option<LocalLightDiagnostics>) {
    let device = fixture.context.device();
    let mut encoder = fixture.context.submission().begin(device).unwrap();
    let mut token = enabled.then(|| {
        fixture
            .gpu
            .begin_local_light_diagnostics(device, fixture.context.adapter(), &mut encoder, 7)
            .unwrap()
    });
    let targets = fixture.target.renderer.targets();
    let pass = RecordingRenderPass::begin(
        &mut encoder,
        &wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: targets.scene(),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: targets.depth(),
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    fixture.gpu.draw(pass, &fixture.pipelines).unwrap();
    let pending = token.as_mut().map(|token| {
        fixture
            .gpu
            .finish_local_light_diagnostics(device, &mut encoder, token)
            .unwrap()
    });
    encoder.finish().submit().unwrap().index().unwrap();
    let pixels = fixture.pixels();
    (
        pixels,
        pending.map(|mut p| p.try_read(None).unwrap().unwrap()),
    )
}
