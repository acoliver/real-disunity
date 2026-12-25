use super::*;
use crate::{GameRendering, RetainedHost, RetainedUpdate};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PrepareContext,
    PreparedFeature,
};
use worldrunner_render_scene::compositor::{GameBuild, GameFeatureFactory, GamePasses, GameScene};

/// Receiver instance, generation and edit value.
type Delivery = (u64, u64, u32);

#[derive(Debug)]
pub(crate) struct Edit {
    value: u32,
    drops: Arc<Mutex<Vec<u32>>>,
}

impl Drop for Edit {
    fn drop(&mut self) {
        self.drops.lock().unwrap().push(self.value);
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) delivered: Mutex<Vec<Delivery>>,
    prepared: Mutex<Vec<(u64, Vec<Delivery>)>>,
    labelled_prepared: Mutex<Vec<(&'static str, u64, Vec<Delivery>)>>,
    drops: Arc<Mutex<Vec<u32>>>,
    next_instance: Arc<Mutex<u64>>,
    instances: Arc<Mutex<Vec<u64>>>,
}

pub(crate) struct Receiver {
    id: u64,
    state: Arc<State>,
}

impl GameScene for Receiver {
    type Edit = Edit;

    fn publish(&self, generation: u64, edit: Self::Edit) {
        self.state
            .delivered
            .lock()
            .unwrap()
            .push((self.id, generation, edit.value));
    }
}

struct StateFeature {
    receiver: Arc<Receiver>,
    label: &'static str,
}

impl FrameFeature for StateFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Self {
            receiver: self.receiver.clone(),
            label: self.label,
        }))
    }
}

impl PreparedFeature for StateFeature {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.receiver.state.labelled_prepared.lock().unwrap().push((
            self.label,
            self.receiver.id,
            self.receiver.state.delivered.lock().unwrap().clone(),
        ));
        self.receiver.state.prepared.lock().unwrap().push((
            self.receiver.id,
            self.receiver.state.delivered.lock().unwrap().clone(),
        ));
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

struct StateFactory(bool);

impl GameFeatureFactory for StateFactory {
    fn name(&self) -> &'static str {
        "game edit state fixture"
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        if self.0 {
            return Err(FrameError::UnsupportedEffect("rejected game candidate"));
        }
        Ok(Box::new(StateFeature {
            receiver: context.scene::<Receiver>()?,
            label: "ordinary",
        }))
    }

    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(Box::new(StateFeature {
            receiver: context.scene::<Receiver>()?,
            label: "depth-prefix",
        })))
    }
}

pub(crate) fn game(state: &Arc<State>) -> GameRendering {
    game_with_refusal(state, false)
}

fn game_with_refusal(state: &Arc<State>, refuse: bool) -> GameRendering {
    let next = state.next_instance.clone();
    let instances = state.instances.clone();
    let state_for_receiver = state.clone();
    GameRendering {
        passes: GamePasses::new()
            .with(Arc::new(StateFactory(refuse)))
            .with_scene(move || {
                let mut id = next.lock().unwrap();
                *id += 1;
                instances.lock().unwrap().push(*id);
                Receiver {
                    id: *id,
                    state: state_for_receiver.clone(),
                }
            }),
        declared: None,
    }
}

fn setup(state: &Arc<State>) -> (RetainedHost, Renderer) {
    let mut host = RetainedHost::new(
        source(),
        crate::ViewerOptions {
            size: [64, 64],
            game: game(state),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    (host, renderer)
}

pub(crate) fn edit(state: &Arc<State>, value: u32) -> Edit {
    Edit {
        value,
        drops: state.drops.clone(),
    }
}

#[test]
fn two_accepted_object_edits_publish_in_order_before_feature_preparation() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let (mut host, mut renderer) = setup(&state);
    let object = host.object(crate::ObjectId(0)).unwrap();
    let generation_one = host
        .apply_with_game::<Receiver>(
            Some(RetainedUpdate::Objects(vec![
                crate::SceneObjectEdit::Replace {
                    id: crate::ObjectId(0),
                    object,
                },
            ])),
            edit(&state, 11),
        )
        .unwrap();
    let generation_two = host
        .apply_with_game::<Receiver>(
            Some(RetainedUpdate::Objects(vec![
                crate::SceneObjectEdit::Replace {
                    id: crate::ObjectId(0),
                    object,
                },
            ])),
            edit(&state, 22),
        )
        .unwrap();
    assert!(generation_two > generation_one, "both edits were accepted");

    renderer.render_retained(&mut host).unwrap();
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation_one, 11), (1, generation_two, 22)],
        "the renderer must deliver each accepted edit exactly once and in order"
    );
    assert_eq!(
        state.prepared.lock().unwrap().last().unwrap().1,
        [(1, generation_one, 11), (1, generation_two, 22)],
        "the frame's features must prepare after both edits publish"
    );
}

#[test]
fn retried_frame_does_not_deliver_an_edit_twice() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let (mut host, mut renderer) = setup(&state);
    let generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 41))
        .unwrap();
    let flight = renderer.flight().clone();
    let mut held = Vec::new();
    loop {
        match flight.try_acquire() {
            Ok(admission) => held.push(admission),
            Err(worldrunner_render_gpu::flight::AdmissionError::WouldBlock) => break,
            Err(error) => panic!("flight admission failed: {error}"),
        }
    }
    assert!(
        !held.is_empty(),
        "every frame slot is held before the first attempt"
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert!(state.delivered.lock().unwrap().is_empty());
    drop(held);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    let after_first_draw = state.delivered.lock().unwrap().clone();
    assert_eq!(after_first_draw, [(1, generation, 41)]);
    renderer.drain().unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation, 41)],
        "retrying after the first frame was drawn must not redeliver its edit"
    );
}

#[test]
fn depth_prefix_and_ordinary_feature_share_one_instance_and_edit_state() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let mut host = RetainedHost::new(
        crate::renderer::sdsm_tests::fitted_scene(),
        crate::ViewerOptions {
            size: [64, 64],
            game: game(&state),
            shadows: Some(crate::renderer::retained_tests::shadow_settings()),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    let generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 51))
        .unwrap();
    state.labelled_prepared.lock().unwrap().clear();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    let prepared = state.labelled_prepared.lock().unwrap();
    assert!(
        prepared
            .iter()
            .any(|(label, _, _)| *label == "depth-prefix")
            && prepared.iter().any(|(label, _, _)| *label == "ordinary"),
        "both split-frame features prepared"
    );
    let prefix = prepared
        .iter()
        .find(|(label, _, _)| *label == "depth-prefix")
        .unwrap();
    let ordinary = prepared
        .iter()
        .find(|(label, _, _)| *label == "ordinary")
        .unwrap();
    assert_eq!(prefix.1, ordinary.1, "both features use the same instance");
    assert_eq!(prefix.2, [(1, generation, 51)]);
    assert_eq!(ordinary.2, [(1, generation, 51)]);
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation, 51)]
    );
}

#[test]
fn published_edit_survives_undrawn_frame_retry_exactly_once() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let (mut host, mut renderer) = setup(&state);
    let generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 45))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation, 45)],
        "the edit was published by the completed frame before retry setup"
    );
    renderer.drain().unwrap();

    let flight = renderer.flight().clone();
    let mut held = Vec::new();
    loop {
        match flight.try_acquire() {
            Ok(admission) => held.push(admission),
            Err(worldrunner_render_gpu::flight::AdmissionError::WouldBlock) => break,
            Err(error) => panic!("flight admission failed: {error}"),
        }
    }
    assert!(!held.is_empty(), "every flight slot is held");
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation, 45)]
    );
    drop(held);

    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation, 45)],
        "retry after the undrawn frame keeps the already-published edit exactly once"
    );
}

#[test]
fn replacement_refusal_keeps_instance_and_successful_replacement_starts_one() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let (mut host, mut renderer) = setup(&state);
    let first_generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 61))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, first_generation, 61)]
    );

    let mut camera = crate::tests::START_CAMERA;
    camera.pose.eye_millimeters[1] -= 1000;
    let replacement = crate::SceneContent {
        scene: source(),
        camera,
        game: game(&state),
        settings: None,
    };
    let rejected_game = game_with_refusal(&state, true);
    let rejected = crate::SceneContent {
        game: rejected_game,
        ..replacement.clone()
    };
    host.apply(RetainedUpdate::ReplaceScene(Box::new(rejected)))
        .unwrap();
    let rejected_generation = host.accepted_generation();
    let rejected_outcome = loop {
        let _ = renderer.render_retained(&mut host).unwrap();
        if let Some(event) = host.take_replacement_event() {
            break event;
        }
        std::thread::yield_now();
    };
    assert!(matches!(
        rejected_outcome,
        crate::RetainedEvent::SceneReplacement {
            generation,
            outcome: crate::SceneReplacementOutcome::Rejected { .. },
        } if generation == rejected_generation
    ));
    assert_eq!(host.ready_generation(), first_generation);
    assert_eq!(state.instances.lock().unwrap().as_slice(), [1, 2]);
    assert!(
        state
            .delivered
            .lock()
            .unwrap()
            .iter()
            .all(|(id, _, _)| *id == 1)
    );

    host.apply(RetainedUpdate::ReplaceScene(Box::new(replacement)))
        .unwrap();
    let accepted = host.accepted_generation();
    assert!(accepted > rejected_generation);
    let published = loop {
        let _ = renderer.render_retained(&mut host).unwrap();
        if let Some(event) = host.take_replacement_event() {
            break event;
        }
        std::thread::yield_now();
    };
    assert_eq!(
        published,
        crate::RetainedEvent::SceneReplacement {
            generation: accepted,
            outcome: crate::SceneReplacementOutcome::Published,
        },
        "the accepted replacement is published"
    );
    let new_generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 62))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(state.instances.lock().unwrap().as_slice(), [1, 2, 3]);
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, first_generation, 61), (3, new_generation, 62)],
        "old edits stay on the old instance and a later edit reaches only the accepted replacement"
    );
}

#[test]
fn resize_and_settings_reconfigure_keep_instance_and_separate_renderers_do_not_share() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let (mut host, mut renderer) = setup(&state);
    renderer.resize([80, 72]).unwrap();
    let resized_generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 70))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    let effects = source().effects().unwrap().clone();
    host.apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    let settings_generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 71))
        .unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, resized_generation, 70), (1, settings_generation, 71)]
    );
    assert_eq!(state.instances.lock().unwrap().as_slice(), [1]);

    let mut other_host = RetainedHost::new(
        source(),
        crate::ViewerOptions {
            size: [64, 64],
            game: game(&state),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut other = pollster::block_on(Renderer::windowless(&mut other_host, None)).unwrap();
    let other_generation = other_host
        .apply_with_game::<Receiver>(None, edit(&state, 72))
        .unwrap();
    assert!(other.render_retained(&mut other_host).unwrap().is_some());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [
            (1, resized_generation, 70),
            (1, settings_generation, 71),
            (2, other_generation, 72)
        ],
        "each renderer owns a distinct receiver instance"
    );
}
