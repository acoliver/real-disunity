use crate::{RetainedCaptureOutcome, RetainedEvent, renderer::ExpectedPending};
use worldrunner_render_scene::offscreen::RgbaImage;

#[path = "event/tests.rs"]
mod tests;

pub(super) enum Notice<'a> {
    Unrelated,
    Invalid,
    Image(&'a RgbaImage),
}

pub(super) fn classify<'a>(expected: &ExpectedPending, event: &'a RetainedEvent) -> Notice<'a> {
    let RetainedEvent::Capture {
        id,
        generation,
        outcome,
    } = event
    else {
        return Notice::Unrelated;
    };
    if *id != expected.id {
        return Notice::Unrelated;
    }
    let RetainedCaptureOutcome::Completed {
        frame,
        observation,
        time,
        image,
    } = outcome
    else {
        return Notice::Invalid;
    };
    if *generation != expected.generation
        || observation.generation != expected.generation
        || *frame != expected.frame
        || *time != expected.time
        || observation.scene != expected.scene
        || observation.temporal_history_reset != expected.history
        || image.viewport != expected.viewport
        || !tight(image)
    {
        return Notice::Invalid;
    }
    Notice::Image(image)
}

fn tight(image: &RgbaImage) -> bool {
    let [width, height] = [image.viewport.width, image.viewport.height];
    width > 0
        && height > 0
        && usize::try_from(u64::from(width) * u64::from(height))
            .ok()
            .and_then(|pixels| pixels.checked_mul(4))
            == Some(image.pixels.len())
}
