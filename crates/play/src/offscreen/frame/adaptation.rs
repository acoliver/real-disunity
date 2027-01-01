//! Entry points and request types for selecting one authored output during adaptation.

use worldrunner_render_program::unity::offscreen::producer::ColorOutput;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};

use super::materials::MaterialCache;
use super::{Adapted, Available, FrameStorage, Mapper, Settings};
use crate::offscreen::residency::FrameAssets;
use crate::offscreen::{UiBatch, UiFrame, render_textures::RenderTextures};

/// A host snapshot and the optional UI work authored while mapping it.
pub(crate) struct FrameWork<'a> {
    pub(crate) snapshot: &'a GraphicsSnapshot,
    pub(crate) ui: Option<&'a UiFrame>,
    pub(crate) batch: UiBatch<'a>,
}

impl<'a> FrameWork<'a> {
    pub(in crate::offscreen) fn render_textures(&self) -> RenderTextures<'a> {
        RenderTextures::new(&self.snapshot.render_textures, self.ui)
    }
}

impl<'a> From<&'a GraphicsSnapshot> for FrameWork<'a> {
    fn from(snapshot: &'a GraphicsSnapshot) -> Self {
        Self {
            snapshot,
            ui: None,
            batch: UiBatch::Whole,
        }
    }
}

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

/// A request and the length of the original host work list.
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
    work: FrameWork<'_>,
    available: &Available,
    settings: &Settings,
    probe: bool,
    producer: Option<ProducerSelection<'_>>,
) -> Adapted {
    adapt_retained(
        work,
        available.into(),
        settings,
        (probe, producer),
        &mut FrameStorage::default(),
        None,
    )
}

pub(in crate::offscreen) fn adapt_retained(
    work: FrameWork<'_>,
    assets: FrameAssets<'_>,
    settings: &Settings,
    (probe, producer): (bool, Option<ProducerSelection<'_>>),
    storage: &mut FrameStorage,
    mut materials: Option<&mut MaterialCache>,
) -> Adapted {
    let setup_started = crate::update_timing::Profile::enabled().then(std::time::Instant::now);
    let render_textures = work.render_textures();
    let FrameWork {
        snapshot,
        ui,
        batch,
    } = work;
    let producer = producer.or_else(|| {
        settings
            .authored_producer
            .as_ref()
            .map(|request| (request, snapshot.work.len()))
    });
    if let Some(cache) = &mut materials {
        cache.begin_frame(snapshot, &assets.available.default_textures);
    }
    let mut mapper = Mapper::new(
        snapshot,
        render_textures,
        assets,
        settings,
        storage,
        materials,
    );
    if probe {
        mapper.probe_dispatch_targets();
    }
    mapper.report.adapt_setup_ns = crate::update_timing::elapsed_ns(setup_started);
    let records_started = crate::update_timing::Profile::enabled().then(std::time::Instant::now);
    let ui_error = mapper.records(producer, ui, batch).err();
    mapper.report.adapt_records_ns = crate::update_timing::elapsed_ns(records_started);
    let renderers_started = crate::update_timing::Profile::enabled().then(std::time::Instant::now);
    mapper.renderers();
    mapper.omitted_renderers();
    mapper.report.adapt_renderers_ns = crate::update_timing::elapsed_ns(renderers_started);
    let finish_started = crate::update_timing::Profile::enabled().then(std::time::Instant::now);
    let mut adapted = mapper.finish();
    adapted.report.adapt_finish_ns = crate::update_timing::elapsed_ns(finish_started);
    adapted.ui_error = ui_error;
    adapted
}
