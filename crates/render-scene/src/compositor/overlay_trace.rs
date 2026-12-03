//! Scoped test-support observation of the original display overlay encoder.

use std::{cell::RefCell, ops::Range};

use worldrunner_render_gpu::submission::chronology::{
    ActiveOverlayPass, EmissionToken, begin_active_overlay_pass,
};
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};
use worldrunner_render_post::{FrameError, PostError};

mod state;
use state::{Failure, Recording};

/// The accepted original render pass and every indexed draw emitted into it, in command order.
#[derive(Debug)]
pub struct Trace {
    pub pass: Pass,
    pub draws: Vec<Draw>,
}

/// Observation of the descriptor passed to `begin_render_pass` and the optional sampled depth.
/// A successful trace always has a single Load + Store color attachment and no depth, stencil,
/// color resolve target or depth slice. A sampled depth group is a separate binding, not an
/// attachment.
#[derive(Debug)]
pub struct Pass {
    pub output: wgpu::TextureView,
    pub backing: wgpu::Texture,
    pub color_ops: wgpu::Operations<wgpu::Color>,
    pub sampled_depth: Option<wgpu::BindGroup>,
}

/// Immutable CPU-side facts used when the selected sampler was created. wgpu exposes no
/// descriptor readback; these values are the source state and resolved descriptor semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SamplerCreation {
    pub source: worldrunner_render_plan::TextureSampler,
    pub address_u: wgpu::AddressMode,
    pub address_v: wgpu::AddressMode,
    pub address_w: wgpu::AddressMode,
    pub mag_filter: wgpu::FilterMode,
    pub min_filter: wgpu::FilterMode,
    pub mipmap_filter: wgpu::MipmapFilterMode,
}

/// Creation-time geometry and modulation evidence from the exact uploaded overlay streams.
/// Vertex positions are projected from bytes 0..12 of each packed vertex, the attributes used
/// by `vs_ui_overlay` for screen position and depth. The other byte vectors are the exact
/// instance, tint and corner-color uploads bound by the observed draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayGeometryCreation {
    pub vertex_position_bytes: Vec<u8>,
    pub instance_bytes: Vec<u8>,
    pub tint_bytes: Vec<u8>,
    pub corner_color_bytes: Vec<u8>,
}

impl OverlayGeometryCreation {
    pub(crate) fn from_uploads(
        vertices: &[u8],
        instances: &[u8],
        tint: &[u8],
        corner_colors: &[u8],
    ) -> Self {
        let vertex_position_bytes = vertices
            .chunks_exact(crate::geometry::VERTEX_BYTES)
            .flat_map(|vertex| vertex[..12].iter().copied())
            .collect();
        Self {
            vertex_position_bytes,
            instance_bytes: instances.to_vec(),
            tint_bytes: tint.to_vec(),
            corner_color_bytes: corner_colors.to_vec(),
        }
    }
}

/// The effective bindings and command of one emitted draw. Texture/view are the actual selected
/// g1/b1 pair, sampler is the actual g1/b6 handle, and `distance_group` is the bound g2 group.
/// `vertex_uv_bytes` projects bytes 24..32 from each 56-byte vertex in the exact bound slot-0
/// buffer; `distance_uniform_bytes` is the exact 32-byte upload backing g2/b0. Sampler creation is
/// the immutable descriptor provenance captured at creation. wgpu provides no resource readback.
#[derive(Debug)]
pub struct Draw {
    pub pipeline: wgpu::RenderPipeline,
    pub depth_tested: bool,
    pub viewport_extent: [u32; 2],
    pub authored_clip: Option<[u32; 4]>,
    pub scissor: [u32; 4],
    pub index_buffer: wgpu::Buffer,
    pub index_format: wgpu::IndexFormat,
    pub indices: Range<u32>,
    pub base_vertex: i32,
    pub instances: Range<u32>,
    pub material_group: wgpu::BindGroup,
    pub distance_group: wgpu::BindGroup,
    pub texture: wgpu::Texture,
    pub texture_view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    /// Slots 0 through 3: vertices, model instances, tint instances, corner colors.
    pub streams: [wgpu::Buffer; 4],
    /// UV byte pairs at offsets 24..32 in each 56-byte vertex of `streams[0]`.
    pub vertex_uv_bytes: Vec<u8>,
    /// Exact 32-byte CPU upload used by binding 0 of `distance_group`.
    pub distance_uniform_bytes: Vec<u8>,
    /// Source descriptor facts for `sampler`, captured when created; absent when this API
    /// installation did not retain descriptor provenance (for example an externally supplied sampler).
    pub sampler_creation: Option<SamplerCreation>,
    /// Original upload facts associated with the streams bound by this draw.
    pub geometry_creation: OverlayGeometryCreation,
    pub chronology_token: EmissionToken,
}

struct Active {
    root: Publications,
    output: wgpu::TextureView,
    recording: Recording<Pass, Draw>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
}

struct Scope;

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|slot| slot.borrow_mut().take());
    }
}

/// Inside the PRE wrapper, arms around the original presentation in its Preparing transaction.
/// This is a synchronous, same-thread observation; it neither encodes nor submits work of its own.
/// Success requires exactly one completed original output encoding with an overlay pass and at
/// least one emitted draw. A rejected observation stays rejected if the body catches its error.
/// If the body returns an error, that error is returned unchanged. Abandon the preparation on error.
pub fn record<R, E>(
    root: &Publications,
    output: &wgpu::TextureView,
    body: impl FnOnce() -> Result<R, E>,
) -> Result<(R, Trace), E>
where
    E: From<PostError>,
{
    let _scope = arm(root, output)?;
    let result = body()?;
    let (pass, draws) =
        with_active(|active| std::mem::take(&mut active.recording).finish()).map_err(error)?;
    Ok((result, Trace { pass, draws }))
}

fn arm(root: &Publications, output: &wgpu::TextureView) -> Result<Scope, PostError> {
    ACTIVE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(active) = slot.as_mut() {
            return Err(error(active.recording.reject(Failure::DuplicateAttempt)));
        }
        if root.status() != TransactionStatus::Preparing {
            return Err(error(Failure::WrongRoot));
        }
        *slot = Some(Active {
            root: root.clone(),
            output: output.clone(),
            recording: Recording::default(),
        });
        Ok(Scope)
    })
}

fn with_active<T>(f: impl FnOnce(&mut Active) -> T) -> T {
    ACTIVE.with(|slot| f(slot.borrow_mut().as_mut().expect("armed overlay scope")))
}

// This guard covers the whole output encoding, including errors before and after the pass hook.
// Its failure must survive a caller catching an error or unwinding out of the original encode.
pub(super) struct Encoding {
    completed: bool,
}

impl Encoding {
    pub(super) fn begin() -> Result<Option<Self>, PostError> {
        ACTIVE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(active) = slot.as_mut() else {
                return Ok(None);
            };
            active.recording.begin().map_err(error)?;
            Ok(Some(Self { completed: false }))
        })
    }

    pub(super) fn pass(
        &self,
        encoder: &wgpu::CommandEncoder,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
        sampled_depth: Option<&wgpu::BindGroup>,
    ) -> Result<PassWitness<'_>, PostError> {
        let active_pass = with_active(|active| {
            let pass = match active.inspect(encoder, descriptor, sampled_depth) {
                Ok(pass) => pass,
                Err(failure) => return Err(error(active.recording.reject(failure))),
            };
            let Some(result) = begin_active_overlay_pass(&active.root, encoder) else {
                let failure = active.recording.reject(Failure::WrongRoot);
                return Err(error(failure));
            };
            let capability = match result {
                Ok(capability) => capability,
                Err(_failure) => {
                    let failure = active.recording.reject(Failure::WrongRoot);
                    return Err(error(failure));
                }
            };
            active.recording.pass(pass).map_err(error)?;
            Ok(capability)
        })?;
        Ok(PassWitness {
            _encoding: self,
            active_pass: RefCell::new(Some(active_pass)),
        })
    }

    pub(super) fn complete(mut self) -> Result<(), PostError> {
        with_active(|active| active.recording.complete()).map_err(error)?;
        self.completed = true;
        Ok(())
    }
}

impl Drop for Encoding {
    fn drop(&mut self) {
        if !self.completed {
            with_active(|active| active.recording.reject(Failure::AbortedAttempt));
        }
    }
}

/// Passed only by the original overlay stage after authenticating its encoder and descriptor.
pub(crate) struct PassWitness<'a> {
    _encoding: &'a Encoding,
    active_pass: RefCell<Option<ActiveOverlayPass>>,
}

impl PassWitness<'_> {
    pub(crate) fn draw_token(&self) -> Option<EmissionToken> {
        with_active(|active| {
            let result = self
                .active_pass
                .borrow_mut()
                .as_mut()
                .expect("live overlay pass witness")
                .draw_token();
            match result {
                Ok(token) => Some(token),
                Err(_) => {
                    active.recording.reject(Failure::WrongRoot);
                    None
                }
            }
        })
    }

    pub(crate) fn draw(&self, draw: Draw) {
        with_active(|active| {
            if draw.texture_view.texture() == &draw.texture {
                active.recording.draw(draw);
            } else {
                active.recording.reject(Failure::WrongTexture);
            }
        });
    }

    /// The original caller must call `drop(pass)` before this reauthenticates its encoder.
    pub(crate) fn finish(self, encoder: &wgpu::CommandEncoder) -> Result<(), PostError> {
        let capability = self
            .active_pass
            .into_inner()
            .expect("unconsumed overlay pass witness");
        with_active(|active| {
            capability
                .commit(&active.root, encoder)
                .map_err(|_| error(active.recording.reject(Failure::WrongRoot)))
        })
    }
}

impl Active {
    fn inspect(
        &self,
        encoder: &wgpu::CommandEncoder,
        descriptor: &wgpu::RenderPassDescriptor<'_>,
        sampled_depth: Option<&wgpu::BindGroup>,
    ) -> Result<Pass, Failure> {
        let root = Publications::for_encoder(encoder).map_err(|_| Failure::WrongRoot)?;
        if root.status() != TransactionStatus::Preparing
            || self.root.status() != TransactionStatus::Preparing
            || !root.same_transaction(&self.root)
            || !root.authority().same_authority(self.root.authority())
        {
            return Err(Failure::WrongRoot);
        }
        let [Some(color)] = descriptor.color_attachments else {
            return Err(Failure::WrongPassOps);
        };
        if color.view != &self.output || color.view.texture() != self.output.texture() {
            return Err(Failure::WrongOutput);
        }
        if color.ops.load != wgpu::LoadOp::Load
            || color.ops.store != wgpu::StoreOp::Store
            || color.depth_slice.is_some()
            || color.resolve_target.is_some()
            || descriptor.depth_stencil_attachment.is_some()
        {
            return Err(Failure::WrongPassOps);
        }
        Ok(Pass {
            output: color.view.clone(),
            backing: color.view.texture().clone(),
            color_ops: color.ops,
            sampled_depth: sampled_depth.cloned(),
        })
    }
}

fn error(failure: Failure) -> PostError {
    let reason = match failure {
        Failure::DuplicateAttempt => "output encoding or scope attempted more than once",
        Failure::MissingPass => "original overlay pass was not observed",
        Failure::DuplicatePass => "original overlay pass was observed more than once",
        Failure::WrongRoot => {
            "encoder is not from the expected Preparing transaction and authority"
        }
        Failure::WrongOutput => "color attachment is not the expected output view and backing",
        Failure::WrongTexture => "draw texture view does not belong to its selected texture",
        Failure::WrongPassOps => {
            "expected a single Load + Store color attachment without depth or resolve"
        }
        Failure::MissingDraw => "overlay pass emitted no indexed draws",
        Failure::AbortedAttempt => "original output encoding did not complete",
    };
    FrameError::FeaturePreparation {
        feature: "original overlay trace",
        reason: reason.into(),
    }
    .into()
}
