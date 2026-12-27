use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use worldrunner_render_scene::compositor::GameScene;

struct Edit {
    value: usize,
    drops: Arc<AtomicUsize>,
}

impl Drop for Edit {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Receiver {
    delivered: std::sync::Mutex<Vec<(u64, usize)>>,
}

impl GameScene for Receiver {
    type Edit = Edit;

    fn publish(&self, generation: u64, edit: Self::Edit) {
        self.delivered
            .lock()
            .unwrap()
            .push((generation, edit.value));
    }
}

#[derive(Default)]
struct OtherReceiver;

impl GameScene for OtherReceiver {
    type Edit = Edit;

    fn publish(&self, _generation: u64, _edit: Self::Edit) {}
}

fn host_with_receiver(limit: usize) -> RetainedHost {
    let mut options = crate::tests::options();
    options.game.passes =
        worldrunner_render_scene::compositor::GamePasses::new().with_scene(Receiver::default);
    RetainedHost::with_preparation_limit(crate::renderer::retained_tests::source(), options, limit)
        .unwrap()
}

fn edit(drops: &Arc<AtomicUsize>, value: usize) -> Edit {
    Edit {
        value,
        drops: Arc::clone(drops),
    }
}

#[test]
fn game_only_edits_take_distinct_generations_without_retained_scene_work() {
    let mut host = host_with_receiver(3);
    let drops = Arc::new(AtomicUsize::new(0));
    let scene = host.scene().clone();
    let object = host.object(ObjectId(0));

    assert!(matches!(
        host.apply_with_game::<Receiver>(None, edit(&drops, 11)),
        Ok(1)
    ));
    assert_eq!(host.preparations_for_test().len(), 1);
    assert!(matches!(
        host.apply_with_game::<Receiver>(None, edit(&drops, 12)),
        Ok(2)
    ));
    assert_eq!(host.preparations_for_test().len(), 2);
    assert_eq!(host.accepted_generation(), 2);
    assert_eq!(host.scene(), &scene);
    assert_eq!(host.object(ObjectId(0)), object);
    assert!(host.preparations_for_test()[0].scene.is_none());
    assert!(host.preparations_for_test()[1].scene.is_none());

    assert_eq!(
        drops.load(Ordering::SeqCst),
        0,
        "accepted edits must remain owned by their queued generations"
    );
}

/// Applies an edit the host must refuse, and checks that it drops the edit and keeps its scene,
/// its accepted generation and its queue length.
fn refuse<S: GameScene<Edit = Edit>>(
    host: &mut RetainedHost,
    update: Option<RetainedUpdate>,
    value: usize,
    (accepted, queued): (u64, usize),
) -> ViewerError {
    let drops = Arc::new(AtomicUsize::new(0));
    let scene = host.scene().clone();
    let result = host.apply_with_game::<S>(update, edit(&drops, value));
    assert_eq!(host.accepted_generation(), accepted, "edit {value}");
    assert_eq!(host.preparations_for_test().len(), queued, "edit {value}");
    assert_eq!(host.scene(), &scene, "edit {value}");
    assert_eq!(drops.load(Ordering::SeqCst), 1, "edit {value}");
    result.expect_err("the host accepted an edit it must refuse")
}

#[test]
fn invalid_or_unpublishable_game_edits_are_refused_without_state_changes() {
    let updates = [
        RetainedUpdate::Remove(ObjectId(999_999)),
        RetainedUpdate::Objects(Vec::new()),
        camera(),
    ];
    for (index, update) in updates.into_iter().enumerate() {
        let mut host = host_with_receiver(4);
        let error = refuse::<Receiver>(&mut host, Some(update), index + 1, (0, 0));
        assert!(matches!(error, ViewerError::Driver(_)), "{error:?}");
    }

    let mut host = host_with_receiver(4);
    let error = refuse::<OtherReceiver>(&mut host, None, 4, (0, 0));
    assert!(matches!(error, ViewerError::Driver(_)), "{error:?}");

    let mut options = crate::tests::options();
    options.game.passes = worldrunner_render_scene::compositor::GamePasses::new();
    let mut host =
        RetainedHost::with_preparation_limit(crate::renderer::retained_tests::source(), options, 4)
            .unwrap();
    let error = refuse::<Receiver>(&mut host, None, 5, (0, 0));
    assert!(matches!(error, ViewerError::Driver(_)), "{error:?}");
}

#[test]
fn a_pending_replacement_or_a_full_queue_refuses_game_edits_without_state_changes() {
    let mut host = host_with_receiver(2);
    let replacement = crate::SceneContent {
        scene: host.scene().clone(),
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering::default(),
        settings: None,
    };
    host.apply(RetainedUpdate::ReplaceScene(Box::new(replacement)))
        .unwrap();
    let error = refuse::<Receiver>(&mut host, None, 6, (1, 1));
    assert!(
        matches!(error, ViewerError::PendingScene { generation: 1 }),
        "{error:?}"
    );

    let mut host = host_with_receiver(1);
    host.apply(camera()).unwrap();
    let error = refuse::<Receiver>(&mut host, None, 7, (1, 1));
    assert!(
        matches!(error, ViewerError::BackPressure { limit: 1 }),
        "{error:?}"
    );
}

#[test]
fn outstanding_game_edits_are_bounded_and_dropped_when_the_host_is_dropped() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut host = host_with_receiver(2);
    host.apply_with_game::<Receiver>(None, edit(&drops, 31))
        .unwrap();
    host.apply_with_game::<Receiver>(None, edit(&drops, 32))
        .unwrap();
    assert_eq!(host.accepted_generation(), 2);
    assert_eq!(host.preparations_for_test().len(), 2);
    assert_eq!(drops.load(Ordering::SeqCst), 0);

    let refused = host.apply_with_game::<Receiver>(None, edit(&drops, 33));
    assert!(matches!(
        refused,
        Err(ViewerError::BackPressure { limit: 2 })
    ));
    assert_eq!(host.accepted_generation(), 2);
    assert_eq!(host.preparations_for_test().len(), 2);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    drop(host);
    assert_eq!(drops.load(Ordering::SeqCst), 3);
}
