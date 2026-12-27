use super::WindowlessRetained;
use super::refusal::{
    Recorder, assert_refused_once, hold, refused_edit, release_and_drain, start_with_passes,
};
use crate::ViewerError;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PrepareContext,
    PreparedFeature,
};
use worldrunner_render_scene::compositor::{GameBuild, GameFeatureFactory, GamePasses, GameScene};

#[derive(Default)]
struct Counts {
    delivered: Mutex<Vec<(u64, usize)>>,
    undelivered_drops: AtomicUsize,
    live: AtomicUsize,
}

struct Edit {
    value: usize,
    counts: Arc<Counts>,
    published: bool,
}

impl Drop for Edit {
    fn drop(&mut self) {
        if !self.published {
            self.counts.undelivered_drops.fetch_add(1, Ordering::SeqCst);
        }
        self.counts.live.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Receiver(Arc<Counts>);

impl GameScene for Receiver {
    type Edit = Edit;

    fn publish(&self, generation: u64, mut edit: Self::Edit) {
        self.0
            .delivered
            .lock()
            .unwrap()
            .push((generation, edit.value));
        edit.published = true;
    }
}

struct NoopFactory;
struct NoopFeature;

impl GameFeatureFactory for NoopFactory {
    fn name(&self) -> &'static str {
        "settings refusal receiver test"
    }

    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(NoopFeature))
    }
}

impl FrameFeature for NoopFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(NoopFeature))
    }
}

impl PreparedFeature for NoopFeature {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(
        &self,
        _: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

fn passes(counts: &Arc<Counts>) -> GamePasses {
    let counts = Arc::clone(counts);
    GamePasses::new()
        .with(Arc::new(NoopFactory))
        .with_scene(move || Receiver(Arc::clone(&counts)))
}

fn edit(counts: &Arc<Counts>, value: usize) -> Edit {
    counts.live.fetch_add(1, Ordering::SeqCst);
    Edit {
        value,
        counts: Arc::clone(counts),
        published: false,
    }
}

fn accept(run: &mut WindowlessRetained<'_>, counts: &Arc<Counts>, value: usize) -> u64 {
    run.host_mut()
        .apply_with_game::<Receiver>(None, edit(counts, value))
        .unwrap()
}

fn start<'a>(driver: &'a mut Recorder, counts: &Arc<Counts>) -> WindowlessRetained<'a> {
    let run = start_with_passes(driver, None, passes(counts));
    // The helper installs the receiver before startup and measures the budget with that inventory.
    assert_eq!(run.host().accepted_generation(), 0);
    run
}

fn refusal_and_held_packet(run: &mut WindowlessRetained<'_>) -> (super::refusal::Held, u64) {
    let held = hold(run);
    let refused = refused_edit(run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    (held, refused)
}

fn begin_with_earlier_edit<'a>(
    driver: &'a mut Recorder,
    counts: &Arc<Counts>,
) -> (
    WindowlessRetained<'a>,
    Rc<RefCell<Vec<crate::RetainedEvent>>>,
    u64,
) {
    let events = driver.events.clone();
    let mut run = start(driver, counts);
    let earlier = accept(&mut run, counts, 10);
    run.frame_settled().unwrap();
    assert_eq!(
        counts.delivered.lock().unwrap().as_slice(),
        [(earlier, 10)],
        "the edit before the refused settings is delivered"
    );
    // Frees that frame's slot, so that two held frames can both be admitted.
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    (run, events, earlier)
}

#[test]
fn refusal_drops_a_game_edit_still_staged() {
    let mut driver = Recorder::default();
    let counts = Arc::new(Counts::default());
    let (mut run, events, earlier) = begin_with_earlier_edit(&mut driver, &counts);
    let (held, refused) = refusal_and_held_packet(&mut run);
    let stale = accept(&mut run, &counts, 20);
    release_and_drain(&run, &held);
    run.frame_settled().unwrap();
    assert_refused_once(&run, &events, refused);
    let later = accept(&mut run, &counts, 30);
    run.frame_settled().unwrap();
    assert_eq!(
        counts.delivered.lock().unwrap().as_slice(),
        [(earlier, 10), (later, 30)],
        "staged generation {stale} and the refused generation {refused} are absent"
    );
    assert_eq!(counts.undelivered_drops.load(Ordering::SeqCst), 1);
    run.shutdown().unwrap();
}

#[test]
fn refusal_drops_a_game_edit_already_sent_to_the_render_thread() {
    let mut driver = Recorder::default();
    let counts = Arc::new(Counts::default());
    let (mut run, events, earlier) = begin_with_earlier_edit(&mut driver, &counts);
    let (held, refused) = refusal_and_held_packet(&mut run);
    let stale = accept(&mut run, &counts, 20);
    run.frame().unwrap();
    held.0.open();
    run.settle().unwrap();
    assert_refused_once(&run, &events, refused);
    let later = accept(&mut run, &counts, 30);
    run.frame_settled().unwrap();
    assert_eq!(
        counts.delivered.lock().unwrap().as_slice(),
        [(earlier, 10), (later, 30)],
        "sent generation {stale} and refused generation {refused} are absent"
    );
    assert_eq!(counts.undelivered_drops.load(Ordering::SeqCst), 1);
    run.shutdown().unwrap();
}

#[test]
fn refusal_drops_a_game_edit_sent_with_a_collection() {
    let mut driver = Recorder::default();
    let counts = Arc::new(Counts::default());
    let (mut run, events, earlier) = begin_with_earlier_edit(&mut driver, &counts);
    let (held, refused) = refusal_and_held_packet(&mut run);
    let stale = accept(&mut run, &counts, 20);
    let packet = run.session.host.stage_packet();
    run.session
        .host
        .remote
        .as_mut()
        .expect("remote renderer")
        .collect(packet)
        .unwrap();
    held.0.open();
    run.settle().unwrap();
    run.frame_settled().unwrap();
    assert_refused_once(&run, &events, refused);
    let later = accept(&mut run, &counts, 30);
    run.frame_settled().unwrap();
    assert_eq!(
        counts.delivered.lock().unwrap().as_slice(),
        [(earlier, 10), (later, 30)],
        "collected generation {stale} and refused generation {refused} are absent"
    );
    assert_eq!(counts.undelivered_drops.load(Ordering::SeqCst), 1);
    run.shutdown().unwrap();
}

/// Main's queue is empty after a refusal, but a packet it staged before still owns its edit.
#[test]
fn refusal_holds_live_game_boxes_to_the_limit_until_the_old_packet_is_gone() {
    const LIMIT: usize = 2;
    let mut driver = Recorder::default();
    let counts = Arc::new(Counts::default());
    let events = driver.events.clone();
    let live = || counts.live.load(Ordering::SeqCst);
    let mut run = start(&mut driver, &counts);
    run.host_mut().preparation_limit = LIMIT;
    let (held, refused) = refusal_and_held_packet(&mut run);
    accept(&mut run, &counts, 41);
    // The test keeps the packet, as if it were still on its way to the render thread.
    let old_packet = run.session.host.stage_packet();
    assert_eq!(live(), 1, "the old packet owns its edit");
    held.0.open();
    run.settle().unwrap();
    assert_refused_once(&run, &events, refused);
    assert_eq!(run.host().preparations_in_flight(), 0);
    assert_eq!(live(), 1, "the refusal cannot reach the old packet's edit");

    let second = accept(&mut run, &counts, 42);
    assert_eq!(live(), LIMIT);
    let blocked = run
        .host_mut()
        .apply_with_game::<Receiver>(None, edit(&counts, 43));
    assert!(
        matches!(blocked, Err(ViewerError::BackPressure { limit: LIMIT })),
        "{blocked:?}"
    );
    assert_eq!(run.host().accepted_generation(), second);
    assert_eq!(live(), LIMIT, "only the offered edit is dropped");

    let remote = run.session.host.remote.as_mut().expect("a remote renderer");
    remote.collect(old_packet).unwrap();
    run.settle().unwrap();
    assert_eq!(live(), 1, "the old packet dropped its edit");
    let third = accept(&mut run, &counts, 44);
    assert_eq!(live(), LIMIT);
    run.frame_settled().unwrap();
    assert_eq!(
        counts.delivered.lock().unwrap().as_slice(),
        [(second, 42), (third, 44)]
    );
    let last = accept(&mut run, &counts, 45);
    assert!(last > third);
    assert_eq!(live(), 1);
    run.shutdown().unwrap();
    drop(run);
    assert_eq!(live(), 0, "ending the run drops the edit it still held");
}
