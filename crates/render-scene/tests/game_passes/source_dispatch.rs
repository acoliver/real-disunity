//! Prepared draws follow declaration order while the graph schedules by occurrence.
use super::draw_admission as shared;
use super::fixture::{self, Rig};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameConfig, FrameError, FrameFeature, GamePlace, PassEntry, PassSlot, PrepareContext,
};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameDraw, GameFeatureFactory, GameFramePlan, GamePassSource,
    GamePassSpec, GamePasses, GamePlanView, GamePlannedPass, ReadyDraw, RecordedPass,
    TargetDeclaration,
};
use worldrunner_render_scene::test_support::SceneTestSession;

const OCCURRENCES: [u32; 4] = [14, 7, 17, 518];
fn entry(occurrence: u32) -> PassEntry {
    PassEntry::nth(PassSlot::Game(GamePlace::BeforePost), occurrence)
}

#[derive(Default)]
struct Observation {
    actual: [u32; 4],
    attempts: Vec<PassEntry>,
    finishes: Vec<Vec<RecordedPass>>,
}

struct Factory {
    actual: [u32; 4],
    observation: Arc<Mutex<Observation>>,
}

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        "source.dispatch"
    }

    fn targets(&self, _: &FrameConfig) -> Vec<TargetDeclaration> {
        Vec::new()
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let resident = shared::resident_texture(build, "dispatch fixture", [255, 0, 0, 255])?;
        let import = shared::resident_import(&build.resources, resident)?;
        let draw =
            shared::fullscreen_draw(build, shared::float_binding(), shared::WGSL, vec![import])?;
        Ok(build.game_pass_source(Source {
            actual: self.actual,
            draw,
            observation: self.observation.clone(),
        }))
    }
}

struct Source {
    actual: [u32; 4],
    draw: GameDraw,
    observation: Arc<Mutex<Observation>>,
}

impl GamePassSource for Source {
    fn plan(&mut self, _: &GamePlanView<'_>) -> Result<GameFramePlan, FrameError> {
        Ok(GameFramePlan {
            passes: OCCURRENCES
                .into_iter()
                .map(|occurrence| GamePlannedPass::Draw {
                    spec: GamePassSpec::new(GamePlace::BeforePost, occurrence)
                        .writing([ColorOutput::Frame]),
                    allow_empty: occurrence == 518,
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

fn rig(actual: [u32; 4], observation: Arc<Mutex<Observation>>) -> Rig {
    Rig::new(&fixture::quad_scene(), fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(Factory {
            actual,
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
            Recording::Entry(pass) if pass.slot() == PassSlot::Game(GamePlace::BeforePost) => {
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
    let mut rig = rig(OCCURRENCES, observation.clone());
    let frame = worldrunner_render_post::entry_observation::observe(|| {
        rig.render().unwrap();
    });
    assert_eq!(scheduled(&frame), [7, 14, 17, 518].map(entry));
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
    let mut rig = rig([14, 15, 17, 518], observation.clone());
    let submitted = rig.context.submission().submitted_serial();
    let frame = worldrunner_render_post::entry_observation::observe(|| {
        assert_eq!(
            rig.render().unwrap_err(),
            FrameError::FeaturePreparation {
                feature: "game pass source",
                reason:
                    "draw entry ordinal 1: expected Game(BeforePost)#7, actual Game(BeforePost)#15"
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
