use super::paired_delivery_event::{self, Notice};
use crate::{RetainedEvent, renderer::ExpectedPending};
use worldrunner_render_scene::offscreen::RgbaImage;

#[path = "original/tests.rs"]
mod tests;

const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Delivery {
    state: State,
}

#[derive(Default)]
enum State {
    #[default]
    Empty,
    Failed,
    Locked(ExpectedPending),
    Unlocked(ExpectedPending),
    Accepted {
        expected: ExpectedPending,
        pixels: Option<Vec<u8>>,
        taken: bool,
    },
}

impl Delivery {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn arm(&mut self, expected: ExpectedPending) -> Result<(), ()> {
        if !matches!(self.state, State::Empty) {
            self.state = State::Failed;
            return Err(());
        }

        self.state = State::Failed;
        if bounded_bytes(expected.viewport.width, expected.viewport.height).is_none() {
            return Err(());
        }
        self.state = State::Locked(expected);
        Ok(())
    }

    pub(super) fn dispatch_state(&self) -> crate::renderer::HostDispatch<'_> {
        match &self.state {
            State::Empty => crate::renderer::HostDispatch::Ordinary,
            State::Locked(expected) => crate::renderer::HostDispatch::Guarded(expected),
            State::Failed | State::Unlocked(_) | State::Accepted { .. } => {
                crate::renderer::HostDispatch::Refuse
            }
        }
    }

    pub(super) fn unlock(&mut self, expected: &ExpectedPending) -> Result<(), ()> {
        let prior = std::mem::replace(&mut self.state, State::Failed);
        let State::Locked(frozen) = prior else {
            return Err(());
        };
        if !same_expected(&frozen, expected) {
            return Err(());
        }
        self.state = State::Unlocked(frozen);
        Ok(())
    }

    pub(super) fn observe(&mut self, event: &RetainedEvent) {
        let notice = match self.expected() {
            Some(expected) => paired_delivery_event::classify(expected, event),
            None => return,
        };
        match notice {
            Notice::Unrelated => {}
            Notice::Invalid => self.state = State::Failed,
            Notice::Image(image) => self.accept(image),
        }
    }

    pub(super) fn take(&mut self) -> Option<Vec<u8>> {
        let State::Accepted { pixels, taken, .. } = &mut self.state else {
            return None;
        };
        if *taken {
            return None;
        }
        *taken = true;
        pixels.take()
    }

    pub(super) fn finish(&self) -> bool {
        matches!(self.state, State::Accepted { taken: true, .. })
    }

    fn expected(&self) -> Option<&ExpectedPending> {
        match &self.state {
            State::Locked(expected) | State::Unlocked(expected) => Some(expected),
            State::Accepted { expected, .. } => Some(expected),
            _ => None,
        }
    }

    fn accept(&mut self, image: &RgbaImage) {
        let prior = std::mem::replace(&mut self.state, State::Failed);
        let State::Unlocked(expected) = prior else {
            return;
        };
        if bounded_bytes(image.viewport.width, image.viewport.height) != Some(image.pixels.len())
            || image.viewport != expected.viewport
        {
            return;
        }
        let mut pixels = Vec::new();
        if pixels.try_reserve_exact(image.pixels.len()).is_err() {
            return;
        }
        pixels.extend_from_slice(&image.pixels);
        self.state = State::Accepted {
            expected,
            pixels: Some(pixels),
            taken: false,
        };
    }
}

fn bounded_bytes(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    usize::try_from(u64::from(width).checked_mul(u64::from(height))?)
        .ok()?
        .checked_mul(4)
        .filter(|bytes| *bytes <= MAX_IMAGE_BYTES)
}

fn same_expected(left: &ExpectedPending, right: &ExpectedPending) -> bool {
    left.id == right.id
        && left.generation == right.generation
        && left.frame == right.frame
        && left.time == right.time
        && left.scene == right.scene
        && left.history == right.history
        && left.viewport == right.viewport
}
