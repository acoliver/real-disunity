//! What each constructor of an object shader context knows when it builds the context, as
//! plain values. A constructor passes only its own inputs; [`enumeration`] derives every
//! constructor's value from one whole configuration, for the stock digest and admission.

use worldrunner_render_plan::SceneSsaoReceiver;

use crate::compositor::terms::CaptureTerm;
use crate::scene_metadata::MetadataOutput;
use crate::scene_metadata::receiver::{ReceiverCapture, ReceiverLayout};

pub(crate) mod enumeration;
#[cfg(test)]
mod enumeration_tests;

/// The root forward constructor and exactly what it knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForwardOrigin {
    /// `ScenePipelines::new` (`renderer.rs:156-199`): the caller's options.
    Plain { taa_velocity: bool, ssao: bool },
    /// `ssr::forward::install` (`ssr/forward.rs:183-206`): `velocity` after the colour-budget
    /// gate, and the scene's depth-relative application occlusion.
    Reflection {
        velocity: bool,
        application_ao: bool,
    },
    /// `shadows::resources::receiver_pipelines` (`shadows/resources.rs:377-413`): `velocity`
    /// after the colour-budget gate when the receivers draw reflections (:396-399).
    Shadowed {
        ssao: bool,
        reflection: bool,
        velocity: bool,
    },
}

/// The key of the receiver sibling a shadowed forward builds (`renderer/specular.rs:216-235`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReceiverSibling {
    pub layout: ReceiverLayout,
    pub card_reject: bool,
}

/// The receiver producer, as `ReceiverPayload::new` receives it (`receiver/targets.rs:28-34`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProducerInputs {
    pub output: MetadataOutput,
    pub layout: ReceiverLayout,
    /// The normal bias as `f32::to_bits`, so the value is `Eq`.
    pub bias_bits: u32,
    pub capture: ReceiverCapture,
}

/// A capture term replay, as `terms::pipelines_for` receives it (`compositor/terms.rs:193-198`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TermInputs {
    pub term: CaptureTerm,
    pub shadowed: bool,
    /// `None` without frame metadata; otherwise whether reflections are installed.
    pub screen: Option<bool>,
    /// The receiver the replay was gathered with, when `selected_pipelines` built its gather
    /// sibling (`draw.rs:639-652`).
    pub gather: Option<SceneSsaoReceiver>,
}
