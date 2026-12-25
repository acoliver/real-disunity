//! Wires the TAA resolve into the HDR post path.
//!
//! `HdrPost` builds one stage set per frame slot, but the history texture must see every
//! frame, so one texture per render size is shared by all slots. Each slot owns its uniform
//! buffer; native TAA also gives each slot an output texture.
use std::{cell::RefCell, rc::Rc};

use crate::{
    StageSet, TAA_UNIFORM_BYTES, TaaSettings, TemporalBlock, TemporalCamera,
    history_key::HistoryKey, history_parity::HistoryParity, scene_color::SceneColor, taa_gpu,
    taa_upscale_gpu,
};

/// The history textures of one bank: colour and linear depth on the render grid for native TAA,
/// colour alone on the output grid for temporal reconstruction. They are created, replaced and
/// released together, and reset by the CPU's `history_valid`.
#[derive(Clone, Debug)]
struct TaaHistory {
    key: HistoryKey,
    texture: wgpu::Texture,
    kind: HistoryKind,
}

#[derive(Clone, Debug)]
enum HistoryKind {
    Native {
        depth: wgpu::Texture,
    },
    Temporal {
        /// The second colour history: the upscale pass reads one and writes the other.
        alternate: wgpu::Texture,
        /// The lock history at the output grid, with locks on only.
        locks: Option<wgpu::Texture>,
    },
}
impl TaaHistory {
    fn new(device: &wgpu::Device, key: HistoryKey) -> Self {
        if key.temporal() {
            Self {
                key,
                texture: taa_upscale_gpu::history(device, key.history_extent()),
                kind: HistoryKind::Temporal {
                    alternate: taa_upscale_gpu::history(device, key.history_extent()),
                    locks: taa_upscale_gpu::locks_enabled()
                        .then(|| taa_upscale_gpu::lock_history(device, key.history_extent())),
                },
            }
        } else {
            let size = key.render();
            Self {
                key,
                texture: taa_gpu::history(device, size),
                kind: HistoryKind::Native {
                    depth: taa_gpu::depth_history(device, size),
                },
            }
        }
    }
}

/// The committed bank, which the live stage sets use, and the candidate bank a replacement under
/// construction has asked for. A candidate becomes the bank only when the owner of the replacement
/// has validated every slot's schedule.
#[derive(Debug, Default)]
struct Banks {
    committed: Option<TaaHistory>,
    candidate: Option<TaaHistory>,
    /// Settings that no longer use TAA asked to drop the committed bank when their build is accepted.
    release_pending: bool,
    /// Which temporal history the next frame writes, chosen by the host per frame.
    parity: HistoryParity,
}

/// History shared by the stage sets of every slot. Cloning shares it.
#[derive(Clone, Debug, Default)]
pub(crate) struct SharedHistory(Rc<RefCell<Banks>>);
impl SharedHistory {
    /// The bank for `key`: the committed one when it matches, otherwise a candidate shared by
    /// every slot of the same build. The committed bank is not touched.
    fn acquire(&self, device: &wgpu::Device, key: HistoryKey) -> TaaHistory {
        let mut banks = self.0.borrow_mut();
        let Banks {
            committed,
            candidate,
            ..
        } = &mut *banks;
        let bank = match committed {
            Some(history) if history.key == key => history,
            _ => candidate.get_or_insert_with(|| TaaHistory::new(device, key)),
        };
        if bank.key != key {
            *bank = TaaHistory::new(device, key);
        }
        bank.clone()
    }

    /// Ends a build: an accepted build promotes its candidate (or drops the committed bank when
    /// a release was requested), a rejected one drops the candidate and the request.
    pub fn settle(&self, accepted: bool) {
        let mut banks = self.0.borrow_mut();
        let candidate = banks.candidate.take();
        let release = std::mem::take(&mut banks.release_pending);
        if !accepted {
            return;
        }
        if release {
            banks.committed = None;
        }
        if candidate.is_some() {
            banks.committed = candidate;
        }
    }

    /// The parity the temporal upscale stages of every slot read when they are encoded.
    pub fn parity(&self) -> HistoryParity {
        self.0.borrow().parity.clone()
    }

    /// Asks to drop the history, for settings that no longer use TAA. The bank stays until the
    /// build of those settings is accepted, because the live stage sets still read it.
    pub fn release(&self) {
        self.0.borrow_mut().release_pending = true;
    }

    #[cfg(feature = "test-support")]
    pub fn depth_texture(&self) -> Option<wgpu::Texture> {
        match &self.0.borrow().committed.as_ref()?.kind {
            HistoryKind::Native { depth } => Some(depth.clone()),
            HistoryKind::Temporal { .. } => None,
        }
    }

    #[cfg(test)]
    pub fn size(&self) -> Option<[u32; 2]> {
        let banks = self.0.borrow();
        banks.committed.as_ref().map(|history| history.key.render())
    }
}

/// The scene color the HDR path reads, and the frame it belongs to. `extent` is the extent of
/// `color`: the render extent, or the output extent after temporal reconstruction.
pub(crate) struct Scene<'a> {
    pub targets: &'a crate::FrameTargets,
    pub color: &'a SceneColor,
    pub extent: [u32; 2],
}

/// A slot's uniform buffer, zeroed: no history until the first upload.
pub(crate) fn uniform_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("slot TAA block"),
        size: block_size(),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A slot's camera buffer of the temporal stage, zeroed: no camera term until the first upload.
pub(crate) fn camera_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("slot temporal camera"),
        size: camera_size(),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(crate) fn block_size() -> wgpu::BufferAddress {
    TAA_UNIFORM_BYTES as wgpu::BufferAddress
}

pub(crate) fn camera_size() -> wgpu::BufferAddress {
    crate::TEMPORAL_CAMERA_BYTES as wgpu::BufferAddress
}

/// Copies `camera` into a slot's camera buffer through the recording frame's upload staging.
///
/// # Errors
///
/// [`crate::PostError::Frame`] when `encoder` is not the one of a prepared frame; see
/// [`crate::frame_upload::stage_copy`].
pub(crate) fn upload_camera(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    destination: &wgpu::Buffer,
    camera: TemporalCamera,
) -> Result<(), crate::PostError> {
    crate::frame_upload::stage_copy(device, encoder, destination, &camera.to_bytes())
}

/// Schedules the TAA stages at the end of `set` and returns the resolved color: "taa resolve",
/// "taa history" and "taa depth history" on the render grid, or, for `temporal`, "temporal
/// upscale" on the output grid, which writes the history of the frame's parity and nothing else:
/// the stages after it read that history. `set` keeps the shared history alive.
pub(crate) fn append(input: AppendInput<'_>) -> Result<SceneColor, crate::PostError> {
    let AppendInput {
        device,
        set,
        targets,
        settings,
        history,
        uniform,
        temporal,
    } = input;
    let config = targets.config();
    let output = temporal.map(|_| config.output_extent());
    let bank = history.acquire(device, HistoryKey::new(config.size, output, config.samples));
    match (&bank.kind, temporal) {
        (HistoryKind::Temporal { alternate, locks }, Some(camera)) => {
            let parity = history.parity();
            append_temporal(
                set,
                &TemporalAppend {
                    device,
                    targets,
                    bank: &bank,
                    alternate,
                    lock_history: locks.as_ref(),
                    parity: &parity,
                    uniform,
                    camera,
                },
            )
        }
        (HistoryKind::Native { depth }, _) => Ok(append_native(AppendNative {
            device,
            set,
            targets,
            settings,
            bank: &bank,
            depth,
            uniform,
        })),
        (HistoryKind::Temporal { .. }, None) => Err(crate::PostError::UnsupportedProfile(
            "temporal history requires a temporal camera buffer",
        )),
    }
}

pub(crate) struct AppendInput<'a> {
    pub device: &'a wgpu::Device,
    pub set: &'a mut StageSet,
    pub targets: &'a crate::FrameTargets,
    pub settings: TaaSettings,
    pub history: &'a SharedHistory,
    pub uniform: &'a wgpu::Buffer,
    pub temporal: Option<&'a wgpu::Buffer>,
}

struct TemporalAppend<'a> {
    device: &'a wgpu::Device,
    targets: &'a crate::FrameTargets,
    bank: &'a TaaHistory,
    alternate: &'a wgpu::Texture,
    lock_history: Option<&'a wgpu::Texture>,
    parity: &'a HistoryParity,
    uniform: &'a wgpu::Buffer,
    camera: &'a wgpu::Buffer,
}

fn append_temporal(
    set: &mut StageSet,
    input: &TemporalAppend<'_>,
) -> Result<SceneColor, crate::PostError> {
    let &TemporalAppend {
        device,
        targets,
        bank,
        alternate,
        lock_history,
        parity,
        uniform,
        camera,
    } = input;
    let history = [&bank.texture, alternate];
    let lock_bank =
        lock_history.map(|_| taa_upscale_gpu::lock_bank(device, bank.key.history_extent()));
    let motion = targets
        .velocity()
        .ok_or(crate::PostError::UnsupportedProfile(
            "temporal reconstruction requires a velocity attachment",
        ))?;
    let reconstructed = taa_upscale_gpu::append(
        device,
        set,
        &taa_upscale_gpu::Inputs {
            color: targets.resolved(),
            motion,
            depth: targets.depth(),
            render: targets.config().size,
            uniform,
            camera,
            history,
            parity,
            locks: lock_history
                .zip(lock_bank.as_ref())
                .map(|(history, bank)| taa_upscale_gpu::LockInputs { history, bank }),
            mask: targets.temporal_mask(),
        },
    );
    set.resources
        .textures
        .extend(history.map(wgpu::Texture::clone));
    set.resources.textures.extend(lock_bank);
    set.resources.textures.extend(lock_history.cloned());
    set.resources.textures.extend(reconstructed.candidates);
    set.resources.textures.extend(reconstructed.prepared_mask);
    set.resources
        .textures
        .push(reconstructed.reconstructed.depth);
    set.resources
        .textures
        .push(reconstructed.reconstructed.motion);
    set.resources
        .textures
        .push(reconstructed.reconstructed.confidence);
    set.resources
        .buffers
        .push(reconstructed.reconstructed.scatter);
    Ok(SceneColor::alternating(
        history.map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default())),
        parity.clone(),
    ))
}

struct AppendNative<'a> {
    device: &'a wgpu::Device,
    set: &'a mut StageSet,
    targets: &'a crate::FrameTargets,
    settings: TaaSettings,
    bank: &'a TaaHistory,
    depth: &'a wgpu::Texture,
    uniform: &'a wgpu::Buffer,
}

fn append_native(input: AppendNative<'_>) -> SceneColor {
    let AppendNative {
        device,
        set,
        targets,
        settings,
        bank,
        depth: depth_history,
        uniform,
    } = input;
    let config = targets.config();
    let output = taa_gpu::output(device, config.size);
    let depth_output = taa_gpu::depth_output(device, config.size);
    let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());
    taa_gpu::append(
        device,
        set,
        &taa_gpu::Inputs {
            color: targets.resolved(),
            depth: targets.depth(),
            depth_samples: config.samples,
            velocity: targets.velocity(),
            velocity_samples: config.samples,
            uniform,
            history: &bank.texture,
            output: &output,
            depth_history,
            depth_output: &depth_output,
        },
        settings,
    );
    set.resources.textures.push(output);
    set.resources.textures.push(bank.texture.clone());
    set.resources.textures.push(depth_output);
    set.resources.textures.push(depth_history.clone());
    SceneColor::single(output_view)
}

/// Copies `block` (zeros for `None`) into `destination` through the recording frame's upload
/// staging.
///
/// # Errors
///
/// [`crate::PostError::Frame`] when `encoder` is not the one of a prepared frame; see
/// [`crate::frame_upload::stage_copy`].
pub(crate) fn upload(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    destination: &wgpu::Buffer,
    block: Option<&[u8; TAA_UNIFORM_BYTES]>,
) -> Result<(), crate::PostError> {
    let bytes = block.unwrap_or(&[0; TAA_UNIFORM_BYTES]);
    crate::frame_upload::stage_copy(device, encoder, destination, bytes)
}

/// Copies `block` into the head of `destination`, a slot's uniform buffer. A temporal block is
/// always supplied: its extents divide, so an all-zero block is not a "no history" block.
///
/// # Errors
///
/// [`crate::PostError::UnsupportedProfile`] for a block that fails [`TemporalBlock::validate`];
/// nothing is staged or recorded then. [`crate::PostError::Frame`] when `encoder` is not the one
/// of a prepared frame; see [`crate::frame_upload::stage_copy`].
pub(crate) fn upload_temporal(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    destination: &wgpu::Buffer,
    block: &TemporalBlock,
) -> Result<(), crate::PostError> {
    let bytes = block.to_bytes()?;
    crate::frame_upload::stage_copy(device, encoder, destination, &bytes)
}
