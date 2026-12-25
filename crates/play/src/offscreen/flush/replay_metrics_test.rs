use std::sync::Arc;

use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::ids::{MeshId, RendererId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::runtime::ProgramRuntime;
use worldrunner_render_program::unity::offscreen::frame::{
    Attachment, Attachments, CameraUiDraw, DrawList, DrawRaster, Instances, ListDraw,
    RenderDimension, RenderTextureSpec, Renderer,
};
use worldrunner_render_program::unity::shader::PassSelector;

#[cfg(test)]
#[path = "../tests/flush/slot_identity_test.rs"]
mod slot_identity_test;

#[cfg(test)]
#[path = "prefix_retry_recovery_test.rs"]
mod prefix_retry_recovery;

use super::{Adapted, OffscreenFrame, OffscreenHost, Record, Report};
use crate::offscreen::adapter::{OffscreenAdapter, build};
use crate::offscreen::compute::{ComputeAdapter, NoKernels};
use crate::update_timing::Profile;

#[path = "gap_control.rs"]
mod gap_control;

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
            globals: Arc::new(
                worldrunner_render_program::unity::offscreen::frame::GlobalState {
                    revision: 1,
                    ..Default::default()
                },
            ),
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
    let segment = adapted.frame.records.clone();
    let (_, kept) = host
        .build_segment(&mut adapted.frame, segment, 0, &mut adapted.report)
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
    // The segment published to its own book, so this first ordinary build has no ordinary lists
    // to replay and both lists miss as unpublished. Before, the segment's one list replayed and
    // only the second list was built.
    assert_fields(
        ordinary,
        &[
            "replay_sync=0",
            "lists_built=2",
            "lists_replayed=0",
            "replay_eligible=2",
            "replay_missing_none=2",
            "replay_missing_sync=0",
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

fn measured_offers(profile: Profile) -> Vec<String> {
    let (rows, dropped) = profile.finish();
    assert_eq!(dropped, 0);
    rows.into_iter()
        .filter(|row| row.stage == "offscreen_build_metrics")
        .map(|row| row.detail.unwrap())
        .collect()
}

fn replay_key(row: &str) -> Vec<&str> {
    let fields: Vec<_> = row
        .split_whitespace()
        .filter(|s| s.starts_with("replay_"))
        .collect();
    assert_eq!(fields.len(), 20);
    fields
}

// Equal totals and equal outer bounds can hide a moved gap. Check the positions
// after an actual synchronous publisher and again after ordinary reuse.
#[test]
fn moving_one_internal_gap_preserves_misses_but_changes_both_endpoints() {
    let mut results = Vec::new();
    for omitted in [51, 52] {
        let mut host = host();
        let mut input = adapted();
        let list = input.frame.records[0].clone();
        let mut different = list.clone();
        let Record::Draws(draws) = &mut different else {
            unreachable!()
        };
        Arc::make_mut(draws).front_face = wgpu::FrontFace::Cw;
        let globals = Record::Globals(Arc::default());
        let mut sync = vec![globals.clone(); 50];
        sync[0] = different;
        sync[49] = list.clone();
        input.frame.records = vec![globals.clone(); 890];
        input.frame.records[0] = list.clone();
        input.frame.records[50..628].fill(list);
        input.frame.records[omitted] = globals;
        let profile = Profile::begin().unwrap();
        let (_, kept) = host
            .build_segment(&mut input.frame, sync, 0, &mut input.report)
            .unwrap();
        assert_eq!(kept, 2);
        for _ in 0..2 {
            build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
        }
        assert_eq!(input.report.phases.refusals, 0);
        let rows = measured_offers(profile);
        let [prior, next, warm] = rows.as_slice() else {
            panic!("expected three offers")
        };
        assert_fields(
            prior,
            &["replay_sync=1", "records_planned=50", "replay_eligible=2"],
        );
        assert_fields(
            next,
            &[
                "replay_sync=0",
                "records_planned=890",
                "replay_eligible=578",
                // The ordinary build follows a segment, which keeps its own book. With no ordinary
                // book yet, every list misses as unpublished instead of 577 missing from the
                // segment and one stamp mismatch.
                "replay_missing_none=578",
                "replay_missing_sync=0",
                "replay_stamp_list=0",
                "replay_effects=0",
                "lists_built=578",
                "lists_replayed=0",
            ],
        );
        assert_fields(
            warm,
            &["records_reused=578", "lists_replayed=578", "lists_built=0"],
        );
        results.push(rows);
    }
    assert_eq!(replay_key(&results[0][1]), replay_key(&results[1][1]));
    for (rows, runs) in results.iter().zip(["0:1,50:51,52:628", "0:1,50:52,53:628"]) {
        assert_fields(&rows[0], &["list_runs=0:1,49:50"]);
        for row in &rows[1..] {
            assert_fields(row, &[&format!("list_runs={runs}")]);
        }
    }
}

#[test]
fn a_synchronous_segment_leaves_the_ordinary_replay_unchanged() {
    let mut rows = Vec::new();
    for with_segment in [false, true] {
        let mut host = host();
        let mut input = adapted();
        let list = input.frame.records[0].clone();
        input.frame.records = vec![list.clone(), Record::Globals(Arc::default()), list.clone()];
        build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
        let profile = Profile::begin().unwrap();
        if with_segment {
            host.build_segment(&mut input.frame, vec![list], 0, &mut input.report)
                .unwrap();
        }
        build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
        let mut offers = measured_offers(profile);
        rows.push(offers.pop().unwrap());
    }
    let [control, after_segment] = rows.as_slice() else {
        unreachable!()
    };
    let fields = [
        "lists_replayed=2",
        "lists_built=0",
        "replay_eligible=2",
        "replay_missing_sync=0",
        "replay_missing_none=0",
        "records_reused=2",
        "list_runs=0:1,2:3",
    ];
    assert_fields(control, &fields);
    assert_fields(after_segment, &fields);
}

#[test]
fn ordinary_planner_distinguishes_shifted_lists_from_content_changes() {
    let mut host = host();
    let mut input = adapted();
    let list = input.frame.records[0].clone();
    input.frame.records = vec![list.clone(), list];
    build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
    let profile = Profile::begin().unwrap();
    input
        .frame
        .records
        .insert(0, Record::Globals(Arc::clone(&input.frame.globals)));
    let Record::Draws(second) = &mut input.frame.records[2] else {
        unreachable!()
    };
    Arc::make_mut(second).front_face = wgpu::FrontFace::Cw;
    for _ in 0..2 {
        build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
    }
    input.frame.records.remove(0);
    build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
    let rows = measured_offers(profile);
    let [changed, warm, restored] = rows.as_slice() else {
        panic!("{rows:?}")
    };
    assert_fields(
        changed,
        &[
            "list_runs=1:3",
            "lists_built=1",
            "lists_replayed=1",
            "replay_missing_ordinary=0",
            "replay_stamp_list=1",
            "replay_eligible=2",
        ],
    );
    assert_fields(
        warm,
        &["list_runs=1:3", "lists_replayed=2", "lists_built=0"],
    );
    assert_fields(
        restored,
        &["list_runs=0:2", "lists_replayed=2", "lists_built=0"],
    );
}

#[test]
fn list_runs_distinguish_one_shift_from_many_short_runs() {
    let mut short = vec![5; 84];
    short.extend([4; 25]);
    for (lengths, shift) in [(vec![520], 109), (short, 1)] {
        let mut host = host();
        let mut input = adapted();
        let list = input.frame.records[0].clone();
        input.frame.records = vec![Record::Globals(Arc::default()); 916];
        let mut start = 0;
        let mut ordinal = 0;
        let mut original = Vec::new();
        let mut moved = Vec::new();
        for length in lengths {
            let end = start + length;
            original.push(format!("{start}:{end}"));
            moved.push(format!("{}:{}", start + shift, end + shift));
            for slot in &mut input.frame.records[start..end] {
                *slot = list.clone();
                if ordinal % 2 == 1 {
                    let Record::Draws(draws) = slot else {
                        unreachable!()
                    };
                    Arc::make_mut(draws).front_face = wgpu::FrontFace::Cw;
                }
                ordinal += 1;
            }
            start = end + 1;
        }
        assert_eq!(ordinal, 520);
        let mut shifted = input.frame.records[..913].to_vec();
        shifted.rotate_right(shift);
        let profile = Profile::begin().unwrap();
        build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
        host.build_segment(&mut input.frame, shifted, 0, &mut input.report)
            .unwrap();
        build(&mut host.state, &mut host.runtime, &host.arena, &mut input).unwrap();
        assert_eq!(input.report.phases.refusals, 0);
        let rows = measured_offers(profile);
        let [cold, sync, restored] = rows.as_slice() else {
            panic!("expected three offers")
        };
        assert_fields(
            cold,
            &[
                "replay_sync=0",
                "records_planned=916",
                "lists_built=520",
                "replay_missing_none=520",
                &format!("list_runs={}", original.join(",")),
            ],
        );
        // The segment keeps its own book, so with no earlier segment all 520 of its lists miss as
        // unpublished. The old shared book compared them with the ordinary lists by record index:
        // 109 missing, 411 stamp mismatches.
        assert_fields(
            sync,
            &[
                "replay_sync=1",
                "records_planned=913",
                "replay_eligible=520",
                "replay_missing_none=520",
                "replay_missing_ordinary=0",
                "replay_stamp_list=0",
                "lists_built=520",
                "lists_replayed=0",
                "draws_planned=0",
                &format!("list_runs={}", moved.join(",")),
            ],
        );
        // The ordinary lists survive the segment: every list replays, which leaves 396 records
        // (916 minus 520 lists) to plan. The old build replayed none and planned all 916.
        assert_fields(
            restored,
            &[
                "replay_sync=0",
                "records_planned=396",
                "records_reused=520",
                "replay_eligible=520",
                "lists_replayed=520",
                "lists_built=0",
                "replay_missing_none=0",
                "replay_missing_ordinary=0",
                "replay_missing_sync=0",
                "replay_stamp_list=0",
                "replay_effects=0",
                "draws_planned=0",
                &format!("list_runs={}", original.join(",")),
            ],
        );
    }
}

#[test]
fn list_runs_report_only_surviving_slots_and_explicit_empty() {
    let mut host = host();
    let mut input = adapted();
    let list = input.frame.records[0].clone();
    let invalid = input.frame.records[1].clone();
    let profile = Profile::begin().unwrap();
    for records in [
        vec![invalid, list.clone(), list],
        Vec::new(),
        vec![Record::Globals(Arc::default())],
    ] {
        host.build_segment(&mut input.frame, records, 0, &mut input.report)
            .unwrap();
    }
    assert_eq!(input.report.phases.refusals, 1);
    let rows = measured_offers(profile);
    let [recovered, empty, globals] = rows.as_slice() else {
        panic!("expected three offers")
    };
    assert_fields(
        recovered,
        &[
            "replay_sync=1",
            "replay_eligible=2",
            "list_runs=0:2",
            "records_planned=2",
            "records_reused=0",
            "draws_planned=0",
        ],
    );
    assert_fields(
        empty,
        &["records_planned=0", "draws_planned=0", "list_runs=-"],
    );
    assert_fields(
        globals,
        &["records_planned=1", "draws_planned=0", "list_runs=-"],
    );
}

#[test]
fn recovery_counts_the_final_mixed_build_once_after_two_refusals() {
    let mut host = host();
    let mut input = adapted();
    let list = input.frame.records[0].clone();
    let invalid = input.frame.records[1].clone();
    let globals = Record::Globals(Arc::default());
    let records = vec![invalid.clone(), list.clone(), globals, invalid, list];
    let profile = Profile::begin().unwrap();
    let (_, kept) = host
        .build_segment(&mut input.frame, records, 0, &mut input.report)
        .unwrap();
    assert_eq!(kept, 2);
    assert_eq!(input.report.phases.refusals, 1);
    let rows = measured_offers(profile);
    let [row] = rows.as_slice() else {
        panic!("expected one successful offer: {rows:?}")
    };
    assert_fields(
        row,
        &[
            "replay_sync=1",
            "lists_built=2",
            "lists_replayed=0",
            "replay_eligible=2",
            "replay_missing_none=2",
            "list_runs=0:1,2:3",
            "records_planned=3",
            "records_reused=0",
            "draws_planned=0",
        ],
    );
}

#[test]
fn recovery_counts_replayed_work_and_respects_an_intervening_empty_offer() {
    let mut host = host();
    let mut input = adapted();
    let list = input.frame.records[0].clone();
    let invalid = input.frame.records[1].clone();
    let surviving = vec![Record::Globals(Arc::default()), list];
    let mut retry = surviving.clone();
    retry.insert(0, invalid);
    let profile = Profile::begin().unwrap();
    for records in [
        surviving.clone(),
        surviving.clone(),
        retry.clone(),
        retry.clone(),
        Vec::new(),
        retry,
        surviving,
    ] {
        host.build_segment(&mut input.frame, records, 0, &mut input.report)
            .unwrap();
    }
    let rows = measured_offers(profile);
    let [first, warm, recovered, again, idle, cold, after] = rows.as_slice() else {
        panic!("expected seven offers: {rows:?}")
    };
    assert_fields(
        first,
        &["records_planned=2", "records_reused=0", "lists_built=1"],
    );
    for row in [warm, after] {
        assert_fields(
            row,
            &[
                "lists_replayed=1",
                "lists_built=0",
                "list_runs=1:2",
                "records_planned=1",
                "records_reused=1",
            ],
        );
    }
    for row in [recovered, again] {
        assert_fields(
            row,
            &[
                "replay_effects=1",
                "replay_eligible=1",
                "lists_built=1",
                "lists_replayed=0",
            ],
        );
    }
    assert_fields(
        idle,
        &[
            "records_planned=0",
            "records_reused=0",
            "draws_planned=0",
            "list_runs=-",
        ],
    );
    assert_fields(
        cold,
        &["replay_missing_sync=1", "lists_replayed=0", "lists_built=1"],
    );
    for row in [recovered, again, cold] {
        assert_fields(
            row,
            &[
                "records_planned=2",
                "records_reused=0",
                "draws_planned=0",
                "list_runs=1:2",
            ],
        );
    }
}

#[test]
fn recovery_counts_only_the_rest_after_budget_and_record_refusals() {
    let mut host = host();
    let mut input = adapted();
    // Exceed the arena budget without naming the invalid mip record's texture.
    let mut oversized = input.frame.render_textures[0].clone();
    oversized.id = TextureId(10);
    oversized.size = [1024, 1024];
    input.frame.render_textures.push(oversized);
    let list = input.frame.records[0].clone();
    let invalid = input.frame.records[1].clone();
    let records = vec![list.clone(), invalid, Record::Globals(Arc::default()), list];
    let profile = Profile::begin().unwrap();
    let (_, kept) = host
        .build_segment(&mut input.frame, records, 0, &mut input.report)
        .unwrap();
    assert_eq!(kept, 2);
    assert_eq!(input.report.phases.refusals, 1);
    assert_eq!(input.report.phases.probes, 6); // Two textures and four records.
    let rows = measured_offers(profile);
    let [row] = rows.as_slice() else {
        panic!("expected one successful offer: {rows:?}")
    };
    assert_fields(
        row,
        &[
            "replay_sync=1",
            "lists_built=2",
            "lists_replayed=0",
            "list_runs=0:1,2:3",
            "records_planned=3",
            "records_reused=0",
            "draws_planned=0",
        ],
    );
}

fn producer_lists() -> Adapted {
    let mut adapted = adapted();
    let target = adapted.frame.records[0].clone();
    let Record::Draws(template) = target else {
        unreachable!()
    };
    let [first, second, mesh] = [
        RendererId(0),
        RendererId(1),
        crate::offscreen::ids::mesh_draw_renderer(0),
    ];
    let draw_list = |renderers: &[RendererId]| {
        let mut list = (*template).clone();
        list.raster.viewport = Some([0.0, 0.0, 0.0, 0.0]);
        list.draws = renderers
            .iter()
            .map(|renderer| ListDraw {
                renderer: *renderer,
                slot: 0,
                material: None,
                pass: PassSelector::Index(0).into(),
                instances: Instances::Count(1),
                per_draw: PropertyLayer::default().into(),
            })
            .collect();
        Record::Draws(Arc::new(list))
    };
    let mut records = vec![
        draw_list(&[first]),
        draw_list(&[second]),
        draw_list(&[mesh]),
        draw_list(&[]),
        draw_list(&[first, mesh]),
    ];
    let Record::Draws(mut ui) = draw_list(&[first]) else {
        unreachable!()
    };
    Arc::make_mut(&mut ui).camera_ui = Some(CameraUiDraw {
        camera: (1, 1, 1),
        canvas_layer: 0,
        image: None,
    });
    records.push(Record::Draws(ui));
    adapted.frame.records = records;
    for id in [first, second, mesh] {
        adapted.frame.renderers.insert(
            id,
            Renderer {
                revision: 1,
                mesh: MeshId(0),
                layer: 0,
                materials: Arc::default(),
                block: Arc::default(),
                slot_blocks: Arc::default(),
                per_draw: std::sync::Arc::new(PropertyLayer::default()),
            },
        );
    }
    adapted
}

#[test]
fn recovery_keeps_initial_list_attempts_but_reports_the_final_work() {
    let mut host = host();
    let mut input = producer_lists();
    let invalid = adapted().frame.records.remove(1);
    // The refusal stops the initial attempt after the first renderer list. Only
    // the successful recovery reaches the second renderer and the mesh list.
    let records = vec![
        input.frame.records[0].clone(),
        invalid,
        input.frame.records[1].clone(),
        input.frame.records[2].clone(),
    ];
    let profile = Profile::begin().unwrap();
    let (_, kept) = host
        .build_segment(&mut input.frame, records, 0, &mut input.report)
        .unwrap();
    assert_eq!(kept, 3);
    assert_eq!(input.report.phases.refusals, 1);
    let rows = measured_offers(profile);
    let [row] = rows.as_slice() else {
        panic!("expected one recovered offer: {rows:?}")
    };
    assert_fields(
        row,
        &[
            "replay_sync=1",
            "lists_built=3",
            "records_planned=3",
            "renderer_list_plan_calls=1",
            "mesh_list_plan_calls=0",
            "mesh_list_plan_ns=0",
        ],
    );
}

#[test]
fn ordinary_build_metrics_classify_renderer_and_mesh_list_builds() {
    let mut host = host();
    let mut adapted = producer_lists();
    let profile = Profile::begin().unwrap();

    build(
        &mut host.state,
        &mut host.runtime,
        &host.arena,
        &mut adapted,
    )
    .unwrap();
    build(
        &mut host.state,
        &mut host.runtime,
        &host.arena,
        &mut adapted,
    )
    .unwrap();

    let rows = measured_offers(profile);
    let [cold, replay] = rows.as_slice() else {
        panic!("expected cold and replay offers: {rows:?}")
    };
    assert_fields(
        cold,
        &[
            "lists_built=6",
            "lists_replayed=0",
            "renderer_list_plan_calls=2",
            "mesh_list_plan_calls=1",
        ],
    );
    assert_fields(
        replay,
        &[
            "lists_built=0",
            "lists_replayed=6",
            "renderer_list_plan_ns=0",
            "mesh_list_plan_ns=0",
            "renderer_list_plan_calls=0",
            "mesh_list_plan_calls=0",
        ],
    );
}
