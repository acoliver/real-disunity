use std::sync::Arc;

use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::runtime::ProgramRuntime;
use worldrunner_render_program::unity::offscreen::frame::{
    Attachment, Attachments, DrawList, DrawRaster, RenderDimension, RenderTextureSpec,
};

use super::{Adapted, OffscreenFrame, OffscreenHost, Record, Report};
use crate::offscreen::adapter::{OffscreenAdapter, build};
use crate::offscreen::compute::{ComputeAdapter, NoKernels};
use crate::update_timing::Profile;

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

fn adapted() -> Adapted {
    let texture = TextureId(1);
    let list = Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::single(Some(Attachment { texture, mip: 0 }), None),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: Vec::new(),
    }));
    Adapted {
        frame: OffscreenFrame {
            records: vec![
                list,
                Record::GenerateMips {
                    texture: TextureId(2),
                },
            ],
            render_textures: vec![RenderTextureSpec {
                id: texture,
                size: [8, 8],
                dimension: RenderDimension::D2,
                graphics_format: 8,
                depth_bits: 0,
                depth_stencil_format: 0,
                mips: 1,
                srgb: false,
                generation: 0,
            }],
            ..Default::default()
        },
        report: Report::default(),
        placements: Vec::new(),
        authored_producer: None,
        record_ordinals: None,
        ui_error: None,
    }
}

#[test]
fn replay_metrics_sync_recovery_and_ordinary_offers_use_the_same_row() {
    let mut host = host();
    let mut adapted = adapted();
    let profile = Profile::begin().unwrap();
    let (_, kept, _) = host
        .build_segment(
            &adapted.frame,
            adapted.frame.records.clone(),
            &mut adapted.report,
        )
        .unwrap();
    assert_eq!(kept, 1);
    assert_eq!(adapted.report.phases.refusals, 1);
    adapted.frame.records.pop();
    adapted.frame.records.push(adapted.frame.records[0].clone());
    build(
        &mut host.state,
        &mut host.runtime,
        &host.arena,
        &mut adapted,
    )
    .unwrap();
    let (rows, dropped) = profile.finish();
    assert_eq!(dropped, 0);
    let rows: Vec<_> = rows
        .iter()
        .filter(|row| row.stage == "offscreen_build_metrics")
        .map(|row| row.detail.as_deref().unwrap())
        .collect();
    let [sync, ordinary] = rows.as_slice() else {
        panic!("expected two build rows: {rows:?}")
    };
    assert_fields(
        sync,
        &[
            "replay_sync=1",
            "lists_built=1",
            "lists_replayed=0",
            "replay_eligible=1",
            "replay_missing_none=1",
        ],
    );
    assert_fields(
        ordinary,
        &[
            "replay_sync=0",
            "lists_built=1",
            "lists_replayed=1",
            "replay_eligible=2",
            "replay_missing_sync=1",
        ],
    );
}

fn assert_fields(row: &str, fields: &[&str]) {
    for field in fields {
        assert!(
            row.split_whitespace().any(|word| word == *field),
            "missing {field}: {row}"
        );
    }
}
