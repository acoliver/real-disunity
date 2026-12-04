//! Entry points and request types for selecting one authored output during adaptation.

use worldrunner_render_program::unity::offscreen::producer::ColorOutput;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};

use super::{Adapted, Available, Mapper, Settings};
use crate::offscreen::FrameWork;

/// The work and output expected at one original host ordinal.
#[derive(Clone, Debug)]
pub struct AuthoredProducerRequest {
    pub work_ordinal: usize,
    pub expected_work: OffscreenWork,
    pub output: RequestedOutput,
}

#[derive(Clone, Copy, Debug)]
pub enum RequestedOutput {
    Color(ColorOutput),
    Resolve(ColorOutput),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdaptProducerError {
    MissingWork,
    WorkMismatch,
    NoColorWriter,
    OutputMismatch,
    UnsupportedResolve,
}

/// A request and the length of the work list before any UI work was appended.
pub(in crate::offscreen) type ProducerSelection<'a> = (&'a AuthoredProducerRequest, usize);

/// Maps `snapshot`.
#[must_use]
pub fn adapt(snapshot: &GraphicsSnapshot, available: &Available, settings: &Settings) -> Adapted {
    adapt_probing(snapshot, available, settings, false)
}

/// Maps `snapshot`. With `probe`, the camera renders into the render textures a dispatch binds are
/// examined: each is looked at on the CPU ([`super::CameraProbe`]) and drawn again into a scratch
/// copy cleared to [`super::TEST_CLEAR`], so the texels the camera wrote show as differing from it.
#[must_use]
pub fn adapt_probing(
    snapshot: &GraphicsSnapshot,
    available: &Available,
    settings: &Settings,
    probe: bool,
) -> Adapted {
    adapt_snapshot(snapshot.into(), available, settings, probe, None)
}

pub(in crate::offscreen) fn adapt_snapshot(
    FrameWork { snapshot, ui }: FrameWork<'_>,
    available: &Available,
    settings: &Settings,
    probe: bool,
    producer: Option<ProducerSelection<'_>>,
) -> Adapted {
    let producer = producer.or_else(|| {
        settings
            .authored_producer
            .as_ref()
            .map(|request| (request, snapshot.work.len()))
    });
    let mut mapper = Mapper::new(snapshot, available, settings);
    if probe {
        mapper.probe_dispatch_targets();
    }
    mapper.records(producer, ui);
    mapper.renderers();
    mapper.skinned_renderers();
    mapper.finish()
}
