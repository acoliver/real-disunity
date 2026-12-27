use super::*;
use crate::RetainedHost;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PrepareContext,
    PreparedFeature,
};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, GameReturns, GameScene, GameSubmission,
    GameSubmissionKind,
};

#[derive(Default)]
struct Log(Mutex<Vec<GameSubmission>>);
#[derive(Debug, PartialEq)]
struct Facts(u64);
struct Receiver(Arc<Log>);
impl GameScene for Receiver {
    type Edit = ();
    fn publish(&self, _: u64, (): ()) {}
    fn submitted(&self, submission: GameSubmission) -> GameReturns {
        self.0.0.lock().unwrap().push(submission);
        GameReturns {
            facts: Some(Box::new(Facts(submission.frame))),
            record: None,
        }
    }
}

fn setup(log: Arc<Log>) -> (RetainedHost, Renderer) {
    let mut host = RetainedHost::new(
        source(),
        crate::ViewerOptions {
            size: [64, 64],
            game: crate::GameRendering {
                passes: GamePasses::new().with_scene(move || Receiver(log.clone())),
                declared: None,
            },
            ..crate::tests::options()
        },
    )
    .unwrap();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    (host, renderer)
}

#[test]
fn ordinary_submission_reports_the_completed_capture_to_its_receiver() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let log = Arc::new(Log::default());
    let (mut host, mut renderer) = setup(log.clone());
    let id = host.request_capture(0).unwrap();
    assert!(
        renderer.render_retained(&mut host).unwrap().is_some(),
        "captured frame submitted"
    );
    let calls = log.0.lock().unwrap();
    assert_eq!(calls.len(), 1, "missing submitted call for ordinary frame");
    assert_eq!(calls[0].generation, 0, "ordinary submission generation");
    assert_eq!(calls[0].frame, 0, "ordinary submission frame");
    assert_eq!(
        calls[0].kind,
        GameSubmissionKind::Ordinary { capture: Some(id) }
    );
}

#[test]
fn undrawn_frame_does_not_report_and_the_next_submission_reports_once() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let log = Arc::new(Log::default());
    let (mut host, mut renderer) = setup(log.clone());
    let flight = renderer.flight().clone();
    let mut held = Vec::new();
    let mut exhausted = false;
    for _ in 0..32 {
        match flight.try_acquire() {
            Ok(admission) => held.push(admission),
            Err(worldrunner_render_gpu::flight::AdmissionError::WouldBlock) => {
                exhausted = true;
                break;
            }
            Err(error) => panic!("flight admission failed: {error}"),
        }
    }
    assert!(
        exhausted,
        "all frame slots are bounded and held before retry"
    );
    assert!(!held.is_empty(), "all frame slots held before retry");
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert!(
        log.0.lock().unwrap().is_empty(),
        "undrawn frame has no submission call"
    );
    drop(held);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        log.0.lock().unwrap().len(),
        1,
        "missing submitted call after retry"
    );
}

/// Refuses one frame's preparation each time the flag is set. Its depth prefix never refuses.
struct FailOnePrepare(Arc<AtomicBool>);
impl GameFeatureFactory for FailOnePrepare {
    fn name(&self) -> &'static str {
        "fail one frame prepare"
    }

    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(FailOnePrepare(self.0.clone())))
    }

    fn build_depth_prefix(
        &self,
        _: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(Box::new(FailOnePrepare(Arc::default()))))
    }
}
impl FrameFeature for FailOnePrepare {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(FailOnePrepare(self.0.clone())))
    }
}
impl PreparedFeature for FailOnePrepare {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        if self.0.swap(false, Ordering::SeqCst) {
            return Err(FrameError::UnsupportedEffect("one-frame test refusal"));
        }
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

/// Like `setup`, with a feature that refuses the next frame's preparation once `fail` is set.
fn setup_failing(
    scene: RenderScene,
    shadows: Option<DirectionalShadowSettings>,
    log: &Arc<Log>,
    fail: &Arc<AtomicBool>,
) -> (RetainedHost, Renderer) {
    let log = log.clone();
    let mut host = RetainedHost::new(
        scene,
        crate::ViewerOptions {
            size: [64, 64],
            shadows,
            game: crate::GameRendering {
                passes: GamePasses::new()
                    .with(Arc::new(FailOnePrepare(fail.clone())))
                    .with_scene(move || Receiver(log.clone())),
                declared: None,
            },
            ..crate::tests::options()
        },
    )
    .unwrap();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    (host, renderer)
}

#[test]
fn facts_survive_a_failed_attempt_that_is_not_current() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (log, fail) = (Arc::new(Log::default()), Arc::new(AtomicBool::new(false)));
    let (mut host, mut renderer) = setup_failing(source(), None, &log, &fail);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        host.game_facts::<Facts>(),
        Some(&Facts(0)),
        "missing returned facts"
    );
    assert!(
        host.game_facts_current(),
        "facts of a submitted frame must be current"
    );
    fail.store(true, Ordering::SeqCst);
    assert!(
        renderer.render_retained(&mut host).is_err(),
        "the feature refuses this frame"
    );
    assert!(
        !host.game_facts_current(),
        "a failed attempt must clear current"
    );
    assert_eq!(
        host.game_facts::<Facts>(),
        Some(&Facts(0)),
        "a failed attempt must keep the facts"
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert!(
        host.game_facts_current(),
        "the next submitted frame restores current"
    );
}

#[test]
fn checked_admission_refuses_kept_facts_after_a_failed_attempt() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (log, fail) = (Arc::new(Log::default()), Arc::new(AtomicBool::new(false)));
    let (mut host, mut renderer) = setup_failing(source(), None, &log, &fail);
    let recipe = || {
        crate::RetainedCaptureRecipe::new(
            1,
            1,
            crate::CaptureJitter::None,
            false,
            vec![crate::CaptureOutput::Srgb8],
            4 * 1024 * 1024,
        )
        .unwrap()
    };
    let has_facts = |facts: Option<&Facts>| facts.is_some();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    fail.store(true, Ordering::SeqCst);
    assert!(
        renderer.render_retained(&mut host).is_err(),
        "the feature refuses this frame"
    );
    let refused = host
        .request_capture_recipe_checked::<Facts>(0, recipe(), has_facts)
        .unwrap();
    assert_eq!(
        refused, None,
        "facts older than a failed attempt must not admit a capture"
    );
    assert!(
        !host.capture_pending(),
        "a refused request must not reserve a capture"
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    let admitted = host
        .request_capture_recipe_checked::<Facts>(0, recipe(), has_facts)
        .unwrap();
    assert_eq!(
        admitted,
        Some(0),
        "the next submitted frame admits one capture, and the refused request used no id"
    );
}

#[test]
fn failed_frame_prepare_makes_no_submission_call_and_next_frame_calls_once() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (log, fail) = (Arc::new(Log::default()), Arc::new(AtomicBool::new(false)));
    let (mut host, mut renderer) = setup_failing(source(), None, &log, &fail);
    fail.store(true, Ordering::SeqCst);
    assert!(
        renderer.render_retained(&mut host).is_err(),
        "the feature refuses this frame"
    );
    assert!(
        log.0.lock().unwrap().is_empty(),
        "a failed frame must not report a submission"
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        log.0.lock().unwrap().len(),
        1,
        "missing submitted call after the failed frame"
    );
}

#[test]
fn a_submitted_prefix_of_a_failed_frame_makes_no_submission_call() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (log, fail) = (Arc::new(Log::default()), Arc::new(AtomicBool::new(false)));
    let (mut host, mut renderer) = setup_failing(
        crate::renderer::sdsm_tests::fitted_scene(),
        Some(shadow_settings()),
        &log,
        &fail,
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    log.0.lock().unwrap().clear();
    // Only a frame that takes a capture submits its fitted depth prefix ahead of the rest.
    host.request_capture(0).unwrap();
    let serial = renderer.context.submission().submitted_serial();
    fail.store(true, Ordering::SeqCst);
    assert!(
        renderer.render_retained(&mut host).is_err(),
        "the feature refuses the rest of this frame"
    );
    assert!(
        renderer.context.submission().submitted_serial() > serial,
        "the prefix was submitted before the rest failed"
    );
    assert!(
        log.0.lock().unwrap().is_empty(),
        "a prefix alone must not report a submission"
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        log.0.lock().unwrap().len(),
        1,
        "missing submitted call after the failed frame"
    );
}
