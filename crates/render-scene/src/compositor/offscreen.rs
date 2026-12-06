//! Offscreen operations of the player, positioned in the frame's pass list.
//!
//! The scene composes individual game-program entries ahead of its declared feature passes.

use worldrunner_render_post::{AuthoredEntry, FrameEntries, PassDeclaration};

pub(super) struct AuthoredProgram<'a> {
    packet: Option<&'a AdmittedOffscreen>,
    entries: Vec<AuthoredEntry<'a>>,
}

impl<'a> AuthoredProgram<'a> {
    pub(super) fn new(
        packet: Option<&'a AdmittedOffscreen>,
        passes: &'a [PassDeclaration],
    ) -> Self {
        let entries = packet.map_or_else(Vec::new, |packet| {
            packet
                .entries()
                .chain(passes.iter().map(AuthoredEntry::Feature))
                .collect()
        });
        Self { packet, entries }
    }

    pub(super) fn order(&self, passes: &'a [PassDeclaration]) -> FrameEntries<'_> {
        self.packet
            .map_or(FrameEntries::Declared(passes), |packet| {
                FrameEntries::Mixed {
                    entries: &self.entries,
                    imports: packet.imports(),
                }
            })
    }
}

use super::FrameRenderer;
use crate::draw::SceneGpu;
use crate::renderer::ScenePipelines;
use worldrunner_render_post::FrameError;
use worldrunner_render_program::offscreen::AdmittedOffscreen;
use worldrunner_render_program::runtime::AdmittedPrograms;

const FEATURE: &str = "offscreen operations";

/// What the player handed one frame: the draws that join the opaque pass and the offscreen
/// operations, each present only when the player admitted any.
pub(super) struct PlayerWork {
    pub(super) programs: Option<AdmittedPrograms>,
    pub(super) offscreen: Option<AdmittedOffscreen>,
}

/// Takes the offscreen operations admitted to `gpu`, for a path that draws no player programs of
/// its own (the shadowed one), and retains their arena and storage on `encoder`. They are taken
/// whether or not the frame goes on to be accepted, so a refused frame leaves none behind.
///
/// # Errors
/// By name when the arena of the offscreen work retired or the frame belongs to another
/// authority.
pub(crate) fn take_offscreen(
    gpu: &mut SceneGpu,
    encoder: &wgpu::CommandEncoder,
) -> Result<Option<AdmittedOffscreen>, FrameError> {
    let offscreen = gpu.take_offscreen();
    if let Some(offscreen) = &offscreen {
        retain(offscreen, encoder)?;
    }
    Ok(offscreen)
}

fn retain(offscreen: &AdmittedOffscreen, encoder: &wgpu::CommandEncoder) -> Result<(), FrameError> {
    offscreen
        .retain(encoder)
        .map_err(|error| FrameError::FeaturePreparation {
            feature: FEATURE,
            reason: error.to_string(),
        })
}

/// Takes the player's work admitted to `gpu`. Returns the draws that join the opaque pass and the
/// offscreen operations, if any, for the frame plan to position. `pipelines` are the scene
/// pipelines and `writes_velocity` is whether the frame writes velocity.
///
/// Both are taken whether or not they are accepted, so a refused frame leaves none behind for the
/// next. The draws are checked first, because they name the frame's attachments. The operations
/// retain their arena and storage on `encoder` here, before anything is encoded, and are encoded
/// later by the executor.
///
/// # Errors
/// As [`super::programs::accept`]; and by name when the arena of the offscreen work retired or
/// the frame belongs to another authority. A resource replaced since admission is the contract's
/// error when the executor encodes the operations.
pub(super) fn encode_player_work(
    gpu: &mut SceneGpu,
    encoder: &mut wgpu::CommandEncoder,
    renderer: &FrameRenderer,
    pipelines: &ScenePipelines,
    writes_velocity: bool,
) -> Result<PlayerWork, FrameError> {
    let offscreen = gpu.take_offscreen();
    let programs = super::programs::accept(gpu, encoder, renderer, pipelines, writes_velocity)?;
    if let Some(offscreen) = &offscreen {
        retain(offscreen, encoder)?;
    }
    Ok(PlayerWork {
        programs,
        offscreen,
    })
}
