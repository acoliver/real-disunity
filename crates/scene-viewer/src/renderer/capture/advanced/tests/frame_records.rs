use super::*;
use std::sync::{Arc, Mutex};
use worldrunner_render_scene::compositor::{
    GamePasses, GameReturns, GameScene, GameSubmission, GameSubmissionKind,
};

#[derive(Default)]
struct Log(Mutex<Vec<GameSubmission>>);
struct Receiver(Arc<Log>);
impl GameScene for Receiver {
    type Edit = ();
    fn publish(&self, _: u64, (): ()) {}
    fn submitted(&self, submission: GameSubmission) -> GameReturns {
        self.0.0.lock().unwrap().push(submission);
        GameReturns::empty()
    }
}

fn game(log: Arc<Log>) -> crate::GameRendering {
    crate::GameRendering {
        passes: GamePasses::new().with_scene(move || Receiver(log.clone())),
        declared: None,
    }
}

#[test]
fn page_warmup_and_each_recipe_sample_report_one_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let log = Arc::new(Log::default());
    let (mut host, mut renderer, id, _) = capture_with_invalidated_page_game(game(log.clone()));
    // The fixture has drawn one ordinary frame, frame 0.
    log.0.lock().unwrap().clear();
    let serial = renderer.context.submission().submitted_serial();
    let kinds = [
        GameSubmissionKind::Warmup,
        GameSubmissionKind::Sample {
            capture: id,
            ordinal: 0,
        },
        GameSubmissionKind::Sample {
            capture: id,
            ordinal: 1,
        },
    ];
    let mut expected = Vec::new();
    for (frame, kind) in (1..).zip(kinds) {
        assert!(
            renderer.render_retained(&mut host).unwrap().is_none(),
            "{kind:?} returns no output"
        );
        assert_eq!(
            renderer.context.submission().submitted_serial(),
            serial + frame,
            "{kind:?} submits once"
        );
        expected.push(GameSubmission {
            generation: 0,
            frame,
            kind,
        });
        assert_eq!(
            *log.0.lock().unwrap(),
            expected,
            "missing submitted call for {kind:?}"
        );
        renderer.drain().unwrap();
    }
}
