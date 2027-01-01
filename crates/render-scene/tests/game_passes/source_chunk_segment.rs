//! Chunk cache finishing is scoped to the submitted capture segment.
use super::fixture::{Rig, SCENE_FORMAT, SIZE, streamed_terrain_scene};
use super::shadowed::{capture_fit, fitted, lit_scene};
use super::source_chunk_draws::{self as draws, NAME};
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};
use worldrunner_render_post::{FrameConfig, FrameError, FrameFeature, PrepareContext};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::compositor::{
    ColorOutput, FrameTerrainHandle, GameBuffer, GameBuild, GameChunkDraws, GameFeatureFactory,
    GameFramePlan, GamePassSource, GamePassSpec, GamePasses, GamePlanView, GamePlannedPass,
    GameResources, PassTarget, ReadyDraw, RecordedPass, StockReplacement, TargetDeclaration,
};
use worldrunner_render_scene::draw::TerrainChunkBuffers;
use worldrunner_render_scene::test_support::SceneTestSession;

const PREFIX_ENTRY: worldrunner_render_post::PassEntry = worldrunner_render_post::PassEntry::new(
    worldrunner_render_post::PassSlot::Game(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("source-chunk-segment"),
        pass: "prefix",
        index: 0,
    }),
);

const FRAME_ENTRY: worldrunner_render_post::PassEntry = worldrunner_render_post::PassEntry::new(
    worldrunner_render_post::PassSlot::Game(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("source-chunk-segment"),
        pass: "frame",
        index: 0,
    }),
);

type Shared = Arc<Mutex<Observed>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Ordinary,
    WrongContext,
    Matching,
}

#[derive(Default)]
struct Observed {
    mode: Mode,
    draw: Option<GameChunkDraws>,
    target: Option<PassTarget>,
    prefix_records: Vec<Vec<RecordedPass>>,
    ordinary_records: Vec<Vec<RecordedPass>>,
    suffix_records: Vec<Vec<RecordedPass>>,
    prefix_transactions: Vec<Publications>,
    ordinary_transactions: Vec<Publications>,
    draw_finishes: Vec<(Vec<RecordedPass>, Publications)>,
    geometry: Vec<u64>,
    buffers: Vec<Vec<TerrainChunkBuffers>>,
    lent: Vec<usize>,
}

struct Factory {
    seen: Shared,
}

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        NAME
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }

    fn replaces_stock(&self) -> StockReplacement {
        StockReplacement::TERRAIN_SURFACE
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let bytes = [0.0_f32, 1.0, 0.0, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let buffer = build
            .resources
            .declare_uniforms("segment colour", &[16], Some(&[&bytes]))?[0];
        Ok(build.game_pass_source(Source {
            seen: self.seen.clone(),
            terrain: build.terrain.clone(),
            resources: build.resources.clone(),
            buffer: Some(buffer),
            prefix: false,
            mode: Mode::Ordinary,
        }))
    }

    fn build_depth_prefix(
        &self,
        build: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        self.seen.lock().unwrap().draw = Some(draws::chunk_draw(
            &build.resources,
            vec![draws::position_attribute()],
        )?);
        Ok(Some(build.game_pass_source(Source {
            seen: self.seen.clone(),
            terrain: build.terrain.clone(),
            resources: build.resources.clone(),
            buffer: None,
            prefix: true,
            mode: Mode::Ordinary,
        })))
    }
}

struct Source {
    seen: Shared,
    terrain: FrameTerrainHandle,
    resources: GameResources,
    buffer: Option<GameBuffer>,
    prefix: bool,
    mode: Mode,
}

impl GamePassSource for Source {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        self.mode = self.seen.lock().unwrap().mode;
        let passes = match (self.prefix, self.mode) {
            (true, Mode::Ordinary) | (false, Mode::WrongContext | Mode::Matching) => Vec::new(),
            (true, _) => vec![GamePlannedPass::Draw {
                spec: GamePassSpec::new(worldrunner_render_post::GamePassId {
                    feature: worldrunner_render_post::GameFeatureId::new("source-chunk-segment"),
                    pass: "prefix",
                    index: 0,
                })
                .writing([ColorOutput::Prepass(
                    worldrunner_render_scene::frame::metadata::FrameProduct::normals().resource(),
                )]),
                allow_empty: true,
            }],
            (false, Mode::Ordinary) => vec![GamePlannedPass::Draw {
                spec: GamePassSpec::new(worldrunner_render_post::GamePassId {
                    feature: worldrunner_render_post::GameFeatureId::new("source-chunk-segment"),
                    pass: "frame",
                    index: 0,
                })
                .at(worldrunner_render_post::FrameState::UnderOpaque)
                .writing([ColorOutput::Frame]),
                allow_empty: true,
            }],
        };
        Ok(GameFramePlan {
            passes,
            ..GameFramePlan::default()
        })
    }

    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        let mut seen = self.seen.lock().unwrap();
        match (self.prefix, self.mode) {
            (true, Mode::Ordinary) | (false, Mode::WrongContext | Mode::Matching) => Ok(Vec::new()),
            (false, Mode::Ordinary) => self.prepare_ordinary(context, &mut seen),
            (true, _) => {
                let empty = seen.draw.as_mut().unwrap().prepare(
                    context,
                    PREFIX_ENTRY,
                    &worldrunner_render_program::state::RenderState::opaque_depth(),
                    &[],
                    &[],
                )?;
                assert!(empty.is_empty());
                seen.prefix_transactions.push(context.publications());
                Ok(empty)
            }
        }
    }

    fn finish(&mut self, context: &mut PrepareContext<'_>, records: &[RecordedPass]) {
        let mut seen = self.seen.lock().unwrap();
        let owner = context.publications();
        assert_eq!(owner.status(), TransactionStatus::Preparing);
        if self.prefix {
            if self.mode == Mode::Ordinary {
                assert!(records.is_empty());
                return;
            }
            assert!(
                seen.prefix_transactions
                    .last()
                    .unwrap()
                    .same_transaction(&owner)
            );
            assert_eq!(
                records,
                &[RecordedPass {
                    entry: PREFIX_ENTRY,
                    draws: 0
                }]
            );
            seen.prefix_records.push(records.to_vec());
            if self.mode == Mode::Matching {
                seen.draw.as_mut().unwrap().finish(context, records);
                seen.draw_finishes.push((records.to_vec(), owner));
            }
            return;
        }
        if self.mode == Mode::Ordinary {
            seen.draw.as_mut().unwrap().finish(context, records);
            seen.ordinary_records.push(records.to_vec());
        } else {
            assert!(records.is_empty());
            let prefix = seen.prefix_transactions.last().unwrap();
            assert!(prefix.same_frame(&owner));
            assert!(!prefix.same_transaction(&owner));
            if self.mode == Mode::WrongContext {
                // Only the context differs from a legitimate prefix finish.
                let saved = seen.prefix_records.last().unwrap().clone();
                seen.draw.as_mut().unwrap().finish(context, &saved);
                seen.draw_finishes.push((saved, owner.clone()));
            }
            seen.suffix_records.push(records.to_vec());
        }
        seen.ordinary_transactions.push(owner);
    }
}

impl Source {
    fn prepare_ordinary(
        &self,
        context: &PrepareContext<'_>,
        seen: &mut Observed,
    ) -> Result<Vec<ReadyDraw>, FrameError> {
        let chunks = self.terrain.current()?.expect("streaming terrain");
        let import = self.resources.import_buffer(
            EngineSemantic::named(draws::SEMANTIC),
            self.buffer.expect("ordinary colour buffer"),
        )?;
        let target = PassTarget::of(context, FRAME_ENTRY)?;
        if let Some(previous) = &seen.target {
            assert_eq!(previous, &target);
        }
        let state = target.render_state(RasterState {
            cull: None,
            front_face: draws::CCW,
            alpha_to_coverage: false,
        });
        seen.target = Some(target);
        let before = self.resources.runtime().stats().draws_prepared;
        let ready = seen.draw.as_mut().unwrap().prepare(
            context,
            FRAME_ENTRY,
            &state,
            &[import],
            &chunks,
        )?;
        assert_eq!(ready.len(), chunks.len());
        seen.geometry
            .push(self.resources.runtime().stats().draws_prepared - before);
        seen.lent.push(chunks.len());
        seen.buffers
            .push(chunks.iter().map(|chunk| chunk.buffers().clone()).collect());
        Ok(ready)
    }
}

#[test]
fn capture_segment_records_do_not_evict_shared_chunk_geometry() {
    let _session = SceneTestSession::acquire();
    let seen = Arc::new(Mutex::new(Observed::default()));
    let factory = Arc::new(Factory { seen: seen.clone() });
    let scene = streamed_terrain_scene();
    let mut rig = Rig::new(&scene, SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    rig.settle_terrain();
    let mut capture = fitted(&rig, &lit_scene(), SCENE_FORMAT);
    set_mode(&seen, Mode::Ordinary);
    rig.render().expect("ordinary render seeds chunk geometry");
    set_mode(&seen, Mode::WrongContext);
    capture_fit(&mut rig, &mut capture, 0);
    set_mode(&seen, Mode::Ordinary);
    rig.render()
        .expect("ordinary render recovers after wrong-context capture");
    set_mode(&seen, Mode::Matching);
    capture_fit(&mut rig, &mut capture, 1);
    set_mode(&seen, Mode::Ordinary);
    rig.render()
        .expect("ordinary render recovers after matching capture");
    assert_observed(&seen);
}

fn set_mode(seen: &Shared, mode: Mode) {
    seen.lock().unwrap().mode = mode;
}

fn assert_observed(seen: &Shared) {
    let observed = seen.lock().unwrap();
    let count = observed.lent[0];
    assert!(count >= 2, "ordinary render lends multiple chunks");
    assert_eq!(observed.lent, [count; 3]);
    assert_eq!(observed.buffers[0], observed.buffers[1]);
    assert_eq!(observed.buffers[1], observed.buffers[2]);
    assert_eq!(observed.prefix_records.len(), 2);
    assert!(observed.prefix_records.iter().all(|records| records
        == &[RecordedPass {
            entry: PREFIX_ENTRY,
            draws: 0,
        }]));
    assert_eq!(observed.ordinary_records.len(), 3);
    assert_eq!(observed.suffix_records.len(), 2);
    assert!(observed.ordinary_records.iter().all(|records| {
        records
            == &[RecordedPass {
                entry: FRAME_ENTRY,
                draws: count,
            }]
    }));
    assert_eq!(observed.prefix_transactions.len(), 2);
    assert_eq!(observed.ordinary_transactions.len(), 5);
    for tx in observed
        .prefix_transactions
        .iter()
        .chain(&observed.ordinary_transactions)
    {
        assert_eq!(tx.status(), TransactionStatus::Submitted);
    }
    assert!(!observed.prefix_transactions[0].same_transaction(&observed.ordinary_transactions[1]));
    assert!(!observed.prefix_transactions[1].same_transaction(&observed.ordinary_transactions[3]));
    assert_eq!(observed.draw_finishes.len(), 2);
    assert_eq!(observed.draw_finishes[0].0, observed.prefix_records[0]);
    assert!(
        observed.draw_finishes[0]
            .1
            .same_transaction(&observed.ordinary_transactions[1])
    );
    assert_eq!(observed.draw_finishes[1].0, observed.prefix_records[1]);
    assert!(
        observed.draw_finishes[1]
            .1
            .same_transaction(&observed.prefix_transactions[1])
    );
    assert_eq!(
        observed.geometry,
        [count as u64, 0, count as u64],
        "baseline has {count} chunks"
    );
}
