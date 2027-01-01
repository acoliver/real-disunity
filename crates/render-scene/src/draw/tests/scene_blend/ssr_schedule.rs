use super::*;
use crate::compositor::{
    ColorDepth, FrameInput, FrameRenderer, PassPlan, PrefixScene, prepare_stock_scene,
};
use crate::scene_metadata::EXECUTED_PASSES;
use worldrunner_render_plan::SceneSsr;
use worldrunner_render_post::{
    AttachmentLoad, AttachmentView, BorrowedFeature, DrawContext, FeatureDeclaration, FrameState,
    PassDeclaration, PassSlot, PreparedFeature, ResourceRef, ToneMap,
};

fn ssr_scene(surfaces: &[Surface]) -> RenderScene {
    let base = fixture(surfaces, false);
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: Some(
            base.effects()
                .unwrap()
                .clone()
                .with_ssr(SceneSsr {
                    enabled: true,
                    ..Default::default()
                })
                .unwrap(),
        ),
    })
    .unwrap()
}

fn renderer(context: &GpuContext, scene: &RenderScene) -> FrameRenderer {
    FrameRenderer::hdr(
        context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap()
}

struct CallerAlpha;
impl PreparedFeature for CallerAlpha {
    fn prepare(
        &mut self,
        _: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        Ok(())
    }
    fn draw(
        &self,
        context: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        crate::scene_metadata::record_pass(context.slot);
        worldrunner_render_post::DrawRecord::none()
    }
}

#[test]
fn ssr_blend_caller_alpha_keeps_main_final_depth_and_late_resolve() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = ssr_scene(&[opaque(BLUE, 0)]);
    let mut renderer = renderer(&context, &scene);
    let color_id = ResourceRef::new("scene color");
    let depth_id = ResourceRef::new("scene depth");
    let color = AttachmentView::new(color_id, renderer.targets().scene().texture()).unwrap();
    let depth = AttachmentView::new(depth_id, renderer.targets().depth().texture()).unwrap();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    EXECUTED_PASSES.with_borrow_mut(Vec::clear);
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let mut stock = prepare_stock_scene(
        &mut renderer,
        context.device(),
        &mut encoder,
        PrefixScene {
            gpu: &mut gpu,
            pipelines: &pipelines,
        },
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        FrameUniform::new(&view(overhead_pose(), TARGET), scene.effects()).unwrap(),
    )
    .unwrap();
    let plan = stock.plan();
    let (mut passes, views) = (plan.entries.declared().into_owned(), plan.views.to_vec());
    let mut alpha = PassDeclaration::new(PassSlot::TransparentAlpha);
    let mut alpha_color = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::Opaque)
        .unwrap()
        .color
        .clone()
        .unwrap();
    alpha_color.load = AttachmentLoad::Load;
    alpha.color = Some(alpha_color);
    let mut declaration = FeatureDeclaration::new(alpha.slot);
    declaration.passes[0].color_format = Some(color.texture().format());
    passes.push(alpha);
    let (stock_declaration, uniform) = (stock.declaration(), stock.frame());
    let offscreen = stock.take_offscreen_operations();
    let mut features = [
        BorrowedFeature {
            declaration: stock_declaration,
            prepared: &mut stock,
        },
        BorrowedFeature {
            declaration,
            prepared: &mut CallerAlpha,
        },
    ];
    renderer
        .encode_frame(
            context.device(),
            &mut encoder,
            PassPlan {
                passes: &passes,
                views: &views,
            },
            offscreen.as_deref(),
            &mut features,
            FrameInput {
                uniform,
                shadow: None,
            },
        )
        .unwrap();
    encoder.finish().submit().unwrap();
    assert_eq!(
        resolves_and_alpha(),
        [
            PassSlot::TransparentAlpha,
            PassSlot::ScreenSpaceAfterTransparent
        ]
    );
    assert!(renderer.post_water_depth().is_some());
    assert!(
        renderer.snapshots.as_ref().unwrap()[0]
            .before_alpha
            .is_none()
    );
}

fn resolves_and_alpha() -> Vec<PassSlot> {
    EXECUTED_PASSES.with_borrow_mut(|passes| {
        std::mem::take(passes)
            .into_iter()
            .filter(|slot| {
                matches!(
                    slot,
                    PassSlot::ReflectionResolve
                        | PassSlot::ScreenSpaceAfterTransparent
                        | PassSlot::TransparentAlpha
                )
            })
            .collect()
    })
}

#[test]
fn ssr_blend_removing_last_and_adding_first_switches_schedule_without_rebuilding_pipelines() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = ssr_scene(&[opaque(BLUE, 0), blend(RED, 1_000, SceneBlendKind::Straight)]);
    let mut renderer = renderer(&context, &scene);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let pane = gpu
        .instance_handles()
        .find(|&handle| gpu.instance(handle).unwrap().0.material() == MaterialHandle::from_raw(1))
        .unwrap();
    let object = gpu.instance(pane).unwrap().0;
    EXECUTED_PASSES.with_borrow_mut(Vec::clear);
    let mut render = |gpu: &mut SceneGpu| {
        super::regressions::encode_retained(&context, &scene, &mut renderer, &pipelines, gpu);
        let stats = renderer
            .ssao
            .as_ref()
            .unwrap()
            .geometry
            .forward
            .as_ref()
            .unwrap()
            .0
            .object_runtime_stats();
        let ssr = renderer.ssr.as_ref().unwrap().test_resolve_pipeline();
        (resolves_and_alpha(), (stats.pipelines_built, ssr))
    };
    let (early, builds) = render(&mut gpu);
    assert_eq!(
        early,
        [PassSlot::ReflectionResolve, PassSlot::TransparentAlpha]
    );
    gpu.remove_instance(pane).unwrap();
    assert_eq!(
        render(&mut gpu),
        (vec![PassSlot::ScreenSpaceAfterTransparent], builds.clone())
    );
    gpu.add_instance(object, true).unwrap();
    assert_eq!(render(&mut gpu), (early, builds));
}

#[derive(Clone, Copy)]
enum CallerOutput {
    SceneColor,
    RadianceCopy,
    SceneDepth,
}

fn caller_pass(
    context: &GpuContext,
    slot: PassSlot,
    output: CallerOutput,
    passes: &[PassDeclaration],
    views: &mut Vec<AttachmentView>,
) -> (PassDeclaration, FeatureDeclaration) {
    let opaque = passes.iter().find(|p| p.slot == PassSlot::Opaque).unwrap();
    let mut caller = PassDeclaration::new(slot);
    if let Some(game) = &mut caller.game {
        game.state = Some(FrameState::OverSnapshots);
    }
    let mut declaration = FeatureDeclaration::new(slot);
    let feature = &mut declaration.passes[0];
    match output {
        CallerOutput::SceneColor => {
            caller.color = opaque.color.clone();
            let color = caller.color.as_mut().unwrap();
            color.load = AttachmentLoad::Load;
            feature.color_format = Some(color.format);
        }
        CallerOutput::RadianceCopy => {
            let target = worldrunner_render_post::color_texture(
                context.device(),
                "radiance copy",
                [TARGET; 2],
                SCENE_FORMAT,
            );
            let view = AttachmentView::new(ResourceRef::new("radiance copy"), &target).unwrap();
            caller.color = Some(crate::compositor::attachment(view.resource(), &view, false));
            views.push(view);
            feature.color_format = Some(SCENE_FORMAT);
            feature.reads.push(ResourceRef::new(
                worldrunner_render_post::REFLECTION_RADIANCE,
            ));
        }
        CallerOutput::SceneDepth => {
            caller.depth = opaque.depth.clone();
            let depth = caller.depth.as_mut().unwrap();
            depth.load = AttachmentLoad::Load;
            assert!(!depth.read_only);
            feature.depth_format = Some(depth.format);
        }
    }
    (caller, declaration)
}

fn encode_with_caller(
    context: &GpuContext,
    slot: PassSlot,
    output: CallerOutput,
) -> Result<(), worldrunner_render_post::FrameError> {
    let scene = ssr_scene(&[opaque(BLUE, 0), blend(RED, 1_000, SceneBlendKind::Straight)]);
    let mut renderer = renderer(context, &scene);
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        renderer.targets().depth().texture(),
    )
    .unwrap();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let mut stock = prepare_stock_scene(
        &mut renderer,
        context.device(),
        &mut encoder,
        PrefixScene {
            gpu: &mut gpu,
            pipelines: &pipelines,
        },
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        FrameUniform::new(&view(overhead_pose(), TARGET), scene.effects()).unwrap(),
    )
    .unwrap();
    let plan = stock.plan();
    let (mut passes, mut views) = (plan.entries.declared().into_owned(), plan.views.to_vec());
    let (caller, declaration) = caller_pass(context, slot, output, &passes, &mut views);
    passes.push(caller);
    let (stock_declaration, uniform) = (stock.declaration(), stock.frame());
    let result = renderer.encode_frame(
        context.device(),
        &mut encoder,
        PassPlan {
            passes: &passes,
            views: &views,
        },
        None,
        &mut [
            BorrowedFeature {
                declaration: stock_declaration,
                prepared: &mut stock,
            },
            BorrowedFeature {
                declaration,
                prepared: &mut CallerAlpha,
            },
        ],
        FrameInput {
            uniform,
            shadow: None,
        },
    );
    if result.is_ok() {
        encoder.finish().submit().unwrap();
    } else {
        encoder.finish().cancel();
    }
    result
}

#[test]
fn ssr_blend_frozen_plan_accepts_a_caller_after_transparency() {
    let _session = crate::test_support::SceneTestSession::acquire();
    EXECUTED_PASSES.with_borrow_mut(Vec::clear);
    encode_with_caller(
        &context(),
        PassSlot::ScreenSpaceAfterTransparent,
        CallerOutput::SceneColor,
    )
    .unwrap();
    assert_eq!(
        resolves_and_alpha(),
        [
            PassSlot::ReflectionResolve,
            PassSlot::TransparentAlpha,
            PassSlot::ScreenSpaceAfterTransparent
        ]
    );
}

#[test]
fn ssr_blend_frozen_plan_allows_a_colour_only_writer_after_alpha() {
    use worldrunner_render_post::{GameFeatureId, GamePassId};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let writer = PassSlot::Game(GamePassId {
        feature: GameFeatureId::new("ssr-schedule"),
        pass: "snapshot-overlay",
        index: 0,
    });
    encode_with_caller(&context, writer, CallerOutput::SceneColor).unwrap();
    crate::compositor::plan_trace::move_after_stock_alpha(writer);
    assert_recorded_after(
        writer,
        worldrunner_render_post::PassEntry::STOCK_MESH_ALPHA,
        || {
            encode_with_caller(&context, writer, CallerOutput::SceneColor).unwrap();
        },
    );
}

#[test]
fn ssr_blend_frozen_plan_accepts_caller_radiance_sampling_into_its_own_target() {
    let _session = crate::test_support::SceneTestSession::acquire();
    EXECUTED_PASSES.with_borrow_mut(Vec::clear);
    encode_with_caller(
        &context(),
        PassSlot::ScreenSpaceAfterTransparent,
        CallerOutput::RadianceCopy,
    )
    .unwrap();
    assert_eq!(
        resolves_and_alpha(),
        [
            PassSlot::ReflectionResolve,
            PassSlot::TransparentAlpha,
            PassSlot::ScreenSpaceAfterTransparent
        ]
    );
}

#[test]
fn ssr_blend_frozen_plan_allows_a_game_depth_writer_after_snapshot() {
    use worldrunner_render_post::{GameFeatureId, GamePassId, PassEntry};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let writer = PassSlot::Game(GamePassId {
        feature: GameFeatureId::new("ssr-schedule"),
        pass: "snapshot-overlay",
        index: 0,
    });
    encode_with_caller(&context, writer, CallerOutput::SceneDepth).unwrap();
    let snapshot = PassEntry::new(PassSlot::BeforeAlphaDepth);
    crate::compositor::plan_trace::move_after(writer, snapshot);
    assert_recorded_after(writer, snapshot, || {
        encode_with_caller(&context, writer, CallerOutput::SceneDepth).unwrap();
    });
}

fn assert_recorded_after(
    later: PassSlot,
    earlier: worldrunner_render_post::PassEntry,
    run: impl FnOnce(),
) {
    use worldrunner_render_post::entry_observation::{Recording, observe};
    let observed = observe(run);
    let position = |entry| {
        observed
            .recordings
            .iter()
            .position(|record| record.recording == Recording::Entry(entry))
            .unwrap()
    };
    assert!(position(worldrunner_render_post::PassEntry::new(later)) > position(earlier));
}

#[test]
fn ssr_blend_opaque_configuration_fits_the_main_budget_boundary() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (renderer, budget) = at_opaque_budget(&context);
    assert_eq!(
        renderer.resident_bytes(&context.device().limits()).unwrap(),
        budget
    );
}

fn at_opaque_budget(context: &GpuContext) -> (crate::compositor::ConfiguredFrameRenderer, u64) {
    use crate::compositor::{ConfiguredFrameRenderer, RendererConfiguration};
    use worldrunner_render_gpu::configuration::AllocationBudget;
    let mut settings = RendererConfiguration::new([TARGET; 2], COLOR_FORMAT, ToneMap::Reinhard);
    settings.ssr = Some(SceneSsr {
        enabled: true,
        ..Default::default()
    });
    let limits = context.device().limits();
    let inventory = settings.allocations();
    assert!(!format!("{inventory:?}").contains("reflection depth before mesh alpha"));
    let probe =
        ConfiguredFrameRenderer::new(context, settings.clone(), AllocationBudget(u64::MAX / 2))
            .unwrap();
    let budget = probe.resident_bytes(&limits).unwrap();
    assert_eq!(budget, 729_600, "opaque SSR allocation total on hub/main");
    let renderer =
        ConfiguredFrameRenderer::new(context, settings, AllocationBudget(budget)).unwrap();
    (renderer, budget)
}

fn configured_attachments(
    frame: &crate::compositor::ConfiguredFrameRenderer,
) -> [AttachmentView; 2] {
    [
        AttachmentView::new(
            ResourceRef::new("scene color"),
            frame.targets().scene().texture(),
        )
        .unwrap(),
        AttachmentView::new(
            ResourceRef::new("scene depth"),
            frame.targets().depth().texture(),
        )
        .unwrap(),
    ]
}

#[test]
fn ssr_blend_configured_encoding_requires_mesh_alpha() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut frame, _) = at_opaque_budget(&context);
    let scene = ssr_scene(&[opaque(BLUE, 0), blend(RED, 1_000, SceneBlendKind::Straight)]);
    let [color, depth] = configured_attachments(&frame);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    assert!(gpu.drawn_pair_memo_is_cold());
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let result = frame.encoding().encode_scene(
        context.device(),
        &mut encoder,
        PrefixScene {
            gpu: &mut gpu,
            pipelines: &pipelines,
        },
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        FrameUniform::new(&view(overhead_pose(), TARGET), scene.effects()).unwrap(),
    );
    encoder.finish().cancel();
    let error = result.expect_err("configured encoding accepted an undeclared alpha capability");
    assert_eq!(
        error,
        worldrunner_render_post::FrameError::MeshAlphaNotConfigured
    );
    assert!(
        gpu.drawn_pair_memo_is_cold(),
        "refusal populated the draw-pair memo"
    );
}

#[test]
fn configured_mesh_alpha_is_charged_before_any_scene() {
    use crate::compositor::ConfiguredFrameRenderer;
    use worldrunner_render_gpu::configuration::{AllocationBudget, ConfigurationError};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (opaque_renderer, budget) = at_opaque_budget(&context);
    let mut settings = opaque_renderer.configuration().clone();
    settings.mesh_alpha = true;
    let required = budget + u64::from(TARGET).pow(2) * 4 * 3;
    assert!(matches!(
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(budget)),
        Err(ConfigurationError::Budget { required: r, budget: b }) if (r, b) == (required, budget)
    ));
}

#[test]
fn ssr_blend_pending_frame_excludes_disabling_mesh_alpha_until_submit() {
    use crate::compositor::ConfiguredFrameRenderer;
    use worldrunner_render_gpu::{
        configuration::{AllocationBudget, ConfigurationError},
        submission::SubmitError,
    };
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (opaque_renderer, _) = at_opaque_budget(&context);
    let mut settings = opaque_renderer.configuration().clone();
    settings.mesh_alpha = true;
    let mut frame =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(u64::MAX / 2))
            .unwrap();
    let [color, depth] = configured_attachments(&frame);
    let scene = ssr_scene(&[opaque(BLUE, 0), blend(RED, 1_000, SceneBlendKind::Straight)]);
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    frame
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            FrameUniform::new(&view(overhead_pose(), TARGET), scene.effects()).unwrap(),
        )
        .unwrap();
    let pending = encoder.finish();
    settings.mesh_alpha = false;
    assert!(matches!(
        frame.reconfigure(&context, settings.clone()),
        Err(ConfigurationError::Submission(SubmitError::Busy(_)))
    ));
    assert!(frame.configuration().mesh_alpha);
    pending.submit().unwrap();
    frame.reconfigure(&context, settings).unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert!(!frame.configuration().mesh_alpha);
}

#[test]
fn ssr_blend_rejected_settings_leave_the_live_renderer_usable() {
    use crate::compositor::ConfiguredFrameRenderer;
    use worldrunner_render_gpu::configuration::{AllocationBudget, ConfigurationError};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (opaque_renderer, bytes) = at_opaque_budget(&context);
    let mut settings = opaque_renderer.configuration().clone();
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings.clone(), AllocationBudget(2 * bytes))
            .unwrap();
    let before = renderer.generation();
    settings.mesh_alpha = true;
    let required = 2 * bytes + u64::from(TARGET).pow(2) * 4 * 3;
    for _ in 0..2 {
        assert!(matches!(renderer.reconfigure(&context, settings.clone()),
            Err(ConfigurationError::Budget { required: r, budget: b }) if (r, b) == (required, 2 * bytes)));
        assert_eq!(renderer.generation(), before);
        assert!(!renderer.configuration().mesh_alpha);
    }
    settings.mesh_alpha = false;
    renderer.reconfigure(&context, settings).unwrap();
    assert_eq!(renderer.generation(), before + 1);
}

mod refusal;

mod retirement;
