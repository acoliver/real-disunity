//! A refused synchronous segment leaves the scene tables available to the next camera and drain.

use worldrunner_render_program::ids::{CameraId, TextureId};
use worldrunner_render_program::unity::offscreen::frame::Renderer;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, RenderTextureId};
use worldrunner_world_simulation::{ComponentDesc, World};

use super::{
    AdaptInputs, Adapted, FlushError, FrameWork, Gpu, OffscreenError, OffscreenFrame,
    OffscreenHost, Record, Report, Settling, ids, with_segment,
};
use crate::offscreen::tests::flush::{
    CLEAR, DRAWN, HEIGHT, camera_and_renderer, half_quad, host, record_render,
};
use crate::offscreen::tests::gpu::{Quad, SIDE, target, vector};
use crate::offscreen::tests::pixels::flush as flush_pixels;
use crate::offscreen::tests::support::{snapshot, world};

pub(super) fn adapt(host: &mut OffscreenHost, snapshot: &GraphicsSnapshot) -> Adapted {
    let adapted = host.adapter.adapt_frame(
        snapshot.into(),
        &Quad,
        &mut Gpu {
            state: &mut host.state,
            runtime: &mut host.runtime,
        },
        AdaptInputs {
            probe: false,
            buffers: &std::collections::BTreeMap::new(),
            settling: Settling::Wait,
            producer: None,
        },
    );
    assert!(
        adapted.report.failures.is_empty(),
        "{:?}",
        adapted.report.failures
    );
    adapted
}

fn table_addresses(frame: &OffscreenFrame, camera: CameraId) -> [*const (); 3] {
    let view = &frame.cameras[&camera];
    let renderer = &frame.renderers[view.renderers.first().expect("one camera renderer")];
    let material = &frame.materials[&renderer.materials[0]];
    [
        std::ptr::from_ref(renderer).cast(),
        std::ptr::from_ref(material).cast(),
        std::ptr::from_ref(view).cast(),
    ]
}

pub(super) fn camera_record(frame: &OffscreenFrame) -> (CameraId, TextureId) {
    frame
        .records
        .iter()
        .find_map(|record| match *record {
            Record::CameraRender { camera, target } => Some((camera, target)),
            _ => None,
        })
        .expect("the synthetic camera mapped to a camera render")
}

fn mismatched_copy(frame: &mut OffscreenFrame, source: TextureId, target: TextureId) -> Record {
    let mut spec = frame
        .render_textures
        .iter()
        .find(|spec| spec.id == source)
        .unwrap()
        .clone();
    spec.id = target;
    spec.size[0] *= 2;
    frame.render_textures.push(spec);
    Record::CopyTexture {
        source,
        source_element: 0,
        source_mip: 0,
        target,
        target_element: 0,
        target_mip: 0,
    }
}

fn assert_copy_isolated(report: &Report) {
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(
        report.failures.get("record:CopyTexture:CopyMismatch"),
        Some(&1)
    );
    assert_eq!((report.phases.refusals, report.phases.probes), (1, 1));
}

#[test]
fn camera_after_isolated_copy_mismatch_uses_borrowed_tables() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let mut world = world();
    let height = target(&mut world, HEIGHT);
    let (camera, _) = camera_and_renderer(&mut world, "camera");
    record_render(&mut world, camera, height);
    let mut frame = adapt(&mut host, &snapshot(&mut world)).frame;
    let (camera, source) = camera_record(&frame);
    let copy = mismatched_copy(&mut frame, source, TextureId(91));
    let records = frame.records.clone();
    let original = table_addresses(&frame, camera);

    Renderer::take_clone_count();
    let mut report = Report::default();
    let profile = crate::update_timing::Profile::begin().unwrap();
    let mut segment = vec![copy];
    segment.extend_from_slice(&records);
    let (operations, kept) = host
        .build_segment(&mut frame, segment, 0, &mut report)
        .unwrap();
    assert_copy_isolated(&report);
    assert_eq!(kept, 1);
    assert_eq!(operations.camera_draws()[0].drawn, 1);
    host.submit(Some(operations), None, None, None).unwrap();
    assert_eq!(table_addresses(&frame, camera), original);
    assert_eq!(frame.records, records);

    // A restored table has the same address even if the build used a temporary clone.
    let next_segment = records.clone();
    let loan = records.clone();
    with_segment(&mut frame, loan, |part| {
        assert_eq!(table_addresses(&part.frame, camera), original);
    });
    let mut next = Report::default();
    let (operations, kept) = host
        .build_segment(&mut frame, next_segment, 0, &mut next)
        .unwrap();
    assert_eq!(kept, 1);
    assert!(next.failures.is_empty(), "{:?}", next.failures);
    assert_eq!(next.phases.refusals, 0);
    let draws = operations.camera_draws();
    assert_eq!(draws.len(), 1);
    assert_eq!(
        (draws[0].camera, draws[0].target, draws[0].drawn),
        (camera, source, 1)
    );
    host.submit(Some(operations), None, None, None).unwrap();
    assert_eq!(table_addresses(&frame, camera), original);
    assert_eq!(frame.records, records);
    assert_eq!(Renderer::take_clone_count(), 0);
    let (rows, dropped) = profile.finish();
    assert_eq!(dropped, 0);
    let offers: Vec<_> = rows
        .iter()
        .filter(|row| row.stage == "offscreen_build_metrics")
        .collect();
    let [recovered, next] = offers.as_slice() else {
        panic!("expected recovered and normal builds")
    };
    for offer in [next, recovered] {
        let detail = offer.detail.as_deref().unwrap();
        let field = |name: &str| {
            detail.split_ascii_whitespace().find_map(|item| {
                let (key, value) = item.split_once('=')?;
                (key == name).then_some(value)
            })
        };
        assert_eq!(field("list_runs"), Some("-"));
        assert_eq!(field("draws_planned"), Some("1"), "{detail}");
        assert_eq!(
            field("records_planned"),
            Some(records.len().to_string().as_str())
        );
        assert_eq!(field("records_reused"), Some("0"));
    }
    host.settle();
}

fn full_read(world: &mut World, texture: RenderTextureId) -> u64 {
    world
        .request_texture_pixels(texture, 0, 0, SIDE, SIDE)
        .unwrap()
}

fn assert_height_image(world: &mut World, request: u64, left: f32, right: f32) {
    let pixels = world
        .take_texture_pixels(request)
        .expect("the drain answered the read");
    let side = SIDE as usize;
    let expected: Vec<_> = (0..side * side)
        .flat_map(|texel| {
            [
                if texel % side < side / 2 { left } else { right },
                0.0,
                0.0,
                1.0,
            ]
        })
        .collect();
    assert_eq!(pixels, expected);
}

fn refuse_required_snapshot(host: &mut OffscreenHost, drained: &GraphicsSnapshot) {
    let mut adapted = adapt(host, drained);
    let (camera, source) = camera_record(&adapted.frame);
    let copy = mismatched_copy(&mut adapted.frame, source, ids::ui_snapshot(9));
    adapted.frame.records.push(copy);
    let records = adapted.frame.records.clone();
    let original = table_addresses(&adapted.frame, camera);
    let textures = FrameWork::from(drained).render_textures();

    Renderer::take_clone_count();
    let error = host
        .run(drained, textures, &mut adapted)
        .err()
        .expect("a required copy must not be dropped");
    assert!(
        matches!(&error, FlushError::Offscreen(OffscreenError::Refused(reason)) if reason.contains("texture snapshot")),
        "{error}"
    );
    assert_copy_isolated(&adapted.report);
    assert_eq!(table_addresses(&adapted.frame, camera), original);
    assert_eq!(adapted.frame.records, records);
    assert_eq!(Renderer::take_clone_count(), 0);
    host.settle();
    host.adapter.recycle_frame(adapted);
}

#[test]
fn fresh_drain_after_required_snapshot_refusal_draws_changed_material_and_removes_renderer() {
    const CHANGED: f32 = 0.75;
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let mut world = world();
    let height = target(&mut world, HEIGHT);
    let (camera, material) = camera_and_renderer(&mut world, "camera");
    let object = half_quad(&mut world, material, 0.5);
    let renderer = world
        .published_components()
        .find(|entry| {
            entry.object == object && matches!(entry.desc, ComponentDesc::MeshRenderer(_))
        })
        .expect("the camera fixture has a mesh renderer")
        .handle;
    record_render(&mut world, camera, height);
    let baseline = full_read(&mut world, height);
    flush_pixels(&mut host, &mut world);
    assert_height_image(&mut world, baseline, DRAWN, DRAWN);

    record_render(&mut world, camera, height);
    refuse_required_snapshot(&mut host, &snapshot(&mut world));

    // The next snapshot must show both changes in a single camera image.
    vector(&mut world, material, "_Tint", [CHANGED, 0.0, 0.0, 1.0]);
    world.remove_component(renderer).unwrap();
    record_render(&mut world, camera, height);
    let changed = full_read(&mut world, height);
    let outcome = flush_pixels(&mut host, &mut world);
    assert_eq!(outcome.report.pixel_reads, 1);
    assert_height_image(&mut world, changed, CHANGED, CLEAR);
}
