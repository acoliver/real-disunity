//! Hold synthetic acknowledgements so each boundary sees a different FIFO head.
use super::OffscreenHost;
use super::{Adapted, OffscreenError, ProgramError, Report};
use crate::offscreen::adapter::OffscreenAdapter;
use crate::offscreen::adapter::build;
use crate::offscreen::compute::{ComputeAdapter, NoKernels};
use crate::update_timing::Profile;
use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_gpu::flight::FrameAdmission;
use worldrunner_render_gpu::submission::{Completion, SubmissionAuthority};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::runtime::ProgramRuntime;
use worldrunner_render_program::unity::offscreen::frame::{
    OffscreenFrame, RenderDimension, RenderTextureSpec,
};

fn host() -> OffscreenHost {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let limits = device.limits();
    let mut config = Configuration::new(
        &authority,
        (),
        AllocationSet::default(),
        &limits,
        AllocationBudget(1 << 30),
    )
    .unwrap();
    let reservation = config
        .reserve::<()>(&limits, ProgramRuntime::arena_allocations(1 << 20), None)
        .unwrap();
    let runtime = ProgramRuntime::new(device, authority, AllocationBudget(1 << 20));
    let arena = runtime.open_arena(reservation).unwrap();
    OffscreenHost::new(
        runtime,
        arena,
        OffscreenAdapter::new("", crate::offscreen::Settings::default()),
        ComputeAdapter::new(NoKernels),
    )
}

fn pending() -> (FrameAdmission, [Completion; 3]) {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let flight = FrameAdmission::new(3).unwrap();
    let callbacks = std::array::from_fn(|_| {
        let (send, done) = std::sync::mpsc::channel();
        let ticket = flight.submit_with_completion(
            flight.try_acquire().unwrap(),
            &authority,
            [],
            None,
            move |ack| send.send(ack).unwrap(),
        );
        ticket.wait(&device).unwrap();
        done.recv_timeout(std::time::Duration::from_secs(3))
            .unwrap()
    });
    (flight, callbacks)
}

fn details(profile: Profile) -> Vec<String> {
    let (rows, dropped) = profile.finish();
    assert_eq!(dropped, 0);
    rows.into_iter()
        .filter(|row| matches!(row.stage, "prior_submission" | "budget_submission"))
        .map(|row| {
            assert!(row.duration.is_zero() && row.exclusive.is_zero());
            row.detail.unwrap()
        })
        .collect()
}

fn budget_build() {
    let mut host = host();
    let spec = |id, side| RenderTextureSpec {
        id: TextureId(id),
        size: [side, side],
        dimension: RenderDimension::D2,
        graphics_format: 8,
        depth_bits: 0,
        depth_stencil_format: 0,
        mips: 1,
        srgb: false,
        generation: 0,
    };
    let mut adapted = Adapted {
        frame: OffscreenFrame {
            render_textures: vec![spec(1, 8), spec(2, 8192)],
            ..OffscreenFrame::default()
        },
        report: Report::default(),
        placements: Vec::new(),
        authored_producer: None,
        record_ordinals: None,
        ui_error: None,
    };
    assert!(matches!(
        host.state
            .check(&mut host.runtime, &host.arena, &adapted.frame),
        Err(OffscreenError::Program(ProgramError::OverBudget { .. }))
    ));
    build(
        &mut host.state,
        &mut host.runtime,
        &host.arena,
        &mut adapted,
    )
    .unwrap();
    assert_eq!(
        (adapted.report.phases.refusals, adapted.report.phases.probes),
        (1, 2)
    );
    assert_eq!(adapted.frame.render_textures, [spec(1, 8)]);
    assert!(
        adapted
            .report
            .causes
            .keys()
            .any(|key| key.contains("OverBudget")),
        "{:?}",
        adapted.report.causes
    );
}

#[test]
fn typed_budget_retry_observes_the_next_ticket_once_across_probes() {
    let (flight, [a, b, c]) = pending();
    let profile = Profile::begin_updates(|_| unreachable!()).unwrap();
    Profile::start_updates();
    Profile::with_tick(&flight, || {
        Profile::start_update(1);
        a();
        budget_build();
        b();
        budget_build();
        c();
    });
    assert_eq!(
        details(profile),
        [
            "budget_submission=still_pending",
            "prior_submission=completed_during_tick"
        ]
    );
}

#[test]
fn an_error_observes_the_same_ticket_even_with_another_still_pending() {
    let (flight, [a, b, c]) = pending();
    let profile = Profile::begin_updates(|_| unreachable!()).unwrap();
    Profile::start_updates();
    let result = Profile::with_tick(&flight, || {
        Profile::start_update(2);
        a();
        let _recovery = Profile::budget_recovery();
        b();
        Err::<(), _>("retry failed")
    });
    assert_eq!(result, Err("retry failed"));
    assert!(!flight.oldest().unwrap().is_complete());
    c();
    assert_eq!(
        details(profile),
        [
            "budget_submission=completed_during_recovery",
            "prior_submission=completed_during_tick"
        ]
    );
}

#[test]
fn held_and_unprofiled_ticks_cannot_supply_stale_budget_samples() {
    let flight = FrameAdmission::new(1).unwrap();
    Profile::with_tick(&flight, || assert!(Profile::budget_recovery().is_none()));
    let profile = Profile::begin_updates(|_| unreachable!()).unwrap();
    Profile::start_updates();
    Profile::with_tick(&flight, || assert!(Profile::budget_recovery().is_none()));
    Profile::with_tick(&flight, || {
        Profile::start_update(3);
        budget_build();
    });
    assert!(Profile::budget_recovery().is_none());
    assert_eq!(
        details(profile),
        [
            "budget_submission=none_pending",
            "prior_submission=none_pending"
        ]
    );
}

fn screen_clear(host: &mut OffscreenHost, size: [u32; 2]) -> super::OffscreenOperations {
    use crate::offscreen::adapter::build_for;
    use worldrunner_render_program::unity::offscreen::BuildOffer;
    use worldrunner_render_program::unity::offscreen::frame::{
        Attachment, Attachments, Clear, Record,
    };

    host.set_screen(Some(size));
    let id = super::ids::screen_color();
    let mut adapted = Adapted {
        frame: OffscreenFrame {
            render_textures: vec![RenderTextureSpec {
                id,
                size,
                dimension: RenderDimension::D2,
                graphics_format: 4,
                depth_bits: 24,
                depth_stencil_format: 0,
                mips: 1,
                srgb: true,
                generation: 0,
            }],
            records: vec![Record::Clear {
                target: Attachments::single(
                    Some(Attachment {
                        texture: id,
                        mip: 0,
                    }),
                    None,
                ),
                clear: Clear {
                    color: Some([0.25, 0.5, 0.75, 1.0]),
                    ..Clear::default()
                },
            }],
            ..OffscreenFrame::default()
        },
        report: Report::default(),
        placements: Vec::new(),
        authored_producer: None,
        record_ordinals: None,
        ui_error: None,
    };
    build_for(
        &mut host.state,
        &mut host.runtime,
        &host.arena,
        &mut adapted,
        BuildOffer {
            kind: worldrunner_render_program::unity::offscreen::BuildKind::Sync,
            ..BuildOffer::default()
        },
        None,
    )
    .unwrap()
}

#[test]
fn only_submitted_screen_clears_publish_their_authority_serial() {
    let mut host = host();
    let operations = screen_clear(&mut host, [8, 4]);
    assert_eq!(host.screen_flush_writer(), None);
    host.submit(Some(operations), None, None, None, false)
        .unwrap();
    let first = host.screen_flush_writer().expect("submitted clear");
    assert_eq!(first.0, host.runtime.authority().submitted_serial());
    let (texture, written) = host.screen_texture().unwrap();
    assert!(written);

    drop(screen_clear(&mut host, [8, 4]));
    host.submit(None, None, None, None, false).unwrap();
    assert_eq!(host.screen_flush_writer(), Some(first));

    let operations = screen_clear(&mut host, [8, 4]);
    host.submit(Some(operations), None, None, None, false)
        .unwrap();
    let (serial, overwrite) = host.screen_flush_writer().expect("submitted overwrite");
    assert_eq!(serial, host.runtime.authority().submitted_serial());
    assert!(serial > first.0);
    assert_eq!(host.screen_texture().unwrap().0, texture);
    assert_eq!(overwrite.allocation(), first.1.allocation());
    assert_eq!(overwrite.operation_index(), first.1.operation_index());
    assert_eq!(overwrite.operation(), first.1.operation());
    assert_eq!(overwrite.version(), first.1.version());

    drop(screen_clear(&mut host, [16, 8]));
    assert_ne!(host.screen_texture().unwrap().0, texture);
    assert_eq!(host.screen_flush_writer(), None);
    host.set_screen(None);
    assert!(host.screen_texture().is_none());
    assert_eq!(host.screen_flush_writer(), None);
}

#[test]
fn a_refused_second_segment_keeps_the_first_screen_writer() {
    let mut host = host();
    let first = screen_clear(&mut host, [8, 4]);
    host.submit(Some(first), None, None, None, false).unwrap();
    let published = host.screen_flush_writer().expect("submitted first segment");
    let (texture, written) = host.screen_texture().unwrap();
    assert!(written);

    let second = screen_clear(&mut host, [8, 4]);
    let authority = host.runtime.authority().clone();
    let serial = authority.submitted_serial();
    assert_eq!(published.0, serial);
    // Exclude new recordings while the first submission may still be in flight.
    let replacement = authority.try_replacement().unwrap();
    assert!(matches!(
        host.submit(Some(second), None, None, None, false),
        Err(super::FlushError::Program(ProgramError::Busy(_)))
    ));
    drop(replacement);
    assert_eq!(authority.submitted_serial(), serial);
    assert_eq!(host.screen_texture(), Some((texture, true)));
    assert_eq!(host.screen_flush_writer(), Some(published));
}
