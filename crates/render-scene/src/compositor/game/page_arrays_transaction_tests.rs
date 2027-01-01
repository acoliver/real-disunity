use super::page_arrays_rig::{
    arrays, inspect, request, sourced_arrays, write_page, write_requirements, write_source,
};
use super::test_rig::Rig;
use super::{PageArrays, PageArraysDescription, PageRequest, PageWrite};

fn assert_validation_error(
    rig: &Rig,
    description: PageArraysDescription,
    expected: super::PageArraysError,
) {
    let mut pages = PageArrays::new(description);
    let mut result = None;
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            result = Some(pages.begin(owner, |_settled| request(&[]), &rig.targets));
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
    assert_eq!(result.unwrap(), Err(expected));
}

#[test]
fn preparing_frame_refuses_begin_and_cancel_keeps_candidate() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    let first = rig
        .context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            assert_eq!(
                pages
                    .begin(owner, |_settled| { request(&[5]) }, &rig.targets)
                    .unwrap()
                    .candidate(),
                &[(5, 0)]
            );
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap();
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let second = worldrunner_render_gpu::submission::SubmissionAuthority::new(queue);
    let blocked = second
        .prepare(&device, |_, owner| {
            assert_eq!(
                pages.begin(owner, |_settled| { request(&[6]) }, &rig.targets),
                Err(super::PageArraysError::FrameRecording)
            );
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap();
    blocked.cancel();
    first.cancel();
    assert_eq!(inspect(&rig, &mut pages, &[6]).candidate(), &[(5, 0)]);
}

#[test]
fn begin_and_record_refuse_owner_from_another_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    let mut old = None;
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            pages
                .begin(owner, |_settled| request(&[3]), &rig.targets)
                .unwrap();
            old = Some(owner.clone());
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            pages
                .begin(owner, |_settled| request(&[]), &rig.targets)
                .unwrap();
            let write = PageWrite {
                target: "frame start kept",
                layer: 0,
                mip: 0,
            };
            assert_eq!(
                pages.record(
                    old.unwrap(),
                    super::PageWork::Page(3),
                    &[write],
                    &rig.targets
                ),
                Err(super::PageArraysError::WrongFrame)
            );
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn requirements_wait_for_submission_and_cancellation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let req = PageWrite {
        target: "frame start kept",
        layer: 1,
        mip: 0,
    };
    let mut pages = PageArrays::new(PageArraysDescription {
        page_slots: 2,
        page_targets: vec!["frame start kept"],
        source_layers: 0,
        source_targets: Vec::new(),
        requirement_targets: vec!["frame start kept"],
    });
    let mut initial = request(&[9]);
    initial.requirements.push(req);
    let mut plan = None;
    super::page_arrays_rig::frame(&rig, true, |owner| {
        plan = Some(
            pages
                .begin(owner, |_settled| initial, &rig.targets)
                .unwrap(),
        );
        let page = PageWrite { layer: 0, ..req };
        pages
            .record(
                owner.clone(),
                super::PageWork::Page(9),
                &[page],
                &rig.targets,
            )
            .unwrap();
        rig.stage_write(owner, page);
    });
    assert_eq!(plan.unwrap().requirements(), &[req]);
    assert!(inspect(&rig, &mut pages, &[]).published().is_empty());
    super::page_arrays_rig::frame(&rig, false, |owner| {
        pages
            .begin(owner, |_settled| request(&[]), &rig.targets)
            .unwrap();
        pages
            .record(
                owner.clone(),
                super::PageWork::Requirements,
                &[req],
                &rig.targets,
            )
            .unwrap();
        rig.stage_write(owner, req);
    });
    assert!(inspect(&rig, &mut pages, &[]).published().is_empty());
    write_requirements(&rig, &mut pages, &[req]);
    assert_eq!(
        inspect(&rig, &mut pages, &[]).published_requirements(),
        &[req]
    );
}

#[test]
fn duplicate_requirements_are_unique() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = PageArrays::new(PageArraysDescription {
        page_slots: 1,
        page_targets: vec!["frame start kept"],
        source_layers: 0,
        source_targets: vec![],
        requirement_targets: vec!["frame start kept"],
    });
    let req = PageWrite {
        target: "frame start kept",
        layer: 1,
        mip: 0,
    };
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            let plan = pages
                .begin(
                    owner,
                    |_settled| PageRequest {
                        pages: vec![1],
                        requirements: vec![req, req],
                    },
                    &rig.targets,
                )
                .unwrap();
            assert_eq!(plan.requirements(), &[req]);
            pages
                .record(
                    owner.clone(),
                    super::PageWork::Requirements,
                    &[req],
                    &rig.targets,
                )
                .unwrap();
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn invalid_requirements_reserve_no_candidate_or_state() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let req = PageWrite {
        target: "frame start kept",
        layer: 1,
        mip: 0,
    };
    let mut invalid = PageArrays::new(PageArraysDescription {
        page_slots: 1,
        page_targets: vec!["frame start kept"],
        source_layers: 0,
        source_targets: Vec::new(),
        requirement_targets: vec!["frame start kept"],
    });
    for (key, bad) in [
        (2, PageWrite { layer: 8, ..req }),
        (3, PageWrite { mip: 1, ..req }),
        (
            4,
            PageWrite {
                target: "undeclared",
                ..req
            },
        ),
    ] {
        let mut result = None;
        rig.context
            .submission()
            .prepare(rig.context.device(), |_, owner| {
                result = Some(invalid.begin(
                    owner,
                    |_settled| PageRequest {
                        pages: vec![key],
                        requirements: vec![bad],
                    },
                    &rig.targets,
                ));
                Ok::<_, worldrunner_render_post::FrameError>(())
            })
            .unwrap()
            .cancel();
        assert_eq!(
            result.unwrap(),
            Err(super::PageArraysError::InvalidRequirement(bad))
        );
        assert!(invalid.state(key).is_none());
        assert!(inspect(&rig, &mut invalid, &[]).candidate().is_empty());
    }
}

#[test]
fn ready_page_stays_unpublished_until_second_page_is_written() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[
        super::test_rig::kept_target(),
        super::test_rig::source_target(),
    ]);
    let mut pages = sourced_arrays(2);
    super::page_arrays_rig::frame(&rig, true, |owner| {
        let plan = pages
            .begin(owner, |_settled| request(&[1, 2]), &rig.targets)
            .unwrap();
        assert_eq!(plan.sources(), &[(1, 0)]);
        let source = PageWrite {
            target: "page source",
            layer: 0,
            mip: 0,
        };
        pages
            .record(
                owner.clone(),
                super::PageWork::Source(1),
                &[source],
                &rig.targets,
            )
            .unwrap();
        rig.stage_write(owner, source);
    });
    let ready = inspect(&rig, &mut pages, &[]);
    assert_eq!(ready.pages(), &[(1, 0, Some(0))]);
    assert!(ready.sources().is_empty());
    write_page(&rig, &mut pages, 1);
    let next = inspect(&rig, &mut pages, &[]);
    assert_eq!(next.sources(), &[(2, 0)]);
    assert!(next.published().is_empty());
    write_source(&rig, &mut pages, 2);
    assert_eq!(inspect(&rig, &mut pages, &[]).pages(), &[(2, 1, Some(0))]);
    write_page(&rig, &mut pages, 2);
    assert_eq!(
        inspect(&rig, &mut pages, &[]).published(),
        &[(1, 0), (2, 1)]
    );
}

#[test]
fn capture_reuses_one_plan_and_keeps_published_pages() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(2);
    rig.context
        .submission()
        .prepare(rig.context.device(), |_, owner| {
            let plan = pages
                .begin(owner, |_settled| request(&[1, 2]), &rig.targets)
                .unwrap();
            for (key, layer, _) in plan.pages() {
                let write = PageWrite {
                    target: "frame start kept",
                    layer: *layer,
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
    assert_eq!(
        inspect(&rig, &mut pages, &[]).published(),
        &[(1, 0), (2, 1)]
    );
    let (mut prefix, mut suffix) = (None, None);
    let pages = std::cell::RefCell::new(pages);
    // A capture starts only once no submission is in flight.
    rig.settle();
    rig.capture(
        |_, owner| {
            let plan = pages
                .borrow_mut()
                .begin(owner, |_settled| request(&[1]), &rig.targets);
            prefix = Some(plan.unwrap());
        },
        |_, owner| {
            let plan = pages
                .borrow_mut()
                .begin(owner, |_settled| request(&[2]), &rig.targets);
            suffix = Some(plan.unwrap());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(prefix, suffix);
    assert_eq!(suffix.unwrap().published(), &[(1, 0), (2, 1)]);
}

#[test]
fn abandon_unresolved_submitted_final_write_reoffers_source_layer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[
        super::test_rig::kept_target(),
        super::test_rig::source_target(),
    ]);
    let mut pages = sourced_arrays(1);
    write_source(&rig, &mut pages, 5);
    super::page_arrays_rig::frame(&rig, true, |owner| {
        let plan = pages
            .begin(owner, |_settled| request(&[]), &rig.targets)
            .unwrap();
        let page = PageWrite {
            target: "frame start kept",
            layer: plan.pages()[0].1,
            mip: 0,
        };
        pages
            .record(
                owner.clone(),
                super::PageWork::Page(5),
                &[page],
                &rig.targets,
            )
            .unwrap();
        rig.stage_write(owner, page);
    });
    pages.abandon_candidate();
    let next = inspect(&rig, &mut pages, &[6]);
    assert!(next.published().is_empty());
    assert_eq!(next.candidate(), &[(6, 0)]);
    assert_eq!(next.sources(), &[(6, 0)]);
    assert_eq!(pages.state(5), None);
}

#[test]
fn source_cancel_and_final_cancel_keep_expected_layer_state() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[
        super::test_rig::kept_target(),
        super::test_rig::source_target(),
    ]);
    let mut pages = sourced_arrays(1);
    super::page_arrays_rig::frame(&rig, false, |owner| {
        pages
            .begin(owner, |_settled| request(&[4]), &rig.targets)
            .unwrap();
        let source = PageWrite {
            target: "page source",
            layer: 0,
            mip: 0,
        };
        pages
            .record(
                owner.clone(),
                super::PageWork::Source(4),
                &[source],
                &rig.targets,
            )
            .unwrap();
        rig.stage_write(owner, source);
    });
    assert_eq!(inspect(&rig, &mut pages, &[4]).sources(), &[(4, 0)]);
    write_source(&rig, &mut pages, 4);
    super::page_arrays_rig::frame(&rig, false, |owner| {
        pages
            .begin(owner, |_settled| request(&[]), &rig.targets)
            .unwrap();
        let page = PageWrite {
            target: "frame start kept",
            layer: 0,
            mip: 0,
        };
        pages
            .record(
                owner.clone(),
                super::PageWork::Page(4),
                &[page],
                &rig.targets,
            )
            .unwrap();
        rig.stage_write(owner, page);
    });
    let retry = inspect(&rig, &mut pages, &[]);
    assert_eq!(retry.pages(), &[(4, 0, Some(0))]);
    assert!(retry.sources().is_empty());
}

#[test]
fn same_backing_keeps_state_and_changed_backing_drops_it() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut pages = arrays(1);
    write_page(&rig, &mut pages, 8);
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(8, 0)]);
    let same = super::GameTargets::new(rig.store.clone());
    super::page_arrays_rig::frame(&rig, false, |owner| {
        assert_eq!(
            pages
                .begin(owner, |_settled| { request(&[]) }, &same)
                .unwrap()
                .published(),
            &[(8, 0)]
        );
    });
    let other = Rig::new(&[super::test_rig::kept_target()]);
    assert!(inspect(&other, &mut pages, &[8]).published().is_empty());
}

#[test]
fn target_validation_reports_unknown_nonpersistent_and_small_targets() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let desc = |name, slots| PageArraysDescription {
        page_slots: slots,
        page_targets: vec![name],
        source_layers: 0,
        source_targets: Vec::new(),
        requirement_targets: Vec::new(),
    };
    let unknown = Rig::new(&[super::test_rig::kept_target()]);
    assert_validation_error(
        &unknown,
        desc("unknown page", 1),
        super::PageArraysError::UnknownTarget("unknown page"),
    );
    let transient = Rig::new(&[super::TargetDeclaration::new(
        "transient",
        wgpu::TextureFormat::Rgba8Unorm,
        super::TargetExtent::Fixed([4, 4]),
    )]);
    assert_validation_error(
        &transient,
        desc("transient", 1),
        super::PageArraysError::NotPersistent("transient"),
    );
    let small = Rig::new(&[super::TargetDeclaration::new(
        "small",
        wgpu::TextureFormat::Rgba8Unorm,
        super::TargetExtent::Fixed([4, 4]),
    )
    .persistent()]);
    assert_validation_error(
        &small,
        desc("small", 2),
        super::PageArraysError::TooFewLayers("small"),
    );
}

#[test]
fn source_targets_report_unknown_nonpersistent_and_small_errors() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let kept = super::test_rig::kept_target();
    let unknown = Rig::new(std::slice::from_ref(&kept));
    assert_validation_error(
        &unknown,
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec!["frame start kept"],
            source_layers: 1,
            source_targets: vec!["unknown source"],
            requirement_targets: Vec::new(),
        },
        super::PageArraysError::UnknownTarget("unknown source"),
    );
    let transient = super::TargetDeclaration::new(
        "transient source",
        wgpu::TextureFormat::Rgba8Unorm,
        super::TargetExtent::Fixed([4, 4]),
    );
    let nonpersistent = Rig::new(&[kept.clone(), transient]);
    assert_validation_error(
        &nonpersistent,
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec!["frame start kept"],
            source_layers: 1,
            source_targets: vec!["transient source"],
            requirement_targets: Vec::new(),
        },
        super::PageArraysError::NotPersistent("transient source"),
    );
    let small = Rig::new(&[kept, super::test_rig::source_target()]);
    assert_validation_error(
        &small,
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec!["frame start kept"],
            source_layers: 2,
            source_targets: vec!["page source"],
            requirement_targets: Vec::new(),
        },
        super::PageArraysError::TooFewLayers("page source"),
    );
}

#[test]
fn requirement_targets_report_unknown_and_nonpersistent_errors() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let unknown = Rig::new(&[super::test_rig::kept_target()]);
    assert_validation_error(
        &unknown,
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec!["frame start kept"],
            source_layers: 0,
            source_targets: Vec::new(),
            requirement_targets: vec!["unknown requirement"],
        },
        super::PageArraysError::UnknownTarget("unknown requirement"),
    );
    let transient = super::TargetDeclaration::new(
        "transient requirement",
        wgpu::TextureFormat::Rgba8Unorm,
        super::TargetExtent::Fixed([4, 4]),
    );
    let rig = Rig::new(&[super::test_rig::kept_target(), transient]);
    assert_validation_error(
        &rig,
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec!["frame start kept"],
            source_layers: 0,
            source_targets: Vec::new(),
            requirement_targets: vec!["transient requirement"],
        },
        super::PageArraysError::NotPersistent("transient requirement"),
    );
}

fn route_targets() -> (crate::device::GpuContext, &'static str, super::GameTargets) {
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let name = "page route target";
    let texture = context.device().create_texture(&wgpu::TextureDescriptor {
        label: Some(name),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = worldrunner_render_post::AttachmentView::new(
        worldrunner_render_post::ResourceRef::new(name),
        &texture,
    )
    .unwrap();
    let borrowed = view.clone();
    let route = super::targets::RouteViews::new(move |target: &str| {
        (target == name).then(|| borrowed.clone())
    });
    let declaration = super::TargetDeclaration::new(
        name,
        wgpu::TextureFormat::Rgba8Unorm,
        super::TargetExtent::Fixed([4, 4]),
    )
    .persistent();
    let declarations = [super::test_rig::kept_target(), declaration];
    let store = std::sync::Arc::new(super::TargetStore::build_with_route(
        context.device(),
        None,
        &declarations,
        [4, 4],
        &[name],
        Some(&route),
    ));
    (context, name, super::GameTargets::new(store))
}

#[test]
fn route_targets_are_refused_for_page_sources_and_requirements() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, name, targets) = route_targets();
    let descriptions = [
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec![name],
            source_layers: 0,
            source_targets: Vec::new(),
            requirement_targets: Vec::new(),
        },
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec!["frame start kept"],
            source_layers: 1,
            source_targets: vec![name],
            requirement_targets: Vec::new(),
        },
        PageArraysDescription {
            page_slots: 1,
            page_targets: vec!["frame start kept"],
            source_layers: 0,
            source_targets: Vec::new(),
            requirement_targets: vec![name],
        },
    ];
    for description in descriptions {
        let mut pages = PageArrays::new(description);
        let mut result = None;
        context
            .submission()
            .prepare(context.device(), |_, owner| {
                result = Some(pages.begin(owner, |_settled| request(&[1]), &targets));
                Ok::<_, worldrunner_render_post::FrameError>(())
            })
            .unwrap()
            .cancel();
        assert_eq!(
            result.unwrap(),
            Err(super::PageArraysError::RouteTarget(name))
        );
    }
}
