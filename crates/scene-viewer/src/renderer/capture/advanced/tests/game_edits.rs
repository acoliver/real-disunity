use super::*;
use crate::RetainedUpdate;
use crate::renderer::retained_tests::game_edits::{Receiver, State, edit, game};
use std::sync::Arc;

#[test]
fn game_edit_waits_for_front_generation_terrain_pages() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let (mut host, mut renderer) = primed_page_scene(game(&state));
    let view = invalidate_only_page(&host, &mut renderer);
    let object = host.object(crate::ObjectId(0)).unwrap();
    host.apply_with_pages(RetainedUpdate::Objects(vec![
        crate::SceneObjectEdit::Replace {
            id: crate::ObjectId(0),
            object,
        },
    ]))
    .unwrap();
    let front_generation = host.accepted_generation();
    let generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 81))
        .unwrap();

    assert!(generation > front_generation);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while host.published_generation() < front_generation {
        assert!(std::time::Instant::now() < deadline, "the front publishes");
        host.publish_with(&mut renderer).unwrap();
        std::thread::yield_now();
    }
    host.publish_with(&mut renderer).unwrap();
    assert!(
        host.render.readiness.page_wait,
        "the front waits on its page"
    );
    assert!(!renderer.view_pages_ready(&view).unwrap());
    assert_eq!(host.published_generation(), front_generation);
    assert!(
        state.delivered.lock().unwrap().is_empty(),
        "the game edit stays queued while the front generation waits for pages"
    );

    // Only a frame uploads the page and ends the wait; a later one publishes the edit.
    while host.published_generation() < generation {
        assert!(std::time::Instant::now() < deadline, "the edit publishes");
        let _ = renderer.render_retained(&mut host).unwrap();
        renderer.drain().unwrap();
        assert!(
            host.ready_generation() >= front_generation
                || state.delivered.lock().unwrap().is_empty(),
            "the edit arrived before the page was ready"
        );
    }
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation, 81)],
        "the edit arrives once with its own generation after the page is ready"
    );
}

#[test]
fn game_edit_waits_behind_a_held_capture_generation() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let state = Arc::new(State::default());
    let (mut host, mut renderer) = primed_page_scene(game(&state));
    let id = host
        .request_capture_recipe(0, recipe(1, 2, CaptureJitter::Halton23))
        .unwrap();
    assert!(host.render.captures.holds_generation(0));
    assert!(renderer.render_retained(&mut host).unwrap().is_none());
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    assert!(host.render.captures.holds_generation(0));
    assert!(renderer.streaming.captures.active.is_some());

    let generation = host
        .apply_with_game::<Receiver>(None, edit(&state, 82))
        .unwrap();
    host.publish_with(&mut renderer).unwrap();
    assert_eq!(
        host.ready_generation(),
        0,
        "the capture holds generation zero"
    );
    assert!(
        state.delivered.lock().unwrap().is_empty(),
        "the game edit is not delivered while the capture holds generation zero"
    );

    await_capture(&mut host, &mut renderer, id);
    assert!(!host.render.captures.holds_generation(0));
    renderer.drain().unwrap();
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        state.delivered.lock().unwrap().as_slice(),
        [(1, generation, 82)],
        "the edit arrives once with its own generation after capture release"
    );
}
