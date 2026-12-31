//! Capture and first-drawable readbacks count in the context's census and can be refused by it.
use super::specular_tests::{setup_scene, source};
use super::*;
use crate::renderer::execution::OutputShape;
use crate::{
    CaptureJitter, CaptureOutput, FirstPresentedDrawableFailure, FirstPresentedDrawableOutcome,
    RetainedCaptureRecipe, RetainedEvent, RetainedHost,
};
use worldrunner_render_gpu::census::MemoryCensus;
use worldrunner_render_post::{PostError, ReadbackError};

const READBACK: &str = "post diagnostic readback";
const REPLAY: &str = "opaque term replay";
/// A 32 by 32 image of four or eight bytes per texel, with rows padded to 256 bytes.
const PLANE: u64 = 256 * 32;
/// The `Rgba16Float` colour and `Depth32Float` depth targets of one 32 by 32 term replay.
const REPLAY_TARGETS: u64 = 32 * 32 * 8 + 32 * 32 * 4;

fn owned(census: &MemoryCensus, name: &str) -> u64 {
    census
        .snapshot()
        .owners()
        .iter()
        .filter(|(owner, _)| owner == name)
        .map(|(_, bytes)| *bytes)
        .sum()
}

/// A renderer that has drawn one frame, so that only a capture allocates afterwards.
fn drawn() -> (RetainedHost, Renderer, MemoryCensus) {
    let (mut host, mut renderer) = setup_scene(source(0, false), 1);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
    let census = renderer.context.submission().census().clone();
    (host, renderer, census)
}

fn request(host: &mut RetainedHost, outputs: Vec<CaptureOutput>) {
    let recipe =
        RetainedCaptureRecipe::new(1, 1, CaptureJitter::None, false, outputs, 1024 * 1024).unwrap();
    host.request_capture_recipe(0, recipe).unwrap();
}

#[test]
fn capture_readbacks_and_term_targets_are_counted_until_dropped() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut host, mut renderer, census) = drawn();
    let before = [owned(&census, READBACK), owned(&census, REPLAY)];
    request(
        &mut host,
        vec![
            CaptureOutput::Srgb8,
            CaptureOutput::LinearHdr,
            CaptureOutput::Depth,
            CaptureOutput::Albedo,
        ],
    );
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    assert_eq!(
        (
            owned(&census, READBACK) - before[0],
            owned(&census, REPLAY) - before[1]
        ),
        (4 * PLANE, REPLAY_TARGETS),
        "bytes of one readback per captured plane, and of the replay targets"
    );
    renderer.drain().unwrap();
    renderer.collect_retained(&mut host).unwrap();
    drop(renderer);
    assert_eq!([owned(&census, READBACK), owned(&census, REPLAY)], before);
}

/// Draws one capture frame with room for one more byte and returns its error.
fn refused_capture(output: CaptureOutput) -> ViewerError {
    let (mut host, mut renderer, census) = drawn();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    request(&mut host, vec![output]);
    host.stage_render();
    let view = host.render.view().unwrap().unwrap();
    let shape = OutputShape {
        size: [32, 32],
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::COPY_SRC,
    };
    let error = match renderer.prepare_host_capture(Some(&mut host.render), &view, shape) {
        Err(error) => error,
        Ok(_) => panic!("{output:?} capture without room was prepared"),
    };
    assert!(matches!(renderer.render_retained(&mut host), Ok(None)));
    assert_eq!(renderer.frame_refusal, error.capacity_refusal());
    assert_eq!(host.render.captures.waiting.len(), 1);
    error
}

#[test]
fn capture_readback_without_room_is_a_capacity_refusal() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let error = refused_capture(CaptureOutput::LinearHdr);
    assert!(
        matches!(
            &error,
            ViewerError::Readback(ReadbackError::Config(PostError::Memory(refusal)))
                if refusal.owner == READBACK
        ),
        "{error:?}"
    );
    assert_eq!(error.capacity_refusal(), Some((PLANE, 1)));
}

#[test]
fn term_replay_without_room_is_a_capacity_refusal() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let error = refused_capture(CaptureOutput::Albedo);
    assert!(
        matches!(
            &error,
            ViewerError::Post(PostError::Memory(refusal)) if refusal.owner == REPLAY
        ),
        "{error:?}"
    );
    assert_eq!(error.capacity_refusal(), Some((32 * 32 * 8, 1)));
}

fn arm_first_drawable(host: &mut RetainedHost, renderer: &mut Renderer) -> Option<u64> {
    host.render.first_drawable_generation = Some(host.render.readiness.published);
    let shape = OutputShape {
        size: [32, 32],
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::COPY_SRC,
    };
    renderer.prepare_first_drawable(&mut host.render, false, shape)
}

#[test]
fn first_drawable_readback_is_counted_until_dropped() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut host, mut renderer, census) = drawn();
    let before = owned(&census, READBACK);
    assert!(arm_first_drawable(&mut host, &mut renderer).is_some());
    assert_eq!(owned(&census, READBACK) - before, PLANE);
    renderer.first_drawable_capture = None;
    assert_eq!(owned(&census, READBACK), before);
}

#[test]
fn first_drawable_readback_without_room_fails_for_capacity() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut host, mut renderer, census) = drawn();
    census.set_capacity(u64::try_from(census.snapshot().total()).unwrap() + 1);
    let armed = arm_first_drawable(&mut host, &mut renderer);
    let event = host.render.first_drawable_events.pop_front();
    assert!(
        matches!(
            event,
            Some(RetainedEvent::FirstPresentedDrawable {
                outcome: FirstPresentedDrawableOutcome::Failed(
                    FirstPresentedDrawableFailure::Capacity
                ),
                ..
            })
        ),
        "armed {armed:?}, event {event:?}"
    );
}
