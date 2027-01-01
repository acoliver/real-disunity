//! Game-pass sources keep their entries and lifecycle callbacks in separately submitted prefixes.
use super::fixture::{self, Rig};
use super::lighting::ssao;
use super::prefix::{OUTSIDE, perspective};
use super::shadowed::{capture_fit, effects_with, shadowed};
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, GameFeatureId, GamePassId, GraphError, PrepareContext,
    PreparedAccess, PreparedCommands, PreparedRefusal, PreparedWrite, ResourceRef,
};
use worldrunner_render_scene::compositor::{
    ColorDepth, ColorOutput, GameBuild, GameFeatureFactory, GameFramePlan, GamePassSource,
    GamePassSpec, GamePasses, GamePlanView, GamePlannedPass, ReadyDraw, RecordedPass,
    TargetDeclaration, TargetExtent,
};
use worldrunner_render_scene::shadows::sdsm::HostFrame;
use worldrunner_render_scene::test_support::SceneTestSession;

use worldrunner_render_scene::wgpu;

const NAME: &str = "source.split";
const PREFIX_ID: GamePassId = GamePassId {
    feature: GameFeatureId::new("source-split"),
    pass: "prefix",
    index: 0,
};
const PREFIX_ENTRY: worldrunner_render_post::PassEntry =
    worldrunner_render_post::PassEntry::new(worldrunner_render_post::PassSlot::Game(PREFIX_ID));
const FRAME_ENTRY: worldrunner_render_post::PassEntry = worldrunner_render_post::PassEntry::new(
    worldrunner_render_post::PassSlot::Game(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("source-split"),
        pass: "frame",
        index: 0,
    }),
);

type Shared = Arc<Mutex<Seen>>;

#[derive(Default)]
struct Seen {
    prefix_plans: Vec<GameFramePlan>,
    frame_plans: usize,
    prefix_finishes: Vec<Vec<RecordedPass>>,
    frame_finishes: Vec<Vec<RecordedPass>>,
    prefix_prepares: usize,
    frame_prepares: usize,
    prefix_publications: Vec<Publications>,
    frame_publications: Vec<Publications>,
    invalid_prefix: bool,
}

struct SplitFactory(Shared);

impl GameFeatureFactory for SplitFactory {
    fn name(&self) -> &'static str {
        NAME
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(build.game_pass_source(FrameSource(self.0.clone())))
    }

    fn build_depth_prefix(
        &self,
        build: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(build.game_pass_source(PrefixSource(self.0.clone()))))
    }
}

struct PrefixSource(Shared);

impl GamePassSource for PrefixSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        let mut seen = self.0.lock().unwrap();
        let id = worldrunner_render_post::GamePassId {
            feature: worldrunner_render_post::GameFeatureId::new("source-split"),
            pass: "prefix",
            index: 0,
        };
        let plan = GameFramePlan {
            passes: vec![GamePlannedPass::Draw {
                spec: (if seen.invalid_prefix {
                    GamePassSpec::new(id).at(worldrunner_render_post::FrameState::Final)
                } else {
                    GamePassSpec::new(id)
                })
                .writing([ColorOutput::Prepass(
                    worldrunner_render_scene::frame::metadata::FrameProduct::normals().resource(),
                )]),
                allow_empty: true,
            }],
            ..GameFramePlan::default()
        };
        seen.prefix_plans.push(plan.clone());
        Ok(plan)
    }

    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.0.lock().unwrap().prefix_prepares += 1;
        Ok(Vec::new())
    }

    fn finish(&mut self, context: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        let mut seen = self.0.lock().unwrap();
        seen.prefix_finishes.push(records.to_vec());
        seen.prefix_publications.push(context.publications());
    }
}

struct FrameSource(Shared);

impl GamePassSource for FrameSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        self.0.lock().unwrap().frame_plans += 1;
        Ok(GameFramePlan {
            passes: vec![GamePlannedPass::Draw {
                spec: GamePassSpec::new(worldrunner_render_post::GamePassId {
                    feature: worldrunner_render_post::GameFeatureId::new("source-split"),
                    pass: "frame",
                    index: 0,
                })
                .at(worldrunner_render_post::FrameState::Final)
                .writing([ColorOutput::Frame]),
                allow_empty: true,
            }],
            ..GameFramePlan::default()
        })
    }

    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.0.lock().unwrap().frame_prepares += 1;
        Ok(Vec::new())
    }

    fn finish(&mut self, context: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        let mut seen = self.0.lock().unwrap();
        seen.frame_finishes.push(records.to_vec());
        seen.frame_publications.push(context.publications());
    }
}

fn rig(seen: Shared) -> Rig {
    let factory = Arc::new(SplitFactory(seen));
    let source = fixture::quad_scene();
    let scene = source
        .with_objects_and_effects(
            source.geometry().objects().to_vec(),
            Some(effects_with(Some(ssao()))),
        )
        .unwrap();
    Rig::with_ssao_view(&scene, (fixture::SIZE, perspective()), ssao(), |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    })
}

#[test]
fn separately_submitted_prefix_and_frame_finish_only_their_own_entries() {
    let _session = SceneTestSession::acquire();
    let seen = Shared::default();
    let (mut rig, mut scene) =
        shadowed(GamePasses::new().with(Arc::new(SplitFactory(seen.clone()))));
    capture_fit(&mut rig, &mut scene, 0);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.prefix_finishes.len(), 1);
    assert_eq!(seen.frame_finishes.len(), 1);
    assert_eq!(
        seen.prefix_finishes[0],
        [RecordedPass {
            entry: PREFIX_ENTRY,
            draws: 0
        }]
    );
    assert_eq!(
        seen.frame_finishes[0],
        [RecordedPass {
            entry: FRAME_ENTRY,
            draws: 0
        }]
    );
    assert_eq!(
        (
            submitted_count(&seen.prefix_publications),
            submitted_count(&seen.frame_publications)
        ),
        (1, 1)
    );
    assert_eq!((seen.prefix_prepares, seen.frame_prepares), (1, 1));
    assert_eq!(seen.prefix_plans.len(), 2);
    assert_eq!(seen.frame_plans, 1);
}

#[test]
fn split_source_replans_the_same_prefix_plan() {
    let _session = SceneTestSession::acquire();
    let seen = Shared::default();
    let (mut rig, mut scene) =
        shadowed(GamePasses::new().with(Arc::new(SplitFactory(seen.clone()))));
    capture_fit(&mut rig, &mut scene, 0);
    let plans = &seen.lock().unwrap().prefix_plans;
    assert_eq!(plans.len(), 2);
    assert_eq!(plans[0].passes, plans[1].passes);
    assert_eq!(plans[0].prepared_reads, plans[1].prepared_reads);
    assert_eq!(plans[0].prepared_writes, plans[1].prepared_writes);
}

#[test]
fn empty_ordinary_source_is_prepared_and_finished_separately() {
    let _session = SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(EmptySeen::default()));
    let (mut rig, mut scene) =
        shadowed(GamePasses::new().with(Arc::new(EmptyFactory(seen.clone()))));
    capture_fit(&mut rig, &mut scene, 0);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.prefix_plans, 2);
    assert_eq!(seen.frame_plans, 1);
    assert_eq!(
        (
            seen.prefix_prepares,
            seen.prefix_finishes,
            submitted_count(&seen.prefix_publications)
        ),
        (1, 1, 1)
    );
    assert!(seen.prefix_records[0].is_empty());
    assert_eq!(
        (
            seen.frame_prepares,
            seen.frame_finishes,
            submitted_count(&seen.frame_publications)
        ),
        (1, 1, 1)
    );
    assert!(seen.frame_records[0].is_empty());
}

#[test]
fn a_prefix_source_cannot_plan_a_frame_pass_and_the_next_frame_runs() {
    let _session = SceneTestSession::acquire();
    let seen = Shared::default();
    seen.lock().unwrap().invalid_prefix = true;
    let mut rig = rig(seen.clone());
    assert_eq!(
        rig.render().unwrap_err(),
        FrameError::from(GraphError::StateInPrefix(PREFIX_ID))
    );
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.prefix_plans.len(), 1);
        assert_eq!(seen.prefix_prepares, 0);
        assert_eq!(seen.frame_plans, 1);
        assert!(seen.prefix_finishes.is_empty());
        assert_eq!(submitted_count(&seen.prefix_publications), 0);
        assert_eq!(seen.frame_prepares, 0);
        assert!(seen.frame_finishes.is_empty());
        assert_eq!(submitted_count(&seen.frame_publications), 0);
    }
    seen.lock().unwrap().invalid_prefix = false;
    let image = rig.render().unwrap();
    assert_eq!(Rig::pixel(&image, OUTSIDE.0, OUTSIDE.1), [0, 0, 0, 255]);
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.prefix_plans.len(),
        2,
        "one plan on refusal and one on the successful whole-frame retry"
    );
    assert_eq!(seen.frame_plans, 2);
    assert_eq!(
        (seen.prefix_finishes.len(), seen.frame_finishes.len()),
        (1, 1)
    );
    assert_eq!(
        (
            submitted_count(&seen.prefix_publications),
            submitted_count(&seen.frame_publications)
        ),
        (1, 1)
    );
}

const TARGET_A: &str = "source.split.prepared.a";
const TARGET_B: &str = "source.split.prepared.b";

#[derive(Default)]
struct PreparedSeen {
    read_previous: bool,
    participating: bool,
    skip_stage: bool,
    output: Option<wgpu::Texture>,
    plans: usize,
    prepares: usize,
    finishes: Vec<Vec<RecordedPass>>,
    publications: Vec<Publications>,
    events: Vec<&'static str>,
}

struct PreparedFactory(Arc<Mutex<PreparedSeen>>);

impl GameFeatureFactory for PreparedFactory {
    fn name(&self) -> &'static str {
        "source.split.prepared"
    }
    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        [TARGET_A, TARGET_B]
            .map(|name| {
                TargetDeclaration::new(
                    name,
                    wgpu::TextureFormat::Rgba8Unorm,
                    TargetExtent::Fixed([4, 4]),
                )
                .persistent()
                .with_usage(wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST)
            })
            .to_vec()
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(build.game_pass_source(EmptyPreparedSource))
    }
    fn build_depth_prefix(
        &self,
        build: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(build.game_pass_source(PreparedSource(self.0.clone()))))
    }
}
struct EmptyPreparedSource;

impl GamePassSource for EmptyPreparedSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan::default())
    }
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        Ok(Vec::new())
    }
}

struct PreparedSource(Arc<Mutex<PreparedSeen>>);

impl GamePassSource for PreparedSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        let mut seen = self.0.lock().unwrap();
        seen.plans += 1;
        seen.events.push("plan");
        let a = ResourceRef::new(TARGET_A);
        let b = ResourceRef::new(TARGET_B);
        Ok(GameFramePlan {
            passes: if seen.participating {
                vec![GamePlannedPass::Draw {
                    spec: GamePassSpec::new(PREFIX_ID).writing([ColorOutput::Target(b)]),
                    allow_empty: true,
                }]
            } else {
                Vec::new()
            },
            prepared_reads: if seen.read_previous {
                vec![a]
            } else {
                Vec::new()
            },
            prepared_writes: if seen.read_previous { vec![b] } else { vec![a] },
        })
    }
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        let (write, read_previous, stage_write) = {
            let mut seen = self.0.lock().unwrap();
            seen.prepares += 1;
            seen.events.push("prepare");
            (
                if seen.read_previous {
                    TARGET_B
                } else {
                    TARGET_A
                },
                seen.read_previous,
                !seen.skip_stage,
            )
        };
        let resource = ResourceRef::new(write);
        let view = context.resource(resource)?.view().clone();
        let texture = context.resource(resource)?.texture().clone();
        self.0.lock().unwrap().output = Some(texture.clone());
        let input = if read_previous {
            Some(
                context
                    .resource(ResourceRef::new(TARGET_A))?
                    .texture()
                    .clone(),
            )
        } else {
            None
        };
        let commands = Box::new(PreparedTransfer {
            input,
            view,
            write: PreparedWrite::layer(&texture, 0, 0),
        });
        let reads = if read_previous {
            vec![ResourceRef::new(TARGET_A)]
        } else {
            Vec::new()
        };
        if stage_write {
            context.record_prepared(
                "source split transfer",
                PreparedAccess {
                    reads: &reads,
                    writes: &[resource],
                },
                commands,
            )?;
        }
        Ok(Vec::new())
    }
    fn finish(&mut self, context: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        let mut seen = self.0.lock().unwrap();
        seen.events.push("finish");
        seen.finishes.push(records.to_vec());
        seen.publications.push(context.publications());
    }
}

struct PreparedTransfer {
    input: Option<wgpu::Texture>,
    view: wgpu::TextureView,
    write: PreparedWrite,
}

impl PreparedCommands for PreparedTransfer {
    fn writes(&self) -> Vec<PreparedWrite> {
        vec![self.write.clone()]
    }
    fn retain(&self, _: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
        Ok(())
    }
    fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
    ) -> Result<(), PreparedRefusal> {
        if let Some(input) = &self.input {
            encoder.push_debug_group(label);
            encoder.copy_texture_to_texture(
                input.as_image_copy(),
                self.write.texture.as_image_copy(),
                input.size(),
            );
            encoder.pop_debug_group();
            return Ok(());
        }
        let color = wgpu::RenderPassColorAttachment {
            view: &self.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.0,
                    g: 1.0,
                    b: 0.0,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        };
        let color_attachments = [Some(color)];
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &color_attachments,
            ..Default::default()
        });
        Ok(())
    }
}

fn fitted_frame_error(
    rig: &mut Rig,
    scene: &mut worldrunner_render_scene::shadows::ShadowedScene,
    frame: u64,
) -> worldrunner_render_scene::shadows::ShadowError {
    let camera = rig.view();
    let targets = rig.renderer.targets();
    let color = worldrunner_render_post::AttachmentView::new(
        ResourceRef::new("scene color"),
        targets.scene().texture(),
    )
    .unwrap();
    let depth = worldrunner_render_post::AttachmentView::new(
        ResourceRef::new("scene depth"),
        targets.depth().texture(),
    )
    .unwrap();
    rig.renderer
        .encoding()
        .render_depth_fitted(
            &rig.context,
            &camera,
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            HostFrame {
                source_frame: Some(frame),
                same_frame_capture: true,
                terms: &[],
            },
            scene,
        )
        .unwrap_err()
}

#[test]
fn empty_prefix_source_prepared_access_reads_only_submitted_contents() {
    let _session = SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(PreparedSeen::default()));
    let (mut capture_rig, mut scene) =
        shadowed(GamePasses::new().with(Arc::new(PreparedFactory(seen.clone()))));
    capture_fit(&mut capture_rig, &mut scene, 0);
    {
        let state = seen.lock().unwrap();
        assert_eq!(
            (
                state.plans,
                state.prepares,
                state.finishes.len(),
                submitted_count(&state.publications)
            ),
            (2, 1, 1, 1)
        );
        assert!(state.finishes[0].is_empty());
    }
    seen.lock().unwrap().read_previous = true;
    capture_fit(&mut capture_rig, &mut scene, 1);
    {
        let state = seen.lock().unwrap();
        assert_eq!(
            (
                state.plans,
                state.prepares,
                state.finishes.len(),
                submitted_count(&state.publications)
            ),
            (4, 2, 2, 2)
        );
        assert!(state.finishes[1].is_empty());
    }

    let output = seen.lock().unwrap().output.clone().unwrap();
    assert_eq!(capture_rig.read(&output), [[0, 255, 0, 255]; 16]);
}

#[test]
fn empty_prefix_prepared_write_refusal_retries_after_the_source_stages_it() {
    let _session = SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(PreparedSeen {
        skip_stage: true,
        ..PreparedSeen::default()
    }));
    let (mut rig, mut scene) =
        shadowed(GamePasses::new().with(Arc::new(PreparedFactory(seen.clone()))));
    let submitted = rig.context.submission().submitted_serial();
    assert!(matches!(
        fitted_frame_error(&mut rig, &mut scene, 0),
        worldrunner_render_scene::shadows::ShadowError::Schedule(
            FrameError::UnstagedWrite(resource)
        ) if resource == ResourceRef::new(TARGET_A)
    ));
    assert_eq!(rig.context.submission().submitted_serial(), submitted + 1);
    {
        let state = seen.lock().unwrap();
        assert_eq!((state.plans, state.prepares), (2, 1));
        assert!(state.finishes.is_empty());
        assert_eq!(submitted_count(&state.publications), 0);
        assert_eq!(state.events, ["plan", "plan", "prepare"]);
    }
    seen.lock().unwrap().skip_stage = false;
    capture_fit(&mut rig, &mut scene, 1);
    let state = seen.lock().unwrap();
    assert_eq!(
        (state.plans, state.prepares, state.finishes.len()),
        (4, 2, 1)
    );
    assert_eq!(submitted_count(&state.publications), 1);
    assert!(state.finishes[0].is_empty());
    assert_eq!(state.events[3..], ["plan", "plan", "prepare", "finish"]);
    assert_eq!(
        rig.read(state.output.as_ref().unwrap()),
        [[0, 255, 0, 255]; 16]
    );
}

#[test]
fn participating_prefix_write_finishes_once_before_completion_replans_target_a() {
    let _session = SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(PreparedSeen {
        participating: true,
        ..PreparedSeen::default()
    }));
    let (mut rig, mut scene) =
        shadowed(GamePasses::new().with(Arc::new(PreparedFactory(seen.clone()))));
    let submitted = rig.context.submission().submitted_serial();
    capture_fit(&mut rig, &mut scene, 0);
    assert!(rig.context.submission().submitted_serial() >= submitted + 2);
    {
        let state = seen.lock().unwrap();
        assert_eq!((state.plans, state.prepares), (2, 1));
        assert_eq!(
            state.finishes,
            [vec![RecordedPass {
                entry: PREFIX_ENTRY,
                draws: 0
            }]]
        );
        assert_eq!(submitted_count(&state.publications), 1);
        assert_eq!(state.events, ["plan", "prepare", "finish", "plan"]);
        assert_eq!(
            rig.read(state.output.as_ref().unwrap()),
            [[0, 255, 0, 255]; 16]
        );
    }
}

#[test]
fn empty_prefix_source_refuses_a_read_before_the_first_write() {
    let _session = SceneTestSession::acquire();
    let missing = Arc::new(Mutex::new(PreparedSeen {
        read_previous: true,
        ..PreparedSeen::default()
    }));
    let mut fresh = Rig::new(&fixture::quad_scene(), fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(PreparedFactory(missing.clone())));
    });
    assert_eq!(
        fresh.render().unwrap_err(),
        FrameError::MissingProducer(ResourceRef::new(TARGET_A))
    );
    let state = missing.lock().unwrap();
    assert_eq!(
        (
            state.prepares,
            state.finishes.len(),
            submitted_count(&state.publications)
        ),
        (0, 0, 0)
    );
}

#[derive(Default)]
struct EmptySeen {
    prefix_plans: usize,
    prefix_prepares: usize,
    prefix_finishes: usize,
    prefix_publications: Vec<Publications>,
    prefix_records: Vec<Vec<RecordedPass>>,
    frame_plans: usize,
    frame_prepares: usize,
    frame_finishes: usize,
    frame_publications: Vec<Publications>,
    frame_records: Vec<Vec<RecordedPass>>,
}

struct EmptyFactory(Arc<Mutex<EmptySeen>>);

impl GameFeatureFactory for EmptyFactory {
    fn name(&self) -> &'static str {
        "source.split.empty"
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(build.game_pass_source(EmptyOrdinary(self.0.clone())))
    }

    fn build_depth_prefix(
        &self,
        build: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(build.game_pass_source(EmptyPrefix(self.0.clone()))))
    }
}

struct EmptyOrdinary(Arc<Mutex<EmptySeen>>);
impl GamePassSource for EmptyOrdinary {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        self.0.lock().unwrap().frame_plans += 1;
        Ok(GameFramePlan::default())
    }
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.0.lock().unwrap().frame_prepares += 1;
        Ok(Vec::new())
    }
    fn finish(&mut self, context: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        finish_empty(&self.0, context, records, false);
    }
}

struct EmptyPrefix(Arc<Mutex<EmptySeen>>);
impl GamePassSource for EmptyPrefix {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        self.0.lock().unwrap().prefix_plans += 1;
        Ok(GameFramePlan::default())
    }
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.0.lock().unwrap().prefix_prepares += 1;
        Ok(Vec::new())
    }

    fn finish(&mut self, context: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        finish_empty(&self.0, context, records, true);
    }
}

fn finish_empty(
    shared: &Arc<Mutex<EmptySeen>>,
    context: &mut PrepareContext<'_>,
    records: &[RecordedPass],
    prefix: bool,
) {
    let mut seen = shared.lock().unwrap();
    if prefix {
        seen.prefix_finishes += 1;
        seen.prefix_records.push(records.to_vec());
    } else {
        seen.frame_finishes += 1;
        seen.frame_records.push(records.to_vec());
    }
    if prefix {
        seen.prefix_publications.push(context.publications());
    } else {
        seen.frame_publications.push(context.publications());
    }
}

fn submitted_count(publications: &[Publications]) -> usize {
    publications
        .iter()
        .filter(|publication| publication.status() == TransactionStatus::Submitted)
        .count()
}
