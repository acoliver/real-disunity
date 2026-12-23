use worldrunner_render_gpu::census::{CensusEntry, ResourceClass};
use worldrunner_render_gpu::submission::{
    Publications, TransactionStatus,
    chronology::{EmissionToken, EventTag, begin_active_emission},
};
use worldrunner_render_post::{FrameError, PostError};

use super::paired_pre_layout::{Layout, Limits, Source};
use super::paired_pre_state::{Failure, Recording};

pub struct Expected<'a> {
    pub device: &'a wgpu::Device,
    pub root: &'a Publications,
    pub output: &'a wgpu::TextureView,
    pub backing: &'a wgpu::Texture,
    pub size: [u32; 2],
    pub byte_cap: u64,
}

pub struct RecordedPre {
    pub staging: wgpu::Buffer,
    pub size: [u32; 2],
    pub format: wgpu::TextureFormat,
    pub pitch: u32,
    pub row: u32,
    pub payload_end: u64,
    pub map_len: u64,
    pub emission: Option<EmissionToken>,
    _counted: CensusEntry,
}

#[derive(Clone)]
struct Claim {
    device: wgpu::Device,
    root: Publications,
    output: wgpu::TextureView,
    backing: wgpu::Texture,
    size: [u32; 2],
    limits: Limits,
}

struct Active {
    expected: Claim,
    recording: Recording<RecordedPre>,
}

thread_local! {
    static PRE: std::cell::RefCell<Option<Active>> = const { std::cell::RefCell::new(None) };
}

struct Clear;

impl Drop for Clear {
    fn drop(&mut self) {
        PRE.with(|slot| slot.borrow_mut().take());
    }
}

/// Arms around the original output encoding, once the caller has its acquired backing, freshly
/// created default view and original Preparing root. An error abandons the unsubmitted recording.
pub fn record<R, E: From<PostError>>(
    expected: &Expected<'_>,
    encode_output: impl FnOnce() -> Result<R, E>,
) -> Result<(R, RecordedPre), E> {
    let _clear = arm(expected).map_err(E::from)?;
    let result = encode_output()?;
    let copy = PRE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let active = slot.as_mut().ok_or(Failure::Missing)?;
        std::mem::replace(&mut active.recording, Recording::armed()).finish()
    });
    Ok((result, copy.map_err(state_error)?))
}

fn arm(expected: &Expected<'_>) -> Result<Clear, PostError> {
    PRE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(active) = slot.as_mut() {
            active.recording.reject();
            return Err(error("nested arm"));
        }
        if expected.root.status() != TransactionStatus::Preparing
            || expected.output.texture() != expected.backing
        {
            return Err(error("foreign root or output backing at arm"));
        }
        let limits = Limits::for_device(expected.device, expected.size, expected.byte_cap);
        let claim = Claim {
            device: expected.device.clone(),
            root: expected.root.clone(),
            output: expected.output.clone(),
            backing: expected.backing.clone(),
            size: expected.size,
            limits,
        };
        *slot = Some(Active {
            expected: claim,
            recording: Recording::armed(),
        });
        Ok(Clear)
    })
}

pub(super) fn after_chain(
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
) -> Result<(), PostError> {
    let claim = PRE.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.as_mut()
            .map(|active| {
                active.recording.begin()?;
                Ok(active.expected.clone())
            })
            .transpose()
    });
    let Some(claim) = claim.map_err(state_error)? else {
        return Ok(());
    };
    let copy = claim.copy(encoder, output);
    PRE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let recording = &mut slot
            .as_mut()
            .ok_or_else(|| state_error(Failure::Missing))?
            .recording;
        match copy {
            Ok(copy) => recording.complete(copy).map_err(state_error),
            Err(error) => {
                recording.reject();
                Err(error)
            }
        }
    })
}

impl Claim {
    fn copy(
        self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
    ) -> Result<RecordedPre, PostError> {
        let root = Publications::for_encoder(encoder).map_err(FrameError::from)?;
        if root.status() != TransactionStatus::Preparing
            || self.root.status() != TransactionStatus::Preparing
            || !root.same_transaction(&self.root)
            || !root.authority().same_authority(self.root.authority())
            || output != &self.output
            || output.texture() != &self.backing
        {
            return Err(error("foreign encoder, root, or output"));
        }
        let source = Source::for_view(output);
        let layout = Layout::checked(self.size, source, self.limits)
            .map_err(|reason| error(&format!("invalid copy layout: {reason:?}")))?;
        self.encode_copy(encoder, output.texture(), &layout)
    }

    fn encode_copy(
        self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        layout: &Layout,
    ) -> Result<RecordedPre, PostError> {
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("paired pre-overlay display readback"),
            size: layout.map_len,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let counted = self.root.authority().census().track_owned(
            ResourceClass::Staging,
            "paired pre-overlay display readback",
            staging.size(),
        );
        let guard = match begin_active_emission(&self.root, encoder, EventTag::PreCopy) {
            None => None,
            Some(Ok(guard)) => Some(guard),
            Some(Err(reason)) => {
                return Err(error(&format!("active PRE emission refused: {reason:?}")));
            }
        };
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(layout.pitch),
                    rows_per_image: Some(self.size[1]),
                },
            },
            texture.size(),
        );
        let emission = guard
            .map(|guard| {
                guard.commit(&self.root, encoder).map_err(|reason| {
                    error(&format!("active PRE emission commit failed: {reason:?}"))
                })
            })
            .transpose()?;
        Ok(RecordedPre {
            staging,
            size: self.size,
            format: texture.format(),
            pitch: layout.pitch,
            row: layout.row,
            payload_end: layout.payload_end,
            map_len: layout.map_len,
            emission,
            _counted: counted,
        })
    }
}

fn state_error(reason: Failure) -> PostError {
    error(match reason {
        Failure::Missing => "expected copy was not recorded",
        Failure::Repeated => "copy observed more than once",
        Failure::Rejected => "copy observation was rejected",
    })
}

fn error(reason: &str) -> PostError {
    PostError::Frame(FrameError::FeaturePreparation {
        feature: "paired pre-overlay display readback",
        reason: reason.to_owned(),
    })
}
