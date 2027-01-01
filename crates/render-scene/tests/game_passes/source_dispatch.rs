//! Prepared draws and finish counts follow declaration order; independent states can schedule passes differently.
use super::draw_admission as shared;
use super::fixture::{self, Rig};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, PassEntry, PassSlot, PrepareContext,
};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameDraw, GameFeatureFactory, GameFramePlan, GamePassSource,
    GamePassSpec, GamePasses, GamePlanView, GamePlannedPass, ReadyDraw, RecordedPass,
    TargetDeclaration,
};
use worldrunner_render_scene::test_support::SceneTestSession;

const OCCURRENCES: [u32; 4] = [14, 7, 17, 518];
fn entry(occurrence: u32) -> PassEntry {
    PassEntry::new(PassSlot::Game(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("source-dispatch"),
        pass: "draw",
        index: occurrence,
    }))
}

#[derive(Default)]
struct Observation {
    actual: [u32; 4],
    attempts: Vec<PassEntry>,
    finishes: Vec<Vec<RecordedPass>>,
}

struct Factory {
    actual: [u32; 4],
    states: [worldrunner_render_post::FrameState; 4],
    independent: bool,
    observation: Arc<Mutex<Observation>>,
}

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        "source.dispatch"
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        TARGETS
            .into_iter()
            .map(|name| {
                TargetDeclaration::new(
                    name,
                    worldrunner_render_scene::wgpu::TextureFormat::Rgba8Unorm,
                    worldrunner_render_scene::compositor::TargetExtent::Frame,
                )
            })
            .collect()
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let resident = shared::resident_texture(build, "dispatch fixture", [255, 0, 0, 255])?;
        let import = shared::resident_import(&build.resources, resident)?;
        let draw =
            shared::fullscreen_draw(build, shared::float_binding(), shared::WGSL, vec![import])?;
        Ok(build.game_pass_source(Source {
            actual: self.actual,
            states: self.states,
            independent: self.independent,
            draw,
            observation: self.observation.clone(),
        }))
    }
}

struct Source {
    actual: [u32; 4],
    states: [worldrunner_render_post::FrameState; 4],
    independent: bool,
    draw: GameDraw,
    observation: Arc<Mutex<Observation>>,
}

impl GamePassSource for Source {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan {
            passes: OCCURRENCES
                .into_iter()
                .enumerate()
                .map(|(index, occurrence)| {
                    let output = if self.independent {
                        ColorOutput::Target(worldrunner_render_post::ResourceRef::new(
                            TARGETS[index],
                        ))
                    } else {
                        ColorOutput::Frame
                    };
                    GamePlannedPass::Draw {
                        spec: GamePassSpec::new(worldrunner_render_post::GamePassId {
                            feature: worldrunner_render_post::GameFeatureId::new("source-dispatch"),
                            pass: "draw",
                            index: occurrence,
                        })
                        .at(self.states[index])
                        .writing([output]),
                        allow_empty: occurrence == 518,
                    }
                })
                .collect(),
            ..GameFramePlan::default()
        })
    }

    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        self.observation.lock().unwrap().actual = self.actual;
        let actual = self.actual.map(entry);
        GameFramePlan::validate_draw_entries(&OCCURRENCES.map(entry), &actual)?;
        let mut prepared = Vec::new();
        for &pass in &actual[..3] {
            self.observation.lock().unwrap().attempts.push(pass);
            prepared.push(shared::prepare_at(context, &mut self.draw, pass, &[])?);
        }
        Ok(prepared)
    }

    fn finish(&mut self, _: &mut PrepareContext<'_>, recorded: &[RecordedPass]) {
        self.observation
            .lock()
            .unwrap()
            .finishes
            .push(recorded.to_vec());
    }
}

const TARGETS: [&str; 4] = ["dispatch.a", "dispatch.b", "dispatch.c", "dispatch.d"];

fn rig(
    actual: [u32; 4],
    observation: Arc<Mutex<Observation>>,
    states: [worldrunner_render_post::FrameState; 4],
    independent: bool,
) -> Rig {
    Rig::new(&fixture::quad_scene(), fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(Factory {
            actual,
            states,
            independent,
            observation,
        }));
    })
}

fn scheduled(frame: &worldrunner_render_post::entry_observation::Observation) -> Vec<PassEntry> {
    use worldrunner_render_post::entry_observation::Recording;
    frame
        .recordings
        .iter()
        .filter_map(|record| match &record.recording {
            Recording::Entry(pass) if matches!(pass.slot(), PassSlot::Game(id) if id.feature == worldrunner_render_post::GameFeatureId::new("source-dispatch")) => {
                Some(*pass)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn nonmonotonic_occurrences_keep_prepared_and_finish_counts_in_declaration_order() {
    let _session = SceneTestSession::acquire();
    let observation = Arc::new(Mutex::new(Observation::default()));
    let mut rig = rig(
        OCCURRENCES,
        observation.clone(),
        [worldrunner_render_post::FrameState::Final; 4],
        false,
    );
    let frame = worldrunner_render_post::entry_observation::observe(|| {
        rig.render().unwrap();
    });
    assert_eq!(scheduled(&frame), OCCURRENCES.map(entry));
    let observed = observation.lock().unwrap();
    assert_eq!(observed.actual, OCCURRENCES);
    assert_eq!(observed.attempts, [14, 7, 17].map(entry));
    let expected = [(14, 1), (7, 1), (17, 1), (518, 0)].map(|(n, draws)| RecordedPass {
        entry: entry(n),
        draws,
    });
    assert_eq!(observed.finishes, [expected.to_vec()]);
}

#[test]
fn same_place_stale_occurrence_is_refused_before_record_and_finish() {
    let _session = SceneTestSession::acquire();
    let observation = Arc::new(Mutex::new(Observation::default()));
    let mut rig = rig(
        [14, 15, 17, 518],
        observation.clone(),
        [worldrunner_render_post::FrameState::Final; 4],
        false,
    );
    let submitted = rig.context.submission().submitted_serial();
    let frame = worldrunner_render_post::entry_observation::observe(|| {
        assert_eq!(
            rig.render().unwrap_err(),
            FrameError::FeaturePreparation {
                feature: "game pass source",
                reason:
                    "draw entry ordinal 1: expected Game(source-dispatch/draw#7), actual Game(source-dispatch/draw#15)"
                        .into(),
            }
        );
    });
    assert!(scheduled(&frame).is_empty());
    assert_eq!(rig.context.submission().submitted_serial(), submitted);
    let observed = observation.lock().unwrap();
    assert_eq!(observed.actual, [14, 15, 17, 518]);
    assert!(observed.attempts.is_empty());
    assert!(observed.finishes.is_empty());
}

#[test]
fn independent_passes_follow_their_states_instead_of_their_indices() {
    let _session = SceneTestSession::acquire();
    let observation = Arc::new(Mutex::new(Observation::default()));
    let states = [
        worldrunner_render_post::FrameState::Final,
        worldrunner_render_post::FrameState::UnderOpaque,
        worldrunner_render_post::FrameState::OverTransparency,
        worldrunner_render_post::FrameState::OverSnapshots,
    ];
    let mut rig = rig(OCCURRENCES, observation.clone(), states, true);
    let frame = worldrunner_render_post::entry_observation::observe(|| {
        rig.render().unwrap();
    });
    assert_eq!(scheduled(&frame), [7, 518, 17, 14].map(entry));
    let observed = observation.lock().unwrap();
    assert_eq!(observed.actual, OCCURRENCES);
    assert_eq!(observed.attempts, [14, 7, 17].map(entry));
    assert_eq!(
        observed.finishes[0]
            .iter()
            .map(|pass| pass.entry)
            .collect::<Vec<_>>(),
        OCCURRENCES.map(entry)
    );
}
