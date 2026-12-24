use super::page_arrays_rig::{arrays, frame, inspect, request, write_page as submit_page};
use super::{PageRequest, PageWrite};
use crate::compositor::game::test_rig::Rig;

#[test]
fn request_plans_candidate_pages_in_production_order() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            let plan = pages
                .begin(
                    owner,
                    PageRequest {
                        pages: vec![8, 3],
                        requirements: Vec::new(),
                    },
                    &rig.targets,
                )
                .unwrap();
            assert_eq!(plan.candidate(), &[(8, 0), (3, 1)]);
            assert_eq!(plan.pages(), &[(8, 0, None), (3, 1, None)]);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn insufficient_slots_does_not_reserve_candidate_state() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            assert!(
                pages
                    .begin(
                        owner,
                        PageRequest {
                            pages: vec![1, 2],
                            requirements: Vec::new()
                        },
                        &rig.targets
                    )
                    .is_err()
            );
            assert_eq!(pages.state(1), None);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn a_page_is_published_only_at_the_next_frame_after_its_submitted_write() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    let planned = inspect(&rig, &mut pages, &[8]);
    assert!(planned.published().is_empty());
    assert_eq!(planned.pages(), &[(8, 0, None)]);
    submit_page(&rig, &mut pages, 8);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(8, 0)]);
}

#[test]
fn begin_twice_in_one_frame_returns_the_identical_plan_and_ignores_new_request() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            let first = pages
                .begin(
                    owner,
                    PageRequest {
                        pages: vec![4],
                        requirements: Vec::new(),
                    },
                    &rig.targets,
                )
                .unwrap();
            let second = pages
                .begin(
                    owner,
                    PageRequest {
                        pages: vec![9],
                        requirements: Vec::new(),
                    },
                    &rig.targets,
                )
                .unwrap();
            assert_eq!(first, second);
            assert_eq!(second.candidate(), &[(4, 0)]);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn record_rejects_missing_duplicate_wrong_layer_and_unoffered_writes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    super::page_arrays_rig::frame(&rig, false, |owner| {
        pages.begin(owner, request(&[2]), &rig.targets).unwrap();
        let write = PageWrite {
            target: "frame start kept",
            layer: 0,
            mip: 0,
        };
        assert_eq!(
            pages.record(
                owner.clone(),
                super::PageWork::Source(2),
                &[write],
                &rig.targets
            ),
            Err(super::PageArraysError::WorkNotOffered)
        );
        assert_eq!(
            pages.record(owner.clone(), super::PageWork::Page(2), &[], &rig.targets),
            Err(super::PageArraysError::InvalidWrites)
        );
        let wrong = PageWrite { layer: 1, ..write };
        assert_eq!(
            pages.record(
                owner.clone(),
                super::PageWork::Page(2),
                &[wrong],
                &rig.targets
            ),
            Err(super::PageArraysError::InvalidWrites)
        );
        assert_eq!(
            pages.record(
                owner.clone(),
                super::PageWork::Page(2),
                &[write, write],
                &rig.targets
            ),
            Err(super::PageArraysError::InvalidWrites)
        );
    });
}

#[test]
fn record_refuses_work_already_recorded_in_the_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    super::page_arrays_rig::frame(&rig, false, |owner| {
        pages.begin(owner, request(&[2]), &rig.targets).unwrap();
        let write = PageWrite {
            target: "frame start kept",
            layer: 0,
            mip: 0,
        };
        pages
            .record(
                owner.clone(),
                super::PageWork::Page(2),
                &[write],
                &rig.targets,
            )
            .unwrap();
        assert_eq!(
            pages.record(
                owner.clone(),
                super::PageWork::Page(2),
                &[write],
                &rig.targets
            ),
            Err(super::PageArraysError::WorkAlreadyRecorded)
        );
    });
}

#[test]
fn empty_request_keeps_an_empty_published_set() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            let plan = pages
                .begin(
                    owner,
                    PageRequest {
                        pages: Vec::new(),
                        requirements: vec![PageWrite {
                            target: "frame start kept",
                            layer: 0,
                            mip: 0,
                        }],
                    },
                    &rig.targets,
                )
                .unwrap();
            assert!(plan.candidate().is_empty());
            assert!(plan.requirements().is_empty());
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn subset_and_reordered_requests_keep_published_slots_and_id() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            let plan = pages.begin(owner, request(&[4, 7]), &rig.targets).unwrap();
            for (key, slot, _) in plan.pages() {
                let write = PageWrite {
                    target: "frame start kept",
                    layer: *slot,
                    mip: 0,
                };
                pages
                    .record(
                        owner.clone(),
                        super::PageWork::Page(*key),
                        &[write],
                        &rig.targets,
                    )
                    .unwrap();
                rig.stage_write(owner, write);
            }
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    let published = inspect(&rig, &mut pages, &[]);
    assert_eq!(published.published(), &[(4, 0), (7, 1)]);
    let id = published.published_id();
    let reordered = inspect(&rig, &mut pages, &[7, 4]);
    assert!(reordered.candidate().is_empty());
    assert_eq!(reordered.published_id(), id);
    let subset = inspect(&rig, &mut pages, &[4]);
    assert_eq!(subset.candidate(), &[(4, 0)]);
    assert!(subset.pages().is_empty());
}

#[test]
fn replacing_a_page_reuses_retired_slot_only_after_its_write_submits() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    submit_page(&rig, &mut pages, 1);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(1, 0)]);
    let candidate = inspect(&rig, &mut pages, &[2]);
    assert_eq!(candidate.pages(), &[(2, 1, None)]);
    assert!(candidate.published().contains(&(1, 0)));
    submit_page(&rig, &mut pages, 2);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(2, 1)]);
    let returning = inspect(&rig, &mut pages, &[1]);
    assert_eq!(returning.pages(), &[(1, 0, None)]);
    assert!(returning.published().contains(&(2, 1)));
    submit_page(&rig, &mut pages, 1);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(1, 0)]);
}

#[test]
fn cancelled_page_write_is_offered_again_without_publication() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    let write = PageWrite {
        target: "frame start kept",
        layer: 0,
        mip: 0,
    };
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            let plan = pages.begin(owner, request(&[2]), &rig.targets).unwrap();
            let (_, slot, _) = plan.pages()[0];
            let write = PageWrite {
                layer: slot,
                ..write
            };
            pages
                .record(
                    owner.clone(),
                    super::PageWork::Page(2),
                    &[write],
                    &rig.targets,
                )
                .unwrap();
            rig.stage_write(owner, write);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
    let retry = inspect(&rig, &mut pages, &[2]);
    assert!(retry.published().is_empty());
    assert_eq!(retry.pages(), &[(2, 0, None)]);
}

#[test]
fn request_while_candidate_exists_is_ignored_and_abandonment_takes_new_request() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    let first = inspect(&rig, &mut pages, &[10]);
    assert_eq!(first.candidate(), &[(10, 0)]);
    let ignored = inspect(&rig, &mut pages, &[11]);
    assert_eq!(ignored.candidate(), &[(10, 0)]);
    pages.abandon_candidate();
    let replaced = inspect(&rig, &mut pages, &[11]);
    assert_eq!(replaced.candidate(), &[(11, 0)]);
    assert_eq!(pages.state(10), None);
}

#[test]
fn failed_capture_suffix_keeps_first_segment_page_for_the_next_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let pages = arrays(1);
    let write = PageWrite {
        target: "frame start kept",
        layer: 0,
        mip: 0,
    };
    let mut first_plan = None;
    let mut second_plan = None;
    let pages = std::cell::RefCell::new(pages);
    rig.capture(
        |_, owner| {
            let mut pages = pages.borrow_mut();
            let plan = pages.begin(owner, request(&[12]), &rig.targets).unwrap();
            first_plan = Some(plan.clone());
            pages
                .record(
                    owner.clone(),
                    super::PageWork::Page(12),
                    &[write],
                    &rig.targets,
                )
                .unwrap();
            rig.stage_write(owner, write);
        },
        |_, owner| {
            let plan = pages
                .borrow_mut()
                .begin(owner, request(&[13]), &rig.targets);
            second_plan = Some(plan.unwrap());
            Err(worldrunner_render_post::FrameError::MissingPass(
                worldrunner_render_post::PassEntry::new(worldrunner_render_post::PassSlot::Opaque),
            ))
        },
    )
    .unwrap_err();
    assert_eq!(second_plan, first_plan);

    let next = inspect(&rig, &mut pages.into_inner(), &[]);
    assert_eq!(next.published(), &[(12, 0)]);
}

#[test]
fn later_capacity_failure_reserves_nothing() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    submit_page(&rig, &mut pages, 1);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(1, 0)]);
    let mut result = None;
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            result = Some(pages.begin(owner, request(&[1, 2]), &rig.targets));
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
    assert_eq!(
        result.unwrap(),
        Err(super::PageArraysError::InsufficientSlots)
    );
    assert_eq!(pages.state(2), None);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(1, 0)]);
}

#[test]
fn cancelled_write_to_recycled_layer_reoffers_same_slot_unpublished() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    submit_page(&rig, &mut pages, 1);
    inspect(&rig, &mut pages, &[]);
    submit_page(&rig, &mut pages, 2);
    inspect(&rig, &mut pages, &[]);
    let plan = inspect(&rig, &mut pages, &[3]);
    assert_eq!(plan.pages(), &[(3, 0, None)]);
    let write = PageWrite {
        target: "frame start kept",
        layer: 0,
        mip: 0,
    };
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            pages.begin(owner, request(&[3]), &rig.targets).unwrap();
            pages
                .record(
                    owner.clone(),
                    super::PageWork::Page(3),
                    &[write],
                    &rig.targets,
                )
                .unwrap();
            rig.stage_write(owner, write);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
    let retry = inspect(&rig, &mut pages, &[3]);
    assert!(retry.published().contains(&(2, 1)));
    assert_eq!(retry.pages(), &[(3, 0, None)]);
}

#[test]
fn a_page_needs_every_mip_recorded_and_written() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target().mips(2)]);
    let mut pages = arrays(1);
    let work = super::PageWork::Page(5);
    let [top, low] = [0, 1].map(|mip| PageWrite {
        target: "frame start kept",
        layer: 0,
        mip,
    });
    frame(&rig, true, |owner| {
        pages.begin(owner, request(&[5]), &rig.targets).unwrap();
        for incomplete in [&[top][..], &[top, top]] {
            assert_eq!(
                pages.record(owner.clone(), work, incomplete, &rig.targets),
                Err(super::PageArraysError::InvalidWrites)
            );
        }
        pages
            .record(owner.clone(), work, &[top, low], &rig.targets)
            .unwrap();
        rig.stage_write(owner, top);
    });

    let mut offered = None;
    frame(&rig, true, |owner| {
        offered = Some(pages.begin(owner, request(&[]), &rig.targets).unwrap());
        pages
            .record(owner.clone(), work, &[top, low], &rig.targets)
            .unwrap();
        rig.stage_write(owner, top);
        rig.stage_write(owner, low);
    });
    let offered = offered.unwrap();
    assert!(offered.published().is_empty());
    assert_eq!(offered.pages(), &[(5, 0, None)]);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(5, 0)]);
}

#[test]
fn abandoning_a_candidate_keeps_the_published_page_and_frees_the_new_slot() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    submit_page(&rig, &mut pages, 1);
    let published = inspect(&rig, &mut pages, &[]);
    assert_eq!(published.published(), &[(1, 0)]);
    let id = published.published_id();

    let candidate = inspect(&rig, &mut pages, &[1, 2]);
    assert_eq!(candidate.candidate(), &[(1, 0), (2, 1)]);
    assert_eq!(candidate.pages(), &[(2, 1, None)]);

    pages.abandon_candidate();
    let abandoned = inspect(&rig, &mut pages, &[]);
    assert!(abandoned.candidate().is_empty());
    assert_eq!(abandoned.published(), &[(1, 0)]);
    assert_eq!(abandoned.published_id(), id);
    assert_eq!(pages.state(2), None);

    let next = inspect(&rig, &mut pages, &[1, 3]);
    assert_eq!(next.pages(), &[(3, 1, None)]);
}
