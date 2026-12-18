//! The whole configuration of the object contexts a renderer can build, and one derivation per
//! constructor that turns it into exactly the value that constructor builds. No constructor
//! reads this module: each knows only its own inputs, and the derivations are the one place the
//! agreement between those owners is written down.

use crate::compositor::terms::CaptureTerm;
use crate::renderer::depth::DepthMode;
use crate::scene_metadata::MetadataOutput;
use crate::scene_metadata::receiver::{self, ReceiverCapture, ReceiverLayout};

use super::{ForwardOrigin, ProducerInputs, ReceiverSibling, TermInputs};

/// The scene colour format every object context draws into: `validate_hdr` fixes the frame
/// format to `Rgba16Float` (`compositor/hdr.rs:79-81`), and the reflection colour budget is
/// decided for it.
const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The resident reflection forward's own setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReflectionForward {
    /// `SceneSsr::depth_relative_ao`, which `ssr::forward::install` composes into the text
    /// (`ssr.rs:215`).
    pub application_ao: bool,
}

/// The effects the renderer is built with, and the frame's shadow depth fitting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ObjectEffects {
    pub taa_velocity: bool,
    pub ssao: bool,
    /// The resident reflection forward, when enabled reflections are installed.
    pub reflections: Option<ReflectionForward>,
    pub receivers: bool,
    /// The frame fits shadow depth: the third input of `prepass_metadata`.
    pub depth_fitting: bool,
}

impl ObjectEffects {
    /// Whether the frame owns prepass metadata, by the rule of `prepass_metadata`
    /// (`compositor/depth_reuse.rs:44-56`): SSAO, else enabled reflections, else depth fitting.
    pub(crate) fn metadata(self) -> bool {
        self.ssao || self.reflections.is_some() || self.depth_fitting
    }

    /// The metadata the receiver payload reads: merged when reflections install merged
    /// pipelines (`ssr/metadata.rs:20-31`, `scene_metadata/receiver/targets.rs:19-27`).
    fn output(self) -> MetadataOutput {
        if self.reflections.is_some() {
            MetadataOutput::Merged
        } else {
            MetadataOutput::Normal
        }
    }
}

/// The construction axes and the device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObjectContextConfig {
    pub effects: ObjectEffects,
    /// The device limits: the decal step, the relief-card admission and the reflection colour
    /// budget read them.
    pub limits: wgpu::Limits,
    /// The adapter backend, which the relief-card admission reads.
    pub backend: wgpu::Backend,
}

/// The frame axes that decide which object contexts exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ObjectFrameInputs {
    pub depth: DepthMode,
    /// The receiver payload the frame prepared. `None` when receivers or metadata are not
    /// resident, or when `prepare_receiver_gradients` builds none (`receiver.rs:197-202`).
    pub payload: Option<PayloadFrame>,
}

/// The per-frame facts `prepare_receiver_gradients` decides the receiver payload from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PayloadFrame {
    /// The shadow normal bias as `f32::to_bits`.
    pub bias_bits: u32,
    /// Whether the frame draws transmissive content (`SceneGpu::has_transmission`).
    pub transmission: bool,
}

impl PayloadFrame {
    /// The receiver layout the frame prepares, by `ReceiverLayout::select`.
    pub(crate) fn layout(self) -> ReceiverLayout {
        ReceiverLayout::select(f32::from_bits(self.bias_bits), self.transmission)
    }

    /// The producer capture, by `ReceiverCapture::select` (`receiver.rs:105-111`).
    pub(crate) fn capture(self) -> ReceiverCapture {
        ReceiverCapture::select(
            self.layout(),
            f32::from_bits(self.bias_bits),
            self.transmission,
        )
    }
}

impl ObjectContextConfig {
    /// What `ScenePipelines::new` receives. The colour budget does not gate it.
    pub(crate) fn plain(&self) -> ForwardOrigin {
        ForwardOrigin::Plain {
            taa_velocity: self.effects.taa_velocity,
            ssao: self.effects.ssao,
        }
    }

    /// What `ssr::forward::install` receives; `None` without reflections.
    pub(crate) fn reflection(&self) -> Option<ForwardOrigin> {
        self.effects
            .reflections
            .map(|forward| ForwardOrigin::Reflection {
                velocity: self.reflection_velocity(),
                application_ao: forward.application_ao,
            })
    }

    /// What `receiver_pipelines` builds; `None` without receivers. Its reflection draws are
    /// gated by the colour budget, its plain draws are not (`shadows/resources.rs:396-399`).
    pub(crate) fn shadowed(&self) -> Option<ForwardOrigin> {
        let reflection = self.effects.reflections.is_some();
        self.effects.receivers.then(|| ForwardOrigin::Shadowed {
            ssao: self.effects.ssao,
            reflection,
            velocity: if reflection {
                self.reflection_velocity()
            } else {
                self.effects.taa_velocity
            },
        })
    }

    /// The receiver sibling `FrameRenderer::receiver_pipelines` selects; `None` without a
    /// payload. The relief-card reject needs the device's admission and a frame that reuses
    /// the prepass depth (`scene_metadata/receiver/admission.rs:27-43`).
    pub(crate) fn receiver_sibling(&self, frame: &ObjectFrameInputs) -> Option<ReceiverSibling> {
        let payload = self.payload(frame)?;
        let admitted = receiver::card_reject(
            &self.limits,
            self.backend,
            receiver::metadata_colors(self.effects.output()),
        );
        Some(ReceiverSibling {
            layout: payload.layout(),
            card_reject: receiver::selects_card_reject(admitted, frame.depth),
        })
    }

    /// What `ReceiverPayload::new` receives; `None` exactly when `receiver_sibling` is.
    pub(crate) fn producer(&self, frame: &ObjectFrameInputs) -> Option<ProducerInputs> {
        let payload = self.payload(frame)?;
        Some(ProducerInputs {
            output: self.effects.output(),
            layout: payload.layout(),
            bias_bits: payload.bias_bits,
            capture: payload.capture(),
        })
    }

    /// What `terms::pipelines_for` receives for `term`, before any gather sibling.
    pub(crate) fn term(&self, term: CaptureTerm) -> TermInputs {
        TermInputs {
            term,
            shadowed: self.effects.receivers,
            screen: self
                .effects
                .metadata()
                .then_some(self.effects.reflections.is_some()),
            gather: None,
        }
    }

    /// Whether reflection draws write the residual: requested and within the device's colour
    /// budget (`velocity.rs:63-85`).
    fn reflection_velocity(&self) -> bool {
        self.effects.taa_velocity
            && crate::velocity::reflection_velocity(
                SCENE_FORMAT,
                self.limits.max_color_attachment_bytes_per_sample,
            ) == crate::velocity::ReflectionVelocity::Written
    }

    /// The frame's receiver payload. `prepare_receiver_gradients` prepares one only with
    /// resident receivers and metadata (`receiver.rs:197-202`), so any other frame is a
    /// contradiction in the caller's inputs.
    fn payload(&self, frame: &ObjectFrameInputs) -> Option<PayloadFrame> {
        assert!(
            frame.payload.is_none() || (self.effects.receivers && self.effects.metadata()),
            "a receiver payload exists only with resident receivers and metadata"
        );
        frame.payload
    }
}
