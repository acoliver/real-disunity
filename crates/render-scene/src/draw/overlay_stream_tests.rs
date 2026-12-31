use super::tests::{Fixture, plan, texel};
use super::*;
use crate::dynamic::{
    DynamicQuad,
    gpu_work::{GpuWork, measure},
};
use glam::UVec2;
use std::num::NonZeroU64;
use worldrunner_render_gpu::submission::{HoldKind, Holder};
use worldrunner_world_simulation::ui::{UiStreamFrame, UiStreamFrameKey, UiStreamImageId};

fn snapshot(revision: u64, size: UVec2) -> UiStreamFrame {
    let chroma = UVec2::new(size.x.div_ceil(2), size.y.div_ceil(2));
    UiStreamFrame::new(
        UiStreamFrameKey {
            id: UiStreamImageId(17),
            revision: NonZeroU64::new(revision).unwrap(),
        },
        size,
        [size, chroma, chroma].map(|size| {
            Arc::new(vec![
                u8::try_from(revision).unwrap();
                (size.x * size.y) as usize
            ])
        }),
    )
    .unwrap()
}

fn picture(revision: u64) -> UiOverlay {
    let mut overlay = plan();
    overlay.quads.push(DynamicQuad {
        overlay: true,
        stream_slot: Some(0),
        ..Default::default()
    });
    overlay.streams.push(snapshot(revision, UVec2::new(5, 3)));
    overlay
}

fn install(f: &mut Fixture, overlay: UiOverlay) -> Result<GpuWork, DynamicError> {
    let mut result = Ok(());
    let work = measure(|| {
        result = f
            .scene
            .set_ui_overlay(&f.device, &f.authority, &Arc::new(overlay), &[]);
    });
    if result.is_err() {
        assert_eq!(work, GpuWork::default());
    }
    result.map(|()| work)
}

/// The refusal still names the prepared frame of this file that blocked the overlay.
fn held_by_frame(error: &DynamicError) -> bool {
    matches!(
        error,
        DynamicError::Submission(SubmitError::Busy(refusal))
            if matches!(
                refusal.holder(),
                Holder::Held { kind: HoldKind::Frame, location, .. }
                    if location.file().ends_with("overlay_stream_tests.rs")
            )
    )
}

fn plane_work(work: GpuWork) -> [usize; 3] {
    [
        work.plane_allocations,
        work.plane_writes,
        work.texture_uploads,
    ]
}

#[test]
fn exact_revision_and_geometry_republish_do_not_write_planes() {
    let mut f = Fixture::new();
    let mut a = picture(1);
    assert_eq!(plane_work(install(&mut f, a.clone()).unwrap()), [3, 3, 3]);
    assert_eq!(install(&mut f, a.clone()).unwrap(), GpuWork::default());
    a.quads[3].rect[2] = 2.;
    let changed = install(&mut f, a).unwrap();
    assert_eq!(plane_work(changed), [0, 0, 0]);
    assert_eq!(changed.buffer_writes, 0);
    assert_eq!(changed.buffer_creations, 1);
    assert_eq!(plane_work(install(&mut f, picture(2)).unwrap()), [0, 3, 0]);
}

#[test]
fn both_pinned_sets_defer_without_allocating_a_third() {
    let mut f = Fixture::new();
    install(&mut f, picture(1)).unwrap();
    let a = f.scene.overlay.clone().unwrap();
    assert_eq!(plane_work(install(&mut f, picture(2)).unwrap()), [3, 3, 0]);
    let b = f.scene.overlay.clone().unwrap();
    assert!(matches!(
        install(&mut f, picture(3)),
        Err(DynamicError::StreamImagesBusy)
    ));
    assert!(Arc::ptr_eq(f.scene.overlay.as_ref().unwrap(), &b));
    drop(a);
    assert_eq!(plane_work(install(&mut f, picture(3)).unwrap()), [0, 3, 0]);
    assert_eq!(b.source.streams[0].key().revision.get(), 2);
}

#[test]
fn prepared_work_defers_writes_until_cancelled() {
    let mut f = Fixture::new();
    let a = picture(1);
    install(&mut f, a.clone()).unwrap();
    let pending = f.authority.begin(&f.device).unwrap().finish();
    assert_eq!(install(&mut f, a).unwrap(), GpuWork::default());
    assert!(matches!(
        install(&mut f, picture(2)),
        Err(error) if error.is_busy() && held_by_frame(&error)
    ));
    assert_eq!(
        f.scene.overlay.as_ref().unwrap().source.streams[0]
            .key()
            .revision
            .get(),
        1
    );
    pending.cancel();
    assert_eq!(plane_work(install(&mut f, picture(2)).unwrap()), [0, 3, 0]);
}

#[test]
fn invalid_publications_leave_snapshot_and_work_unchanged() {
    let mut f = Fixture::new();
    install(&mut f, picture(1)).unwrap();
    let old = f.scene.overlay.clone().unwrap();
    let mut bad_size = picture(2);
    bad_size.streams[0] = snapshot(2, UVec2::new(4, 3));
    let mut bad_slot = picture(2);
    bad_slot.quads[3].stream_slot = Some(1);
    let mut bad_still = picture(2);
    bad_still.textures[0] = texel(42);
    bad_still.textures[1] = std::sync::Arc::new(worldrunner_render_plan::SceneTexture::Texels {
        format: worldrunner_render_plan::TexelFormat::Rgba8Unorm,
        color_space: worldrunner_render_plan::TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![0].into(),
    });
    let mut late_stream = picture(2);
    late_stream.streams.push(snapshot(3, UVec2::new(5, 3)));
    for invalid in [picture(1), bad_size, bad_slot, bad_still, late_stream] {
        assert!(install(&mut f, invalid).is_err());
        assert!(Arc::ptr_eq(f.scene.overlay.as_ref().unwrap(), &old));
    }
    let (_, foreign_queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let wrong = SubmissionAuthority::new(foreign_queue);
    let work = measure(|| {
        assert!(
            f.scene
                .set_ui_overlay(&f.device, &wrong, &Arc::new(picture(2)), &[])
                .is_err()
        );
    });
    assert_eq!(work, GpuWork::default());
    assert!(Arc::ptr_eq(f.scene.overlay.as_ref().unwrap(), &old));
}

#[test]
fn clearing_and_reappearing_reuses_a_set_until_submitted_retirement() {
    let mut f = Fixture::new();
    install(&mut f, picture(1)).unwrap();
    install(&mut f, plan()).unwrap();
    f.scene.collect_ui_streams(&f.authority);
    assert_eq!(plane_work(install(&mut f, picture(2)).unwrap()), [0, 3, 0]);
    install(&mut f, plan()).unwrap();
    let serial = f.authority.submit_commands([]).unwrap();
    f.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(serial.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    f.scene.collect_ui_streams(&f.authority);
    assert_eq!(plane_work(install(&mut f, picture(3)).unwrap()), [3, 3, 0]);
}

#[test]
fn guarded_commit_failure_preserves_the_installed_overlay() {
    let mut f = Fixture::new();
    install(&mut f, picture(1)).unwrap();
    let previous = f.scene.overlay.clone().unwrap();
    let mut result = Ok(());
    let work = measure(|| {
        result = f.scene.set_ui_overlay_guarded(
            &f.device,
            &f.authority,
            &Arc::new(picture(2)),
            &[],
            |_| Err("reject configuration"),
        );
    });
    assert!(matches!(
        result,
        Err(OverlayInstallError::BeforeCommit("reject configuration"))
    ));
    assert_eq!(work, GpuWork::default());
    assert!(Arc::ptr_eq(f.scene.overlay.as_ref().unwrap(), &previous));
}

#[test]
fn guarded_republish_of_the_installed_overlay_defers_while_work_is_prepared() {
    let mut f = Fixture::new();
    let overlay = Arc::new(picture(1));
    f.scene
        .set_ui_overlay_guarded(&f.device, &f.authority, &overlay, &[], |_| Ok::<(), ()>(()))
        .unwrap();
    let previous = f.scene.overlay.clone().unwrap();
    let pending = f.authority.begin(&f.device).unwrap().finish();
    let mut configured = false;
    let result = f
        .scene
        .set_ui_overlay_guarded(&f.device, &f.authority, &overlay, &[], |_| {
            configured = true;
            Ok::<(), ()>(())
        });
    assert!(matches!(
        result,
        Err(OverlayInstallError::Stage(error)) if error.is_busy() && held_by_frame(&error)
    ));
    assert!(!configured);
    assert!(Arc::ptr_eq(f.scene.overlay.as_ref().unwrap(), &previous));
    pending.cancel();
    f.scene
        .set_ui_overlay_guarded(&f.device, &f.authority, &overlay, &[], |_| {
            configured = true;
            Ok::<(), ()>(())
        })
        .unwrap();
    assert!(configured);
}

#[test]
fn stream_and_still_bindings_record_together_on_noop() {
    let mut f = Fixture::new();
    let mut overlay = picture(1);
    let mut styled = overlay.quads[3];
    styled.gamma = 1.7;
    styled.desaturation = 0.4;
    overlay.quads.push(styled);
    // A solid quad after the stream switches back to the untextured material binding.
    overlay.quads.push(DynamicQuad {
        overlay: true,
        ..DynamicQuad::default()
    });
    install(&mut f, overlay).unwrap();
    let mut renderer = crate::compositor::FrameRenderer::new(&f.device);
    renderer.prepare_scene_inputs(&f.device, &f.scene).unwrap();
    let target = crate::offscreen::OffscreenTarget::new(
        &f.device,
        crate::Viewport {
            width: 1,
            height: 1,
        },
    )
    .unwrap();
    f.authority
        .prepare(&f.device, |encoder, _| {
            renderer.encode_output(encoder, target.color_view())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    assert_eq!(
        f.scene.statistics().passes.ui,
        crate::draw::DrawCount {
            calls: 6,
            instances: 6
        }
    );
}
