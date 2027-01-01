//! Entry admission across real frames, including plans supplied by another source.
use super::draw_admission as shared;
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{FrameConfig, FrameError, FrameFeature, PrepareContext};
use worldrunner_render_scene::compositor::GameDraw;
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameFeatureFactory, GameFramePlan, GamePassSource, GamePassSpec,
    GamePasses, GamePlanView, GamePlannedPass, ReadyDraw, RecordedPass, TargetDeclaration,
    TargetExtent,
};
use worldrunner_render_scene::test_support::SceneTestSession;
use worldrunner_render_scene::wgpu;

#[derive(Default)]
struct Seen {
    plan: GameFramePlan,
    calls: Option<Arc<Mutex<Vec<&'static str>>>>,
    finishes: Vec<Vec<RecordedPass>>,
    prepares: usize,
}

struct Factory(Arc<Mutex<Seen>>, &'static str);

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        self.1
    }
    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            self.1,
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Fixed(SIZE),
        )]
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(build.game_pass_source(Source(self.0.clone(), self.1)))
    }
}

struct Source(Arc<Mutex<Seen>>, &'static str);
impl GamePassSource for Source {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        let seen = self.0.lock().unwrap();
        if let Some(calls) = &seen.calls {
            calls.lock().unwrap().push(self.1);
        }
        Ok(seen.plan.clone())
    }
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.0.lock().unwrap().prepares += 1;
        Ok(Vec::new())
    }
    fn finish(&mut self, _: &mut PrepareContext<'_>, recorded: &[RecordedPass]) {
        self.0.lock().unwrap().finishes.push(recorded.to_vec());
    }
}

fn planned(feature: &'static str, occurrence: u32, allow_empty: bool) -> GamePlannedPass {
    let spec = GamePassSpec::new(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new(feature),
        pass: "draw",
        index: occurrence,
    })
    .at(worldrunner_render_post::FrameState::Final)
    .writing([ColorOutput::Frame]);
    let spec = if feature == "source.entries.second" {
        spec.over(worldrunner_render_post::GameFeatureId::new(
            "source.entries.first",
        ))
    } else {
        spec
    };
    GamePlannedPass::Draw { spec, allow_empty }
}

fn rig(sources: &[Arc<Mutex<Seen>>]) -> Rig {
    let factories: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(index, state)| {
            Arc::new(Factory(
                state.clone(),
                if index == 0 {
                    "source.entries.first"
                } else {
                    "source.entries.second"
                },
            ))
        })
        .collect();
    Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = factories
            .into_iter()
            .fold(GamePasses::new(), |passes, factory| passes.with(factory));
    })
}

#[test]
fn missing_entry_is_refused_before_finish_and_the_next_frame_runs() {
    let _session = SceneTestSession::acquire();
    let state = Arc::new(Mutex::new(Seen::default()));
    state.lock().unwrap().plan.passes = vec![planned("source.entries.first", 0, false)];
    let mut rig = rig(std::slice::from_ref(&state));
    assert_eq!(
        rig.render().unwrap_err(),
        FrameError::FeaturePreparation {
            feature: "game pass source",
            reason: format!(
                "pass {}: a planned draw pass returned no draws",
                worldrunner_render_post::PassEntry::new(worldrunner_render_post::PassSlot::Game(
                    worldrunner_render_post::GamePassId {
                        feature: worldrunner_render_post::GameFeatureId::new(
                            "source.entries.first"
                        ),
                        pass: "draw",
                        index: 0
                    }
                ))
            ),
        }
    );
    assert!(state.lock().unwrap().finishes.is_empty());
    state.lock().unwrap().plan.passes.clear();
    rig.render().unwrap();
    assert_eq!(state.lock().unwrap().finishes, [Vec::<RecordedPass>::new()]);
}

#[test]
fn second_source_plans_after_first_source_in_registration_order() {
    let _session = SceneTestSession::acquire();
    let first = Arc::new(Mutex::new(Seen::default()));
    let second = Arc::new(Mutex::new(Seen::default()));
    let calls = Arc::new(Mutex::new(Vec::new()));
    first.lock().unwrap().calls = Some(calls.clone());
    second.lock().unwrap().calls = Some(calls.clone());
    first.lock().unwrap().plan.passes = vec![planned("source.entries.first", 0, true)];
    second.lock().unwrap().plan.passes = vec![planned("source.entries.second", 1, true)];
    let mut rig = rig(&[first.clone(), second.clone()]);
    rig.render().unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        ["source.entries.first", "source.entries.second"]
    );
    assert_eq!(first.lock().unwrap().prepares, 1);
    assert_eq!(second.lock().unwrap().prepares, 1);
    for (occurrence, source) in [(0, first), (1, second)] {
        let entry = worldrunner_render_post::PassEntry::new(
            worldrunner_render_post::PassSlot::Game(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new(if occurrence == 0 {
                    "source.entries.first"
                } else {
                    "source.entries.second"
                }),
                pass: "draw",
                index: occurrence,
            }),
        );
        assert_eq!(
            source.lock().unwrap().finishes,
            [vec![RecordedPass { entry, draws: 0 }]]
        );
    }
}

#[test]
fn an_empty_source_cannot_return_another_sources_draw() {
    let _session = SceneTestSession::acquire();
    let declared = Arc::new(Mutex::new(Seen::default()));
    declared.lock().unwrap().plan.passes = vec![planned("source.entries.first", 0, true)];
    let return_draw = Arc::new(Mutex::new(true));
    let extra_finishes = Arc::new(Mutex::new(0));
    let factories: Vec<Arc<dyn GameFeatureFactory>> = vec![
        Arc::new(Factory(declared.clone(), "source.entries.first")),
        Arc::new(ExtraFactory {
            return_draw: return_draw.clone(),
            finishes: extra_finishes.clone(),
        }),
    ];
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = factories
            .into_iter()
            .fold(GamePasses::new(), GamePasses::with);
    });
    let entry = worldrunner_render_post::PassEntry::new(worldrunner_render_post::PassSlot::Game(
        worldrunner_render_post::GamePassId {
            feature: worldrunner_render_post::GameFeatureId::new("source.entries.first"),
            pass: "draw",
            index: 0,
        },
    ));
    let submitted = rig.context.submission().submitted_serial();
    assert_eq!(
        rig.render().unwrap_err(),
        FrameError::FeaturePreparation {
            feature: "game pass source",
            reason: format!("pass {entry}: prepared entries differ from planned entries"),
        }
    );
    assert_eq!(rig.context.submission().submitted_serial(), submitted);
    assert!(declared.lock().unwrap().finishes.is_empty());
    assert_eq!(*extra_finishes.lock().unwrap(), 0);
    *return_draw.lock().unwrap() = false;
    rig.render().unwrap();
    assert_eq!(declared.lock().unwrap().finishes[0][0].entry, entry);
    assert_eq!(*extra_finishes.lock().unwrap(), 1);
}

struct ExtraFactory {
    return_draw: Arc<Mutex<bool>>,
    finishes: Arc<Mutex<usize>>,
}

impl GameFeatureFactory for ExtraFactory {
    fn name(&self) -> &'static str {
        "source.entries.extra"
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let resident = shared::resident_texture(build, "extra source", [255, 0, 255, 255])?;
        let import = shared::resident_import(&build.resources, resident)?;
        let draw =
            shared::fullscreen_draw(build, shared::float_binding(), shared::WGSL, vec![import])?;
        Ok(build.game_pass_source(ExtraSource {
            draw,
            return_draw: self.return_draw.clone(),
            finishes: self.finishes.clone(),
        }))
    }
}

struct ExtraSource {
    draw: GameDraw,
    return_draw: Arc<Mutex<bool>>,
    finishes: Arc<Mutex<usize>>,
}

impl GamePassSource for ExtraSource {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan::default())
    }
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        if !*self.return_draw.lock().unwrap() {
            return Ok(Vec::new());
        }
        let entry = worldrunner_render_post::PassEntry::new(
            worldrunner_render_post::PassSlot::Game(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("source.entries.first"),
                pass: "draw",
                index: 0,
            }),
        );
        let ready = shared::prepare_at(context, &mut self.draw, entry, &[])?;
        Ok(vec![ready])
    }
    fn finish(&mut self, _: &mut PrepareContext<'_>, _: &[RecordedPass]) {
        *self.finishes.lock().unwrap() += 1;
    }
}
