//! A public stock-prefix contribution cannot read snapshots produced by the suffix.
use super::{Contribution, Frame, callers::Probe, fixture::view, unwrap_preparation};
use std::{cell::RefCell, rc::Rc};
use worldrunner_render_post::{BorrowedFeature, FrameError, ResourceRef};
use worldrunner_render_scene::compositor::{PrefixContribution, PrefixScene};

/// A pass of the stock depth prefix cannot read the frame's snapshots: the prefix completes the
/// depth and normals before the frame that writes the snapshots is planned, so a read of one is
/// refused by the snapshot's name, the post-water depth and its device depth included.
#[test]
fn gpu_a_prefix_contribution_that_reads_a_frame_snapshot_is_refused_by_its_name() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for name in [
        "opaque snapshot color",
        "opaque snapshot depth",
        "opaque snapshot device depth",
        "post-water depth",
        "post-water device depth",
    ] {
        let mut frame = Frame::new();
        let device = frame.context.device().clone();
        let contribution = Contribution::new(&device);
        let completed = Rc::new(RefCell::new(Vec::new()));
        let mut reader = Probe {
            reads: ResourceRef::new(name),
            completed: completed.clone(),
        };
        let refused = frame
            .context
            .submission()
            .clone()
            .prepare(&device, |encoder, _| {
                let uniform = frame.uniform(&view(0));
                let prefix = frame.renderer.stock_depth_prefix(
                    &device,
                    PrefixScene {
                        gpu: &mut frame.gpu,
                        pipelines: &frame.pipelines,
                    },
                )?;
                prefix.encode(
                    &mut frame.renderer,
                    &device,
                    encoder,
                    PrefixScene {
                        gpu: &mut frame.gpu,
                        pipelines: &frame.pipelines,
                    },
                    uniform,
                    PrefixContribution {
                        plan: &contribution.plan(),
                        features: &mut [BorrowedFeature {
                            declaration: reader.declaration(&contribution.target),
                            prepared: &mut reader,
                        }],
                    },
                )
            })
            .map_err(unwrap_preparation)
            .expect_err("a snapshot read in the prefix is refused");
        assert_eq!(
            refused,
            FrameError::MissingProducer(ResourceRef::new(name)),
            "{name}"
        );
        assert!(completed.borrow().is_empty(), "{name}");
    }
}

#[test]
fn gpu_stock_prefix_refuses_a_contribution_with_authored_program_work() {
    use worldrunner_render_post::contracts::{
        RasterId, ResourceLifetime, ResourceRegistry, TypedOperation, TypedWork,
    };
    use worldrunner_render_post::{
        AuthoredEntry, FrameEntries, FramePlan, PassEntry, PassSlot, ProgramImports, StageId,
    };

    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut frame = Frame::new();
    let device = frame.context.device().clone();
    let prefix = frame
        .renderer
        .stock_depth_prefix(
            &device,
            PrefixScene {
                gpu: &mut frame.gpu,
                pipelines: &frame.pipelines,
            },
        )
        .unwrap();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("authored prefix upload destination"),
        size: 4,
        usage: wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut registry = ResourceRegistry::default();
    let key = registry
        .import_buffer(&buffer, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let upload = TypedOperation::new(
        RasterId::new(StageId::new("prefix upload", 0), 0),
        TypedWork::Upload {
            destination: registry.buffer_view(key, 0..4, 0).unwrap(),
            bytes: vec![1, 2, 3, 4],
        },
    );
    let entry = AuthoredEntry::Program {
        entry: PassEntry::new(PassSlot::GameProgram),
        operation: &upload,
    };
    let contribution = FramePlan {
        entries: FrameEntries::Mixed {
            entries: &[entry],
            imports: ProgramImports {
                registry: &registry,
                original_packet: None,
                final_reads: &[],
            },
        },
        views: &[],
        requested: &[],
        operations: &[],
    };
    let authority = frame.context.submission().clone();
    let serial = authority.submitted_serial();
    let uniform = frame.uniform(&view(0));
    let mut recording = authority.begin(&device).unwrap();
    let result = prefix.encode(
        &mut frame.renderer,
        &device,
        &mut recording,
        PrefixScene {
            gpu: &mut frame.gpu,
            pipelines: &frame.pipelines,
        },
        uniform,
        PrefixContribution {
            plan: &contribution,
            features: &mut [],
        },
    );
    recording.finish().cancel();
    assert_eq!(
        result,
        Err(FrameError::UnsupportedEffect(
            "native work in a geometry prefix"
        )),
        "a prefix must refuse the authored upload rather than succeed without it"
    );
    assert_eq!(authority.submitted_serial(), serial);
}
