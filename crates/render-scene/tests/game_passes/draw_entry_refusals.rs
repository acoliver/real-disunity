//! Prepared entries, frames and stores refuse at the game draw feature boundary.
//!
//! Each refusal renders a real frame through `Rig`, records the exact
//! `game draw feature` error, and proves the earlier valid `StripGame`
//! recorded and submitted nothing for the refused frame.
use super::common::FixedPassSourceExt;
use super::draw_admission as shared;
use super::fixture::{self, Rig};
use super::strip::{self, StripGame, knobs};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{FrameError, FrameFeature, PassEntry, PassSlot, PrepareContext};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameDraw, GameFeatureFactory, GamePassSpec, GamePasses, ReadyDraw,
};
use worldrunner_render_scene::test_support::SceneTestSession;

const FEATURE: &str = "game pass source";
const A: u32 = 0;
const B: u32 = 1;
const FOREIGN_ENTRY: u32 = 2;

type ForeignDraw = Arc<Mutex<GameDraw>>;
type ForeignSlot = Arc<Mutex<Option<ForeignDraw>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Omit,
    Duplicate,
    Reorder,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Good,
    Shape(Shape),
    Stale,
    Foreign,
}

fn entry(occurrence: u32) -> PassEntry {
    PassEntry::new(PassSlot::Game(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("draw-entry-refusals"),
        pass: "draw",
        index: occurrence,
    }))
}

fn specs() -> Vec<GamePassSpec> {
    vec![
        GamePassSpec::new(worldrunner_render_post::GamePassId {
            feature: worldrunner_render_post::GameFeatureId::new("draw-entry-refusals"),
            pass: "draw",
            index: A,
        })
        .at(worldrunner_render_post::FrameState::Final)
        .writing([ColorOutput::Frame]),
        GamePassSpec::new(worldrunner_render_post::GamePassId {
            feature: worldrunner_render_post::GameFeatureId::new("draw-entry-refusals"),
            pass: "draw",
            index: B,
        })
        .at(worldrunner_render_post::FrameState::Final)
        .writing([ColorOutput::Frame]),
    ]
}

fn resident_draw(build: &GameBuild<'_>) -> Result<GameDraw, FrameError> {
    let resident = shared::resident_texture(build, "entry refusal resident", [255, 0, 0, 255])?;
    let import = shared::resident_import(&build.resources, resident)?;
    shared::fullscreen_draw(build, shared::float_binding(), shared::WGSL, vec![import])
}

fn prepare_entry(
    context: &mut PrepareContext<'_>,
    draw: &mut GameDraw,
    occurrence: u32,
) -> Result<ReadyDraw, FrameError> {
    shared::prepare_at(context, draw, entry(occurrence), &[])
}

/// The earlier factory: owns a resident-backed draw and prepares it for its
/// own entry each frame. Its draw is shared so the second factory can
/// prepare the same draw for a different entry in the same frame.
struct ForeignGame {
    slot: ForeignSlot,
}

impl GameFeatureFactory for ForeignGame {
    fn name(&self) -> &'static str {
        "foreign store draw"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let draw = Arc::new(Mutex::new(resident_draw(build)?));
        *self.slot.lock().unwrap() = Some(draw.clone());
        let spec = GamePassSpec::new(worldrunner_render_post::GamePassId {
            feature: worldrunner_render_post::GameFeatureId::new("draw-entry-refusals"),
            pass: "draw",
            index: FOREIGN_ENTRY,
        })
        .at(worldrunner_render_post::FrameState::Final)
        .writing([ColorOutput::Frame]);
        Ok(build.fixed_game_pass_source(vec![spec], move |context| {
            let ready = prepare_entry(context, &mut draw.lock().unwrap(), FOREIGN_ENTRY)?;
            Ok(vec![ready])
        }))
    }
}

struct EntryGame {
    mode: Arc<Mutex<Mode>>,
    slot: ForeignSlot,
}

impl GameFeatureFactory for EntryGame {
    fn name(&self) -> &'static str {
        "entry refusals"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let mut state = EntryState {
            draw: resident_draw(build)?,
            mode: self.mode.clone(),
            slot: self.slot.clone(),
            stale: None,
        };
        Ok(build.fixed_game_pass_source(specs(), move |context| state.prepare(context)))
    }
}

struct EntryState {
    draw: GameDraw,
    mode: Arc<Mutex<Mode>>,
    slot: ForeignSlot,
    stale: Option<ReadyDraw>,
}

impl EntryState {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        let mode = *self.mode.lock().unwrap();
        match mode {
            Mode::Good => self.good(context),
            Mode::Shape(shape) => self.shape(context, shape),
            Mode::Stale => self.stale_prepare(context),
            Mode::Foreign => self.foreign_prepare(context),
        }
    }

    fn good(&mut self, context: &mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> {
        let first = prepare_entry(context, &mut self.draw, A)?;
        let second = prepare_entry(context, &mut self.draw, B)?;
        Ok(vec![first, second])
    }

    fn shape(
        &mut self,
        context: &mut PrepareContext<'_>,
        shape: Shape,
    ) -> Result<Vec<ReadyDraw>, FrameError> {
        match shape {
            Shape::Omit => Ok(vec![prepare_entry(context, &mut self.draw, A)?]),
            Shape::Duplicate => {
                let first = prepare_entry(context, &mut self.draw, A)?;
                let again = prepare_entry(context, &mut self.draw, A)?;
                Ok(vec![first, again])
            }
            Shape::Reorder => {
                let second = prepare_entry(context, &mut self.draw, B)?;
                let first = prepare_entry(context, &mut self.draw, A)?;
                Ok(vec![second, first])
            }
        }
    }

    fn stale_prepare(
        &mut self,
        context: &mut PrepareContext<'_>,
    ) -> Result<Vec<ReadyDraw>, FrameError> {
        if self.stale.is_none() {
            let first = prepare_entry(context, &mut self.draw, A)?;
            let kept = prepare_entry(context, &mut self.draw, A)?;
            let second = prepare_entry(context, &mut self.draw, B)?;
            self.stale = Some(kept);
            return Ok(vec![first, second]);
        }
        let kept = self.stale.take().unwrap();
        let second = prepare_entry(context, &mut self.draw, B)?;
        Ok(vec![kept, second])
    }

    fn foreign_prepare(
        &mut self,
        context: &mut PrepareContext<'_>,
    ) -> Result<Vec<ReadyDraw>, FrameError> {
        let foreign = self.slot.lock().unwrap().clone().unwrap();
        let ready = prepare_entry(context, &mut foreign.lock().unwrap(), A)?;
        let second = prepare_entry(context, &mut self.draw, B)?;
        Ok(vec![ready, second])
    }
}

fn sentinel_rig(mode: Arc<Mutex<Mode>>) -> (Rig, strip::Shared) {
    let strip_knobs = knobs([0.0, -1.0, 0.8, 1.0], 0.2);
    let strip = Arc::new(StripGame {
        knobs: strip_knobs.clone(),
    });
    let slot: ForeignSlot = Arc::new(Mutex::new(None));
    let foreign = Arc::new(ForeignGame { slot: slot.clone() });
    let game = Arc::new(EntryGame { mode, slot });
    let rig = Rig::new(&fixture::quad_scene(), fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(strip).with(foreign).with(game);
    });
    (rig, strip_knobs)
}

fn assert_game_refusal(result: Result<Vec<[u8; 4]>, FrameError>, expected: &str) {
    match result {
        Err(FrameError::FeaturePreparation { feature, reason }) => {
            assert_eq!(feature, FEATURE);
            assert_eq!(reason, expected);
        }
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("expected the game draw feature refusal"),
    }
}

fn assert_sentinel_clean(strip_knobs: &strip::Shared, submitted: u64, rig: &Rig) {
    assert!(
        strip_knobs.lock().unwrap().counts.recorded.is_empty(),
        "nothing recorded"
    );
    assert_eq!(
        rig.context.submission().submitted_serial(),
        submitted,
        "nothing submitted"
    );
}

#[test]
fn prepared_entries_match_declared_order() {
    let _session = SceneTestSession::acquire();
    for shape in [Shape::Omit, Shape::Duplicate, Shape::Reorder] {
        let mode = Arc::new(Mutex::new(Mode::Shape(shape)));
        let (mut rig, strip_knobs) = sentinel_rig(mode);
        let submitted = rig.context.submission().submitted_serial();
        let result = rig.render();
        let (expected_entry, reason) = match shape {
            Shape::Omit | Shape::Duplicate => (entry(B), "a planned draw pass returned no draws"),
            Shape::Reorder => (entry(A), "prepared entries differ from planned entries"),
        };
        assert_game_refusal(result, &format!("pass {expected_entry}: {reason}"));
        assert_sentinel_clean(&strip_knobs, submitted, &rig);
    }
}

#[test]
fn stale_ready_draw_is_refused() {
    let _session = SceneTestSession::acquire();
    let mode = Arc::new(Mutex::new(Mode::Stale));
    let (mut rig, strip_knobs) = sentinel_rig(mode);
    let _ = rig.render().unwrap();
    strip_knobs.lock().unwrap().counts.recorded.clear();
    let submitted = rig.context.submission().submitted_serial();
    let result = rig.render();
    assert_game_refusal(
        result,
        &format!(
            "pass {}: the draw was prepared for a different frame",
            entry(A)
        ),
    );
    assert_sentinel_clean(&strip_knobs, submitted, &rig);
}

#[test]
fn foreign_store_ready_draw_is_refused() {
    let _session = SceneTestSession::acquire();
    let mode = Arc::new(Mutex::new(Mode::Good));
    let (mut rig, strip_knobs) = sentinel_rig(mode.clone());
    let _ = rig.render().unwrap();
    strip_knobs.lock().unwrap().counts.recorded.clear();
    *mode.lock().unwrap() = Mode::Foreign;
    let submitted = rig.context.submission().submitted_serial();
    let result = rig.render();
    assert_game_refusal(
        result,
        &format!(
            "pass {}: the draw was prepared by a different resource store",
            entry(A)
        ),
    );
    assert_sentinel_clean(&strip_knobs, submitted, &rig);
}
